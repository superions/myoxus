// SPDX-License-Identifier: AGPL-3.0-or-later
//! Candidate promotion validates current providers and native dependencies.
//! Validation is read-only; publication and its lock remain the delivery owner.
use super::{
  CapturedFeatureBundle,
  catalog::{
    ResolvedFeatureCatalogs, assemble_feature_catalogs, first_party_ids, is_transferable_template_kind,
    native_identities, selected_captures, system_template_component_identity_and_digest, validate_historical_ownership,
  },
};
use crate::database::definition::templates::compare_template_versions;
use myoxus_domain::{database::DatabaseProfileKind, feature_bundle::*};
use std::cmp::Ordering;
use std::collections::BTreeMap;

pub fn validate_feature_release_candidate(
  candidate_release: &FeatureReleaseDescriptor,
  candidate_catalog: &FeatureBundleCatalogSource,
  candidate_captured: &[CapturedFeatureBundle],
  installed: Option<(
    &FeatureReleaseDescriptor,
    &FeatureBundleCatalogSource,
    &[CapturedFeatureBundle],
  )>,
) -> Result<ResolvedFeatureCatalogs, String> {
  let candidate = assemble_feature_catalogs(candidate_release, candidate_catalog, candidate_captured)?;
  let Some((installed_release, installed_catalog, installed_captured)) = installed else {
    return Ok(candidate);
  };
  // Retained archives contribute immutable ownership/history, not an executable
  // old selection. Newly declared edges may exist only in the candidate base.
  let old_selected = selected_captures(installed_release, installed_catalog, installed_captured)?;
  if candidate_release.base.id != installed_release.base.id {
    return Err("the installed release base identity cannot change".into());
  }
  admit_forward_pin(&installed_release.base, &candidate_release.base)?;
  for installed_pin in &installed_release.bundles {
    if let Some(candidate_pin) = candidate_release.bundles.iter().find(|pin| pin.id == installed_pin.id) {
      admit_forward_pin(installed_pin, candidate_pin)?;
    }
  }
  validate_historical_ownership(installed_release, &old_selected)?;
  let installed_first_party = first_party_ids(installed_release);
  let candidate_first_party = first_party_ids(candidate_release);
  let mut previous_owners = BTreeMap::new();
  for (old, _) in old_selected
    .iter()
    .filter(|(_, active)| *active)
    .chain(old_selected.iter().filter(|(_, active)| !*active))
  {
    for identity in native_identities(old) {
      previous_owners.entry(identity).or_insert(&old.manifest.id);
    }
  }
  for (identity, owner) in previous_owners {
    if let Some(new_owner) = candidate.providers.get(&identity)
      && new_owner != owner
    {
      // Ownership may move only between release-pinned first-party bundles for
      // template document kinds; operator optional providers never participate.
      let allowed_first_party_transfer = is_transferable_template_kind(identity.0)
        && installed_first_party.contains(owner.as_str())
        && candidate_first_party.contains(new_owner.as_str());
      if !allowed_first_party_transfer {
        return Err(format!("native provider ownership cannot transfer: {}", identity.1));
      }
    }
  }
  let new_selected = selected_captures(candidate_release, candidate_catalog, candidate_captured)?;
  // Enforce non-downgrade and equal-version byte immutability across the merged
  // first-party shipped set so a split or transfer can never regress a template.
  let mut old_shipped_current = BTreeMap::new();
  let mut old_shipped_digests = BTreeMap::new();
  for (old, was_active) in &old_selected {
    if !installed_first_party.contains(old.manifest.id.as_str()) {
      continue;
    }
    for component in &old.manifest.components {
      if let Some((identity_id, identity_version, digest)) = transferable_component_identity_and_digest(old, component)?
      {
        old_shipped_digests.insert((component.kind, identity_id, identity_version), digest);
      }
    }
    if *was_active {
      for (identity, version) in native_current_sources(old)? {
        if is_transferable_template_kind(identity.0) {
          old_shipped_current.insert(identity, version);
        }
      }
    }
  }
  let mut new_shipped_current = BTreeMap::new();
  for (new, is_active) in &new_selected {
    if !candidate_first_party.contains(new.manifest.id.as_str()) {
      continue;
    }
    for component in &new.manifest.components {
      if let Some((identity_id, identity_version, digest)) = transferable_component_identity_and_digest(new, component)?
      {
        let key = (component.kind, identity_id.clone(), identity_version.clone());
        if let Some(previous_digest) = old_shipped_digests.get(&key)
          && *previous_digest != digest
        {
          return Err(format!(
            "immutable native source changed: {identity_id}@{identity_version}"
          ));
        }
      }
    }
    if *is_active {
      for (identity, version) in native_current_sources(new)? {
        if is_transferable_template_kind(identity.0) {
          new_shipped_current.insert(identity, version);
        }
      }
    }
  }
  for (identity, old_version) in old_shipped_current {
    if let Some(new_version) = new_shipped_current.get(&identity)
      && compare_template_versions(new_version, &old_version)? == Ordering::Less
    {
      return Err(format!("native current source cannot downgrade: {}", identity.1));
    }
  }
  for (old, was_active) in old_selected {
    if !was_active {
      continue;
    }
    let current = new_selected
      .iter()
      .find(|(new, active)| *active && new.manifest.id == old.manifest.id)
      .map(|(new, _)| *new);
    if let Some(new) = current {
      admit_forward_pin(&old.pin(), &new.pin())?;
      let targets = native_current_sources(new)?;
      for (identity, version) in native_current_sources(old)? {
        if let Some(current) = targets.get(&identity)
          && compare_template_versions(current, &version)? == Ordering::Less
        {
          return Err(format!("native current source cannot downgrade: {}", identity.1));
        }
      }
    }
    for sources in old.databases.values() {
      for entry in &sources.catalog.templates {
        let managed = sources.definitions.iter().any(|definition| {
          definition.id == entry.id
            && definition
              .variants
              .iter()
              .any(|variant| variant.spec.profile_kind == DatabaseProfileKind::Project)
        });
        if !managed {
          continue;
        }
        let new = current.ok_or_else(|| {
          format!(
            "managed provider must retain an explicit active target: {}",
            old.manifest.id
          )
        })?;
        let target = new
          .databases
          .values()
          .flat_map(|sources| &sources.catalog.templates)
          .find(|target| target.id == entry.id)
          .ok_or_else(|| {
            format!(
              "provider {} dropped managed current target {}",
              old.manifest.id, entry.id
            )
          })?;
        if compare_template_versions(&target.current, &entry.current)? == Ordering::Less {
          return Err(format!("managed native target cannot downgrade: {}", entry.id));
        }
        // Its current provider must explicitly retain update/history paths. An
        // old archive alone is not a declaration by the new current provider.
        for reference in &entry.definitions {
          if !target.definitions.iter().any(|new| {
            new.version == reference.version
              && new.sha256 == reference.sha256
              && serde_json::to_value(&new.selections).expect("native mappings serialize")
                == serde_json::to_value(&reference.selections).expect("native mappings serialize")
          }) {
            return Err(format!(
              "current provider dropped native history: {}@{}",
              entry.id, reference.version
            ));
          }
        }
        for reference in &entry.updates {
          if !target.updates.contains(reference) {
            return Err(format!(
              "current provider dropped native update history: {}@{}->{}",
              entry.id, reference.from, reference.to
            ));
          }
        }
        let old_source = entry
          .definitions
          .iter()
          .find(|reference| reference.version == entry.current)
          .map(|reference| (reference.version.as_str(), reference.sha256.as_str()))
          .ok_or("installed native current target unavailable")?;
        let new_source = candidate
          .databases
          .current_source(&entry.id)
          .ok_or("candidate native current target unavailable")?;
        if old_source.0 == new_source.0 && old_source.1 != new_source.1 {
          return Err(format!("immutable native current source changed: {}", entry.id));
        }
      }
    }
  }
  Ok(candidate)
}

fn admit_forward_pin(old: &FeatureBundlePin, new: &FeatureBundlePin) -> Result<(), String> {
  match compare_template_versions(&new.version, &old.version)? {
    Ordering::Less => Err(format!("Feature provider cannot downgrade: {}", old.id)),
    Ordering::Equal if old.sha256 != new.sha256 => {
      Err(format!("immutable Feature archive changed: {} {}", old.id, old.version))
    }
    _ => Ok(()),
  }
}

fn transferable_component_identity_and_digest(
  bundle: &CapturedFeatureBundle,
  component: &FeatureComponent,
) -> Result<Option<(String, String, String)>, String> {
  if !is_transferable_template_kind(component.kind) {
    return Ok(None);
  }
  if let Some(triple) = system_template_component_identity_and_digest(bundle, component)? {
    return Ok(Some(triple));
  }
  Ok(
    component
      .native_identity
      .as_ref()
      .map(|identity| (identity.id.clone(), identity.version.clone(), component.sha256.clone())),
  )
}

fn native_current_sources(
  bundle: &CapturedFeatureBundle,
) -> Result<std::collections::BTreeMap<(FeatureComponentKind, String), String>, String> {
  let mut current = std::collections::BTreeMap::new();
  for sources in bundle.databases.values() {
    for entry in &sources.catalog.templates {
      current.insert(
        (FeatureComponentKind::DatabaseCatalog, entry.id.clone()),
        entry.current.clone(),
      );
    }
  }
  for sources in bundle.assistants.values() {
    for entry in &sources.catalog.packages {
      current.insert(
        (FeatureComponentKind::AssistantCatalog, entry.id.clone()),
        entry.current.clone(),
      );
    }
  }
  for component in &bundle.manifest.components {
    if let Some((identity_id, identity_version, _)) = system_template_component_identity_and_digest(bundle, component)?
    {
      current.insert((component.kind, identity_id), identity_version);
    }
  }
  for export in &bundle.manifest.exports {
    let component = bundle
      .manifest
      .components
      .iter()
      .find(|component| component.id == export.source.component)
      .ok_or("native export component unavailable")?;
    if matches!(
      component.kind,
      FeatureComponentKind::DocumentTemplate
        | FeatureComponentKind::PresentationTemplate
        | FeatureComponentKind::DiagramTemplate
        | FeatureComponentKind::Workflow
    ) {
      let identity = component
        .native_identity
        .as_ref()
        .ok_or("native document identity unavailable")?;
      current.insert((component.kind, identity.id.clone()), identity.version.clone());
    }
  }
  Ok(current)
}
