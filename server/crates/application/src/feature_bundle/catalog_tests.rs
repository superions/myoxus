// SPDX-License-Identifier: AGPL-3.0-or-later
//! Assembly fixtures use original native starter variants and all shipped assistants.
use super::super::release::validate_feature_release_candidate;
use super::*;
use crate::feature_bundle::{FeatureArchive, FeatureAssistantSources, FeatureDatabaseSources, FeatureInventory};
use sha2::{Digest, Sha256};

fn database(id: &str) -> (DatabaseTemplateDefinitionSource, DatabaseTemplateCatalogEntry) {
  let original: serde_json::Value = serde_json::from_str(include_str!(concat!(
    env!("CARGO_MANIFEST_DIR"),
    "/../infrastructure/src/database_templates_original.json"
  )))
  .unwrap();
  let mut variants = Vec::new();
  for value in original["specs"]
    .as_array()
    .unwrap()
    .iter()
    .filter(|spec| spec["id"] == id)
  {
    let mut value = value.clone();
    for key in ["priority_preset", "complexity_preset"] {
      if value[key] == "ThreeStep" {
        value[key] = "threeStep".into();
      }
      if value[key] == "FiveStep" {
        value[key] = "fiveStep".into();
      }
    }
    let spec: DatabaseTemplateSpec = serde_json::from_value(value).unwrap();
    let tuple = DatabaseTemplateSelection {
      priority: spec.priority_preset.unwrap_or(DatabaseProjectOptionPreset::ThreeStep),
      complexity: spec.complexity_preset.unwrap_or(DatabaseProjectOptionPreset::ThreeStep),
      structure: spec
        .default_structure
        .unwrap_or(DatabaseProjectStructurePreset::TasksOnly),
    };
    if !variants.iter().any(|variant: &DatabaseTemplateVariantSource| {
      variant.priority == tuple.priority
        && variant.complexity == tuple.complexity
        && variant.structure == tuple.structure
    }) {
      variants.push(DatabaseTemplateVariantSource {
        priority: tuple.priority,
        complexity: tuple.complexity,
        structure: tuple.structure,
        option_extensions: vec![],
        field_order: vec![],
        role_order: vec![],
        spec,
      });
    }
  }
  let authored: DatabaseTemplateCatalogSource = myoxus_contracts::config_document::decode_typed_yaml_document(
    include_str!("../../../../templates/databases/catalog.yaml"),
  )
  .unwrap();
  let mut entry = authored.templates.into_iter().find(|entry| entry.id == id).unwrap();
  if variants.is_empty() {
    let reference = entry
      .definitions
      .iter()
      .find(|reference| reference.version == entry.current)
      .unwrap()
      .clone();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases");
    let bytes = std::fs::read(root.join(&reference.path)).unwrap();
    let value = myoxus_contracts::config_document::decode_config_document(
      std::str::from_utf8(&bytes).unwrap(),
      myoxus_contracts::config_document::ConfigDocumentFormat::Yaml,
    )
    .unwrap();
    let definition: DatabaseTemplateDefinitionSource = serde_json::from_value(value).unwrap();
    entry.updates.clear();
    entry.definitions = vec![DatabaseTemplateFileReference {
      version: definition.version.clone(),
      path: format!("{id}/{}.yaml", definition.version),
      sha256: hex::encode(Sha256::digest(serde_json::to_vec(&definition).unwrap())),
      selections: reference.selections,
    }];
    return (definition, entry);
  }
  let definition = DatabaseTemplateDefinitionSource {
    format_version: 1,
    id: id.into(),
    version: "1.0.0".into(),
    supported_predecessors: vec![],
    task_core: None,
    variants,
  };
  entry.current = definition.version.clone();
  entry.updates.clear();
  let selections = original["inputs"]
    .as_array()
    .unwrap()
    .iter()
    .map(|input| {
      let selected = input["indices"]
        .as_array()
        .unwrap()
        .iter()
        .map(|index| &original["specs"][index.as_u64().unwrap() as usize])
        .find(|spec| spec["id"] == id)
        .unwrap();
      let preset = |value: &serde_json::Value| match value.as_str() {
        Some("FiveStep") => DatabaseProjectOptionPreset::FiveStep,
        _ => DatabaseProjectOptionPreset::ThreeStep,
      };
      DatabaseTemplateVariantSelection {
        input: DatabaseTemplateSelection {
          priority: serde_json::from_value(input["priority"].clone()).unwrap(),
          complexity: serde_json::from_value(input["complexity"].clone()).unwrap(),
          structure: input["structure"].as_str().unwrap().parse().unwrap(),
        },
        variant: DatabaseTemplateSelection {
          priority: preset(&selected["priority_preset"]),
          complexity: preset(&selected["complexity_preset"]),
          structure: selected["default_structure"]
            .as_str()
            .map(|value| value.parse().unwrap())
            .unwrap_or(DatabaseProjectStructurePreset::TasksOnly),
        },
      }
    })
    .collect();
  entry.definitions = vec![DatabaseTemplateFileReference {
    version: definition.version.clone(),
    path: format!("{id}/1.0.0.yaml"),
    sha256: hex::encode(Sha256::digest(serde_json::to_vec(&definition).unwrap())),
    selections,
  }];
  (definition, entry)
}
fn bundle(id: &str, version: &str, base: bool, include_assets: bool) -> CapturedFeatureBundle {
  let authored: DatabaseTemplateCatalogSource = myoxus_contracts::config_document::decode_typed_yaml_document(
    include_str!("../../../../templates/databases/catalog.yaml"),
  )
  .unwrap();
  let pairs = authored
    .templates
    .iter()
    .filter(|entry| {
      if base {
        include_assets || entry.id != "myoxus.database.inventory_assets"
      } else {
        entry.id == "myoxus.database.inventory_assets"
      }
    })
    .map(|entry| database(&entry.id))
    .collect::<Vec<_>>();
  let sources = FeatureDatabaseSources {
    updates: vec![],
    catalog: DatabaseTemplateCatalogSource {
      format_version: 1,
      templates: pairs.iter().map(|(_, entry)| entry.clone()).collect(),
      system_sources: if base { authored.system_sources } else { vec![] },
    },
    definitions: pairs.into_iter().map(|(definition, _)| definition).collect(),
  };
  let mut files = BTreeMap::from([(
    "databases/catalog.yaml".into(),
    serde_json::to_vec(&sources.catalog).unwrap(),
  )]);
  for definition in &sources.definitions {
    files.insert(
      format!("databases/{}/{}.yaml", definition.id, definition.version),
      serde_json::to_vec(definition).unwrap(),
    );
  }
  let mut components = vec![FeatureComponent {
    id: "databases".into(),
    kind: FeatureComponentKind::DatabaseCatalog,
    path: "databases/catalog.yaml".into(),
    sha256: hex::encode(Sha256::digest(&files["databases/catalog.yaml"])),
    native_identity: None,
    artwork: None,
  }];
  let mut exports = sources
    .catalog
    .templates
    .iter()
    .filter(|entry| entry.offering == Some(true))
    .map(|entry| FeatureExport {
      id: entry.id.clone(),
      source: FeatureNativeReference {
        component: "databases".into(),
        export: format!("{}@{}", entry.id, entry.current),
        key: None,
      },
      contexts: vec![],
      document: None,
    })
    .collect::<Vec<_>>();
  let mut assistants = BTreeMap::new();
  let mut links = Vec::new();
  if base {
    let catalog: AssistantPackageCatalogSource = myoxus_contracts::config_document::decode_typed_yaml_document(
      include_str!("../../../../templates/assistants/catalog.yaml"),
    )
    .unwrap();
    files.insert("assistants/catalog.yaml".into(), serde_json::to_vec(&catalog).unwrap());
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/assistants");
    let mut definitions = Vec::new();
    for entry in &catalog.packages {
      for reference in &entry.definitions {
        let bytes = std::fs::read(root.join(&reference.path)).unwrap();
        assert_eq!(hex::encode(Sha256::digest(&bytes)), reference.sha256, "real source pin");
        let package: AssistantPackageSource =
          myoxus_contracts::config_document::decode_typed_yaml_document(std::str::from_utf8(&bytes).unwrap()).unwrap();
        files.insert(format!("assistants/{}", reference.path), bytes);
        if package.version == entry.current {
          exports.push(FeatureExport {
            id: entry.id.clone(),
            source: FeatureNativeReference {
              component: "assistants".into(),
              export: format!("{}@{}", entry.id, entry.current),
              key: None,
            },
            contexts: package.contexts.clone(),
            document: None,
          });
          for component in &package.components {
            if let AssistantNativeAction::CreateProject { template_id, .. } = &component.action {
              let target = sources
                .catalog
                .templates
                .iter()
                .find(|target| target.id == *template_id)
                .unwrap();
              links.push(FeatureLink::Schema {
                from: FeatureNativeReference {
                  component: "assistants".into(),
                  export: format!("{}@{}", package.id, package.version),
                  key: Some(format!("component/{}", component.id)),
                },
                to: FeatureReference::Local {
                  reference: FeatureNativeReference {
                    component: "databases".into(),
                    export: format!("{}@{}", target.id, target.current),
                    key: None,
                  },
                },
              });
            }
          }
        }
        definitions.push((package, reference.sha256.clone()));
      }
    }
    components.push(FeatureComponent {
      id: "assistants".into(),
      kind: FeatureComponentKind::AssistantCatalog,
      path: "assistants/catalog.yaml".into(),
      sha256: hex::encode(Sha256::digest(&files["assistants/catalog.yaml"])),
      native_identity: None,
      artwork: None,
    });
    // The real current assistants now include optional native document
    // children. Preserve their genuine authored links and archive closure.
    let authored: FeatureBundleSource = myoxus_contracts::config_document::decode_typed_yaml_document(include_str!(
      "../../../../templates/features/base/manifest.yaml"
    ))
    .unwrap();
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
    for link in &authored.links {
      let FeatureLink::DocumentComponent {
        from,
        to: FeatureReference::Local { reference },
      } = link
      else {
        continue;
      };
      if !definitions
        .iter()
        .any(|(source, _)| from.export == format!("{}@{}", source.id, source.version))
      {
        continue;
      }
      if !components.iter().any(|component| component.id == reference.component) {
        let declared = authored
          .components
          .iter()
          .find(|component| component.id == reference.component)
          .unwrap();
        let bytes = std::fs::read(root.join(&declared.path)).unwrap();
        let (native_id, native_version) = reference.export.rsplit_once('@').unwrap();
        components.push(FeatureComponent {
          id: declared.id.clone(),
          kind: declared.kind,
          path: declared.path.clone(),
          sha256: hex::encode(Sha256::digest(&bytes)),
          native_identity: Some(FeatureBundleIdentity {
            id: native_id.into(),
            version: native_version.into(),
          }),
          artwork: declared.artwork.clone(),
        });
        files.insert(declared.path.clone(), bytes);
        // Historical children retain their exact bytes and links without
        // becoming current offerings. Only authored current exports activate.
        if let Some(export) = authored.exports.iter().find(|export| export.source == *reference) {
          exports.push(export.clone());
        }
      }
      links.push(link.clone());
    }
    links.extend(
      authored
        .links
        .iter()
        .filter(|link| {
          let from = match link {
            FeatureLink::Input { from, .. } | FeatureLink::Context { from, .. } => from,
            _ => return false,
          };
          from.component == "assistants"
            && definitions
              .iter()
              .any(|(source, _)| from.export == format!("{}@{}", source.id, source.version))
        })
        .cloned(),
    );
    assistants.insert("assistants".into(), FeatureAssistantSources { catalog, definitions });
  }
  let manifest = FeatureBundleManifest {
    format_version: 1,
    id: id.into(),
    version: version.into(),
    capabilities: if base {
      BTreeMap::from([
        ("database".into(), 1),
        ("assistant".into(), 1),
        ("documentTemplate".into(), 1),
      ])
    } else {
      BTreeMap::from([("database".into(), 1)])
    },
    components,
    files: files
      .iter()
      .map(|(path, bytes)| (path.clone(), hex::encode(Sha256::digest(bytes))))
      .collect(),
    links,
    exports,
  };
  // The archive reader owns ZIP decoding; these deterministic captured fixtures
  // qualify native composition against real source bytes and original states.
  let archive_bytes = serde_json::to_vec(&manifest).unwrap();
  CapturedFeatureBundle {
    inventory: FeatureInventory { manifest, files }.validate().unwrap(),
    archive: FeatureArchive::new(archive_bytes),
    databases: BTreeMap::from([("databases".into(), sources)]),
    assistants,
    workflows: BTreeMap::new(),
    pdf_templates: BTreeMap::new(),
    mail_catalogs: BTreeMap::new(),
    html_catalogs: BTreeMap::new(),
  }
}
fn source(
  base: &CapturedFeatureBundle,
  optional: &[CapturedFeatureBundle],
  retained: &[CapturedFeatureBundle],
) -> (FeatureReleaseDescriptor, FeatureBundleCatalogSource) {
  source_with_bundles(base, &[], optional, retained)
}

fn source_with_bundles(
  base: &CapturedFeatureBundle,
  bundles: &[CapturedFeatureBundle],
  optional: &[CapturedFeatureBundle],
  retained: &[CapturedFeatureBundle],
) -> (FeatureReleaseDescriptor, FeatureBundleCatalogSource) {
  (
    FeatureReleaseDescriptor {
      format_version: 1,
      base: base.pin(),
      bundles: bundles.iter().map(CapturedFeatureBundle::pin).collect(),
    },
    FeatureBundleCatalogSource {
      format_version: 1,
      base: base.pin(),
      bundles: bundles.iter().map(CapturedFeatureBundle::pin).collect(),
      optional: optional.iter().map(CapturedFeatureBundle::pin).collect(),
      retained: retained.iter().map(CapturedFeatureBundle::pin).collect(),
    },
  )
}

fn refresh(bundle: &mut CapturedFeatureBundle) {
  let mut inventory = (**bundle).clone();
  for (component, sources) in &bundle.databases {
    let catalog = inventory
      .manifest
      .components
      .iter()
      .find(|item| item.id == *component)
      .unwrap();
    inventory
      .files
      .insert(catalog.path.clone(), serde_json::to_vec(&sources.catalog).unwrap());
    let prefix = catalog.path.strip_suffix("catalog.yaml").unwrap();
    for definition in &sources.definitions {
      let reference = sources
        .catalog
        .templates
        .iter()
        .find(|entry| entry.id == definition.id)
        .unwrap()
        .definitions
        .iter()
        .find(|reference| reference.version == definition.version)
        .unwrap();
      inventory.files.insert(
        format!("{prefix}{}", reference.path),
        serde_json::to_vec(definition).unwrap(),
      );
    }
  }
  for (component, sources) in &bundle.databases {
    let catalog = inventory
      .manifest
      .components
      .iter()
      .find(|item| item.id == *component)
      .unwrap();
    let prefix = catalog.path.strip_suffix("catalog.yaml").unwrap();
    for (source, reference) in &sources.updates {
      inventory.files.insert(
        format!("{prefix}{}", reference.path),
        serde_json::to_vec(source).unwrap(),
      );
    }
  }
  for (component, sources) in &bundle.assistants {
    let catalog = inventory
      .manifest
      .components
      .iter()
      .find(|item| item.id == *component)
      .unwrap();
    let prefix = catalog.path.strip_suffix("catalog.yaml").unwrap();
    inventory
      .files
      .insert(catalog.path.clone(), serde_json::to_vec(&sources.catalog).unwrap());
    for (source, _) in &sources.definitions {
      let reference = sources
        .catalog
        .packages
        .iter()
        .find(|entry| entry.id == source.id)
        .unwrap()
        .definitions
        .iter()
        .find(|reference| reference.version == source.version)
        .unwrap();
      inventory.files.insert(
        format!("{prefix}{}", reference.path),
        serde_json::to_vec(source).unwrap(),
      );
    }
  }
  for component in &mut inventory.manifest.components {
    component.sha256 = hex::encode(Sha256::digest(&inventory.files[&component.path]));
  }
  inventory.manifest.files = inventory
    .files
    .iter()
    .map(|(path, bytes)| (path.clone(), hex::encode(Sha256::digest(bytes))))
    .collect();
  bundle.archive = FeatureArchive::new(serde_json::to_vec(&inventory.manifest).unwrap());
  bundle.inventory = inventory.validate().unwrap();
}

fn offered_ids(bundle: &CapturedFeatureBundle) -> Vec<String> {
  bundle.databases["databases"]
    .catalog
    .templates
    .iter()
    .filter(|entry| entry.offering == Some(true))
    .map(|entry| entry.id.clone())
    .collect()
}
#[test]
fn explicit_base_optional_and_retained_frames_have_distinct_native_selection() {
  let old = bundle("platform", "1.0.0", true, true);
  let current = bundle("platform", "1.1.0", true, false);
  let (release, catalog) = source(&current, &[], std::slice::from_ref(&old));
  let resolved = assemble_feature_catalogs(&release, &catalog, &[old.clone(), current.clone()]).unwrap();
  assert_eq!(
    resolved
      .databases
      .summaries()
      .iter()
      .map(|source| source.id.clone())
      .collect::<Vec<_>>(),
    offered_ids(&current)
  );
  assert!(
    resolved
      .databases
      .version_source("myoxus.database.inventory_assets", "1.0.0")
      .is_some()
  );
  assert!(
    resolved
      .databases
      .current_source("myoxus.database.inventory_assets")
      .is_none()
  );
  let sources = &current.assistants["assistants"];
  let optional_context = AssistantPackageContext::TaskContainerAssistance;
  // A different native source may legitimately offer this context. Protect
  // each disabled identity below rather than assuming the whole context empty.
  assert_eq!(
    resolved
      .assistants
      .list(optional_context)
      .into_iter()
      .map(|descriptor| descriptor.identity.id)
      .collect::<Vec<_>>(),
    vec!["myoxus.assistant.document-review"]
  );
  assert_eq!(
    resolved
      .assistants
      .default_descriptor(optional_context)
      .unwrap()
      .identity
      .id,
    "myoxus.assistant.document-review"
  );
  for entry in sources.catalog.packages.iter().filter(|entry| !entry.enabled) {
    let identity = AssistantPackageIdentity {
      id: entry.id.clone(),
      version: entry.current.clone(),
      digest: entry
        .definitions
        .iter()
        .find(|reference| reference.version == entry.current)
        .unwrap()
        .sha256
        .clone(),
    };
    let retained = resolved.assistants.inventory().get(&identity).unwrap();
    for context in &retained.contexts {
      assert!(resolved.assistants.current_descriptor(&entry.id, *context).is_none());
      assert!(resolved.assistants.offered_source(&identity, *context).is_err());
    }
  }
  // Feature exports cannot activate a disabled source or replace the selected
  // default. Reassignment remains an explicit native-catalog choice.
  let mut reactivated = sources.catalog.packages.clone();
  for entry in reactivated.iter_mut().filter(|entry| entry.enabled) {
    entry.default_for.retain(|context| *context != optional_context);
  }
  let entry = reactivated
    .iter_mut()
    .find(|entry| !entry.enabled && entry.default_for.contains(&optional_context))
    .unwrap();
  entry.enabled = true;
  let reactivated_id = entry.id.clone();
  let restored =
    AssistantPackageCatalog::from_inventory(reactivated.clone(), resolved.assistants.inventory().clone()).unwrap();
  let descriptor = restored.default_descriptor(optional_context).unwrap();
  assert_eq!(descriptor.identity.id, reactivated_id);
  assert!(restored.offered_source(&descriptor.identity, optional_context).is_ok());
  reactivated
    .iter_mut()
    .find(|entry| entry.id == reactivated_id)
    .unwrap()
    .default_for
    .clear();
  assert!(AssistantPackageCatalog::from_inventory(reactivated, resolved.assistants.inventory().clone()).is_err());
  let workspace_offerings = sources
    .catalog
    .packages
    .iter()
    .filter(|entry| {
      entry.enabled
        && sources.definitions.iter().any(|(source, _)| {
          source.id == entry.id
            && source.version == entry.current
            && source.contexts.contains(&AssistantPackageContext::WorkspaceCreation)
        })
    })
    .map(|entry| entry.id.as_str())
    .collect::<Vec<_>>();
  assert_eq!(
    resolved
      .assistants
      .list(AssistantPackageContext::WorkspaceCreation)
      .iter()
      .map(|descriptor| descriptor.identity.id.as_str())
      .collect::<Vec<_>>(),
    workspace_offerings
  );
  let (old_release, old_catalog) = source(&old, &[], &[]);
  validate_feature_release_candidate(
    &release,
    &catalog,
    &[current.clone(), old.clone()],
    Some((&old_release, &old_catalog, std::slice::from_ref(&old))),
  )
  .unwrap();

  let extension = bundle("extension", "1.0.0", false, false);
  let (release, catalog) = source(&current, std::slice::from_ref(&extension), &[]);
  let resolved = assemble_feature_catalogs(&release, &catalog, &[extension.clone(), current.clone()]).unwrap();
  assert_eq!(resolved.active, vec![current.pin(), extension.pin()]);
  assert_eq!(
    resolved
      .databases
      .summaries()
      .iter()
      .map(|source| source.id.clone())
      .collect::<Vec<_>>(),
    offered_ids(&current)
      .into_iter()
      .chain(offered_ids(&extension))
      .collect::<Vec<_>>()
  );
  validate_feature_native_sources(&extension, &[]).unwrap();
  // A release refresh consumes the same explicit preparation owner as delivery:
  // source defaults/offerings replace the base, installed extension pins remain.
  let mut next = bundle("platform", "1.2.0", true, false);
  let sources = next.assistants.get("assistants").unwrap();
  let retired = sources
    .catalog
    .packages
    .iter()
    .find(|entry| {
      !entry.default_for.contains(&AssistantPackageContext::ProjectCreation)
        && sources.definitions.iter().any(|(package, _)| {
          package.id == entry.id && package.contexts.contains(&AssistantPackageContext::ProjectCreation)
        })
    })
    .unwrap()
    .clone();
  let replacement = sources
    .catalog
    .packages
    .iter()
    .find(|entry| {
      entry.id != retired.id
        && !entry.default_for.contains(&AssistantPackageContext::ProjectCreation)
        && sources.definitions.iter().any(|(package, _)| {
          package.id == entry.id && package.contexts.contains(&AssistantPackageContext::ProjectCreation)
        })
    })
    .unwrap()
    .id
    .clone();
  let retired_template = sources
    .definitions
    .iter()
    .find(|(package, _)| package.id == retired.id && package.version == retired.current)
    .unwrap()
    .0
    .components
    .iter()
    .find_map(|component| match &component.action {
      AssistantNativeAction::CreateProject { template_id, .. } => Some(template_id.clone()),
      _ => None,
    })
    .unwrap();
  let sources = next.assistants.get_mut("assistants").unwrap();
  sources.catalog.packages.retain(|entry| entry.id != retired.id);
  sources.definitions.retain(|(package, _)| package.id != retired.id);
  for entry in &mut sources.catalog.packages {
    entry
      .default_for
      .retain(|context| *context != AssistantPackageContext::ProjectCreation);
    if entry.id == replacement {
      entry.default_for.push(AssistantPackageContext::ProjectCreation);
    }
  }
  let mut inventory = (*next).clone();
  for reference in &retired.definitions {
    inventory.files.remove(&format!("assistants/{}", reference.path));
  }
  next
    .databases
    .get_mut("databases")
    .unwrap()
    .catalog
    .templates
    .iter_mut()
    .find(|entry| entry.id == retired_template)
    .unwrap()
    .offering = Some(false);
  inventory.manifest.exports.retain(|export| {
    !(export.source.component == "assistants" && export.source.export.starts_with(&format!("{}@", retired.id)))
      && !(export.source.component == "databases" && export.source.export.starts_with(&format!("{retired_template}@")))
  });
  inventory.manifest.links.retain(|link| match link {
    FeatureLink::Schema { from, .. }
    | FeatureLink::View { from, .. }
    | FeatureLink::Artwork { from, .. }
    | FeatureLink::DocumentComponent { from, .. }
    | FeatureLink::DocumentSource { from, .. }
    | FeatureLink::Input { from, .. }
    | FeatureLink::Context { from, .. } => {
      !(from.component == "assistants" && from.export.starts_with(&format!("{}@", retired.id)))
    }
    _ => true,
  });
  // Refresh selection bytes only; native bodies/digests remain untouched.
  inventory.files.insert(
    "databases/catalog.yaml".into(),
    serde_json::to_vec(&next.databases["databases"].catalog).unwrap(),
  );
  inventory.files.insert(
    "assistants/catalog.yaml".into(),
    serde_json::to_vec(&next.assistants["assistants"].catalog).unwrap(),
  );
  for component in &mut inventory.manifest.components {
    component.sha256 = hex::encode(Sha256::digest(&inventory.files[&component.path]));
  }
  inventory.manifest.files = inventory
    .files
    .iter()
    .map(|(path, bytes)| (path.clone(), hex::encode(Sha256::digest(bytes))))
    .collect();
  next.archive = FeatureArchive::new(serde_json::to_vec(&inventory.manifest).unwrap());
  next.inventory = inventory.validate().unwrap();
  let (installed_release, installed_catalog) = source(&current, std::slice::from_ref(&extension), &[]);
  let (next_release, source_catalog) = source(&next, &[], &[]);
  let promoted = crate::feature_bundle::prepare_feature_release_catalog(
    &next_release,
    &source_catalog,
    Some(&installed_catalog),
    None,
  )
  .unwrap();
  assert_eq!(promoted.optional, installed_catalog.optional);
  let extension_bytes = extension.archive.as_ref().to_vec();
  let captures = vec![next.clone(), extension.clone()];
  let admitted = validate_feature_release_candidate(
    &next_release,
    &promoted,
    &captures,
    Some((
      &installed_release,
      &installed_catalog,
      &[current.clone(), extension.clone()],
    )),
  )
  .unwrap();
  assert_eq!(admitted.active, vec![next.pin(), extension.pin()]);
  assert_eq!(captures[1].archive.as_ref(), extension_bytes);
  assert_eq!(
    admitted
      .assistants
      .default_descriptor(AssistantPackageContext::ProjectCreation)
      .unwrap()
      .identity
      .id,
    replacement
  );
  assert!(
    !admitted
      .assistants
      .list(AssistantPackageContext::ProjectCreation)
      .iter()
      .any(|package| package.identity.id == retired.id)
  );
  assert!(
    !admitted
      .databases
      .summaries()
      .iter()
      .any(|template| template.id == retired_template)
  );
  assert!(admitted.databases.current_source(&retired_template).is_some());
  assert!(admitted.databases.version_source(&retired_template, "1.0.0").is_some());
  for (path, bytes) in &next.files {
    if path != "databases/catalog.yaml" && path != "assistants/catalog.yaml" {
      assert_eq!(
        bytes, &current.files[path],
        "selection-only release changed a native child"
      );
    }
  }
}

#[test]
fn wrong_base_duplicate_provider_shadow_and_unexported_offering_fail_closed() {
  let base = bundle("platform", "1.0.0", true, false);
  let (release, mut catalog) = source(&base, &[], &[]);
  catalog.base.sha256 = "a".repeat(64);
  assert!(
    assemble_feature_catalogs(&release, &catalog, std::slice::from_ref(&base))
      .unwrap_err()
      .contains("exact bounded mandatory base")
  );
  let (_, mut catalog) = source(&base, &[], &[]);
  catalog.optional.push(base.pin());
  assert!(
    assemble_feature_catalogs(&release, &catalog, std::slice::from_ref(&base))
      .unwrap_err()
      .contains("duplicate active base")
  );
  let mut shadow = bundle("extension", "1.0.0", true, false);
  shadow
    .databases
    .get_mut("databases")
    .unwrap()
    .catalog
    .system_sources
    .clear();
  refresh(&mut shadow);
  let (release, catalog) = source(&base, std::slice::from_ref(&shadow), &[]);
  assert!(
    assemble_feature_catalogs(&release, &catalog, &[base.clone(), shadow])
      .unwrap_err()
      .contains("duplicate active native provider")
  );
  let mut missing = base.clone();
  let mut inventory = (*missing).clone();
  inventory.manifest.exports.clear();
  missing.inventory = inventory.validate().unwrap();
  assert!(
    validate_feature_native_sources(&missing, &[])
      .unwrap_err()
      .contains("lacks Feature export")
  );
}

#[test]
fn release_rejects_same_version_rewrite() {
  let old = bundle("platform", "1.0.0", true, false);
  let (old_release, old_catalog) = source(&old, &[], &[]);
  let changed = bundle("platform", "1.0.0", true, true);
  let (release, catalog) = source(&changed, &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &release,
      &catalog,
      std::slice::from_ref(&changed),
      Some((&old_release, &old_catalog, std::slice::from_ref(&old)))
    )
    .unwrap_err()
    .contains("immutable Feature archive changed")
  );
}

fn attach_doc_template(
  target: &mut CapturedFeatureBundle,
  slug: &str,
  doc_version: &str,
  bytes: Vec<u8>,
  exported: bool,
) {
  let mut inventory = (**target).clone();
  let component_id = format!("document.{slug}.{doc_version}");
  let path = format!("documents/{slug}/{doc_version}.zip");
  let sha256 = hex::encode(Sha256::digest(&bytes));
  inventory.manifest.capabilities.insert("documentTemplate".into(), 1);
  inventory.manifest.components.push(FeatureComponent {
    id: component_id.clone(),
    kind: FeatureComponentKind::DocumentTemplate,
    path: path.clone(),
    sha256: sha256.clone(),
    native_identity: Some(FeatureBundleIdentity {
      id: slug.into(),
      version: doc_version.into(),
    }),
    artwork: None,
  });
  inventory.manifest.files.insert(path.clone(), sha256);
  inventory.files.insert(path, bytes);
  if exported {
    inventory.manifest.exports.push(FeatureExport {
      id: format!("document.{slug}"),
      source: FeatureNativeReference {
        component: component_id,
        export: format!("{slug}@{doc_version}"),
        key: None,
      },
      contexts: vec![],
      document: Some(FeatureDocumentPolicy {
        new_workspace_default: true,
      }),
    });
  }
  target.archive = FeatureArchive::new(serde_json::to_vec(&inventory.manifest).unwrap());
  target.inventory = inventory.validate().unwrap();
}

fn doc_only_bundle(id: &str, version: &str, slug: &str, doc_version: &str, bytes: Vec<u8>) -> CapturedFeatureBundle {
  let component_id = format!("document.{slug}.{doc_version}");
  let path = format!("documents/{slug}/{doc_version}.zip");
  let sha256 = hex::encode(Sha256::digest(&bytes));
  let manifest = FeatureBundleManifest {
    format_version: 1,
    id: id.into(),
    version: version.into(),
    capabilities: BTreeMap::from([("documentTemplate".into(), 1)]),
    components: vec![FeatureComponent {
      id: component_id.clone(),
      kind: FeatureComponentKind::DocumentTemplate,
      path: path.clone(),
      sha256: sha256.clone(),
      native_identity: Some(FeatureBundleIdentity {
        id: slug.into(),
        version: doc_version.into(),
      }),
      artwork: None,
    }],
    files: BTreeMap::from([(path.clone(), sha256)]),
    links: vec![],
    exports: vec![FeatureExport {
      id: format!("document.{slug}"),
      source: FeatureNativeReference {
        component: component_id,
        export: format!("{slug}@{doc_version}"),
        key: None,
      },
      contexts: vec![],
      document: Some(FeatureDocumentPolicy {
        new_workspace_default: true,
      }),
    }],
  };
  let files = BTreeMap::from([(path, bytes)]);
  let archive = FeatureArchive::new(serde_json::to_vec(&manifest).unwrap());
  CapturedFeatureBundle {
    inventory: FeatureInventory { manifest, files }.validate().unwrap(),
    archive,
    databases: BTreeMap::new(),
    assistants: BTreeMap::new(),
    workflows: BTreeMap::new(),
    pdf_templates: BTreeMap::new(),
    mail_catalogs: BTreeMap::new(),
    html_catalogs: BTreeMap::new(),
  }
}

#[test]
fn first_party_multi_bundle_transfer_enforces_fencing_non_downgrade_and_immutability() {
  let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
  let bytes_100 = std::fs::read(root.join("documents/business-daily/1.0.0.zip")).unwrap();
  let bytes_140 = std::fs::read(root.join("documents/business-daily/1.4.0.zip")).unwrap();

  let mut old_base = bundle("platform", "1.0.0", true, false);
  attach_doc_template(&mut old_base, "business-daily", "1.0.0", bytes_100.clone(), false);
  attach_doc_template(&mut old_base, "business-daily", "1.4.0", bytes_140.clone(), true);
  let (old_release, old_catalog) = source(&old_base, &[], &[]);

  // Split: base@1.1.0 drops business-daily; release-pinned thematic bundle owns it.
  let new_base = bundle("platform", "1.1.0", true, false);
  let thematic = doc_only_bundle(
    "myoxus.features.document-templates",
    "1.0.0",
    "business-daily",
    "1.4.0",
    bytes_140.clone(),
  );
  let (split_release, split_catalog) = source_with_bundles(
    &new_base,
    std::slice::from_ref(&thematic),
    &[],
    std::slice::from_ref(&old_base),
  );
  let resolved = validate_feature_release_candidate(
    &split_release,
    &split_catalog,
    &[new_base.clone(), thematic.clone(), old_base.clone()],
    Some((&old_release, &old_catalog, std::slice::from_ref(&old_base))),
  )
  .unwrap();
  assert_eq!(resolved.active, vec![new_base.pin(), thematic.pin()]);

  // Mismatched catalog.bundles vs release.bundles fails closed.
  let mut bad_catalog = split_catalog.clone();
  bad_catalog.bundles.clear();
  assert!(
    assemble_feature_catalogs(&split_release, &bad_catalog, &[new_base.clone(), old_base.clone()])
      .unwrap_err()
      .contains("exact bounded mandatory base")
  );

  // Transferring ownership from first-party base to an operator optional provider is forbidden.
  let (opt_release, opt_catalog) = source(&new_base, std::slice::from_ref(&thematic), &[]);
  assert!(
    validate_feature_release_candidate(
      &opt_release,
      &opt_catalog,
      &[new_base.clone(), thematic.clone()],
      Some((&old_release, &old_catalog, std::slice::from_ref(&old_base))),
    )
    .unwrap_err()
    .contains("native provider ownership cannot transfer")
  );

  // Non-template kinds (e.g. DatabaseCatalog) cannot transfer even between release-pinned bundles.
  let old_base_with_assets = bundle("platform", "1.0.0", true, true);
  let (old_db_release, old_db_catalog) = source(&old_base_with_assets, &[], &[]);
  let shipped_db_bundle = bundle("myoxus.features.databases-extra", "1.0.0", false, false);
  let (db_split_release, db_split_catalog) =
    source_with_bundles(&new_base, std::slice::from_ref(&shipped_db_bundle), &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &db_split_release,
      &db_split_catalog,
      &[new_base.clone(), shipped_db_bundle],
      Some((
        &old_db_release,
        &old_db_catalog,
        std::slice::from_ref(&old_base_with_assets)
      )),
    )
    .unwrap_err()
    .contains("native provider ownership cannot transfer")
  );

  // Downgrading an exported template during a first-party transfer is forbidden.
  let downgraded = doc_only_bundle(
    "myoxus.features.document-templates",
    "1.0.0",
    "business-daily",
    "1.0.0",
    bytes_100,
  );
  let (down_release, down_catalog) = source_with_bundles(&new_base, std::slice::from_ref(&downgraded), &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &down_release,
      &down_catalog,
      &[new_base.clone(), downgraded],
      Some((&old_release, &old_catalog, std::slice::from_ref(&old_base))),
    )
    .unwrap_err()
    .contains("native current source cannot downgrade")
  );

  // Mutating template bytes at an equal version during a first-party transfer is forbidden.
  let mut tampered_bytes = bytes_140;
  tampered_bytes.push(0);
  let tampered = doc_only_bundle(
    "myoxus.features.document-templates",
    "1.0.0",
    "business-daily",
    "1.4.0",
    tampered_bytes,
  );
  let (tamper_release, tamper_catalog) = source_with_bundles(&new_base, std::slice::from_ref(&tampered), &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &tamper_release,
      &tamper_catalog,
      &[new_base, tampered],
      Some((&old_release, &old_catalog, std::slice::from_ref(&old_base))),
    )
    .unwrap_err()
    .contains("immutable native source changed")
  );
}

fn pdf_only_bundle(
  bundle_id: &str,
  bundle_version: &str,
  slug: &str,
  pdf_version: &str,
  main_typ: &[u8],
) -> CapturedFeatureBundle {
  let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/pdf");
  let manifest_raw = std::fs::read(root.join(format!("{slug}/manifest.json"))).unwrap();
  let mut manifest_json: serde_json::Value = serde_json::from_slice(&manifest_raw).unwrap();
  manifest_json["version"] = serde_json::Value::String(pdf_version.into());
  let manifest_bytes = serde_json::to_vec(&manifest_json).unwrap();
  let parsed: myoxus_domain::pdf_template_manifest::PdfTemplateManifest =
    serde_json::from_slice(&manifest_bytes).unwrap();

  let manifest_path = format!("pdf/{slug}/manifest.json");
  let main_path = format!("pdf/{slug}/main.typ");
  let mut files = BTreeMap::from([
    (manifest_path.clone(), manifest_bytes.clone()),
    (main_path.clone(), main_typ.to_vec()),
  ]);
  let mut pdf_files = BTreeMap::from([("main.typ".into(), main_typ.to_vec())]);
  for asset in &parsed.assets {
    if asset == "main.typ" {
      continue;
    }
    let bytes = std::fs::read(root.join(format!("{slug}/{asset}"))).unwrap();
    files.insert(format!("pdf/{slug}/{asset}"), bytes.clone());
    pdf_files.insert(asset.clone(), bytes);
  }
  let manifest_sha = hex::encode(Sha256::digest(&manifest_bytes));
  let component_id = format!("pdf.{slug}");
  let manifest = FeatureBundleManifest {
    format_version: 1,
    id: bundle_id.into(),
    version: bundle_version.into(),
    capabilities: BTreeMap::from([("pdfTemplate".into(), 1)]),
    components: vec![FeatureComponent {
      id: component_id.clone(),
      kind: FeatureComponentKind::PdfTemplate,
      path: manifest_path,
      sha256: manifest_sha,
      native_identity: Some(FeatureBundleIdentity {
        id: slug.into(),
        version: pdf_version.into(),
      }),
      artwork: None,
    }],
    files: files
      .iter()
      .map(|(path, bytes)| (path.clone(), hex::encode(Sha256::digest(bytes))))
      .collect(),
    links: vec![],
    exports: vec![],
  };
  let archive = FeatureArchive::new(serde_json::to_vec(&manifest).unwrap());
  CapturedFeatureBundle {
    inventory: FeatureInventory { manifest, files }.validate().unwrap(),
    archive,
    databases: BTreeMap::new(),
    assistants: BTreeMap::new(),
    workflows: BTreeMap::new(),
    pdf_templates: BTreeMap::from([(
      component_id,
      super::super::CapturedPdfBundle {
        slug: slug.into(),
        manifest: parsed,
        manifest_bytes,
        files: pdf_files,
      },
    )]),
    mail_catalogs: BTreeMap::new(),
    html_catalogs: BTreeMap::new(),
  }
}

#[test]
fn pdf_system_bundle_enforces_first_party_ownership_non_downgrade_and_asset_immutability() {
  let base = bundle("platform", "1.0.0", true, false);
  let pdf_v17 = pdf_only_bundle("myoxus.features.pdf-templates", "1.0.0", "default", "1.7.0", b"// v1.7");
  let (rel_v17, cat_v17) = source_with_bundles(&base, std::slice::from_ref(&pdf_v17), &[], &[]);

  // Valid first-party assembly surfaces the in-memory PDF catalog.
  let resolved = assemble_feature_catalogs(&rel_v17, &cat_v17, &[base.clone(), pdf_v17.clone()]).unwrap();
  assert!(resolved.pdf_catalog.as_ref().unwrap().get("default").is_some());

  // Optional provider attempting to ship a PdfTemplate is rejected fail-closed.
  let (opt_rel, opt_cat) = source(&base, std::slice::from_ref(&pdf_v17), &[]);
  assert!(
    assemble_feature_catalogs(&opt_rel, &opt_cat, &[base.clone(), pdf_v17.clone()])
      .unwrap_err()
      .contains("cannot own first-party system template catalogs")
  );

  // Downgrading a first-party PDF template version is rejected fail-closed.
  let pdf_v16 = pdf_only_bundle("myoxus.features.pdf-templates", "1.1.0", "default", "1.6.0", b"// v1.6");
  let (rel_v16, cat_v16) = source_with_bundles(&base, std::slice::from_ref(&pdf_v16), &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &rel_v16,
      &cat_v16,
      &[base.clone(), pdf_v16],
      Some((&rel_v17, &cat_v17, &[base.clone(), pdf_v17.clone()])),
    )
    .unwrap_err()
    .contains("native current source cannot downgrade")
  );

  // Mutating an asset byte (`main.typ`) at equal PDF template version `1.7.0` is rejected fail-closed.
  let pdf_tampered = pdf_only_bundle(
    "myoxus.features.pdf-templates",
    "1.1.0",
    "default",
    "1.7.0",
    b"// tampered",
  );
  let (rel_tampered, cat_tampered) = source_with_bundles(&base, std::slice::from_ref(&pdf_tampered), &[], &[]);
  assert!(
    validate_feature_release_candidate(
      &rel_tampered,
      &cat_tampered,
      &[base.clone(), pdf_tampered],
      Some((&rel_v17, &cat_v17, &[base.clone(), pdf_v17.clone()])),
    )
    .unwrap_err()
    .contains("immutable native source changed")
  );

  // Duplicate active PDF template slug across two first-party bundles fails closed.
  let pdf_dup = pdf_only_bundle("myoxus.features.pdf-extra", "1.0.0", "default", "1.8.0", b"// v1.8");
  let (rel_dup, cat_dup) = source_with_bundles(&base, &[pdf_v17.clone(), pdf_dup.clone()], &[], &[]);
  let dup_err = assemble_feature_catalogs(&rel_dup, &cat_dup, &[base.clone(), pdf_v17, pdf_dup]).unwrap_err();
  assert!(
    dup_err.contains("duplicate active native provider: default")
      || dup_err.contains("duplicate active PDF template slug"),
    "{dup_err}"
  );

  // MailCatalog & HtmlCatalog: identical content transfers across first-party bundles at equal version,
  // while mutated bytes at equal version, version downgrades, and duplicate active providers fail closed.
  let system_catalog_bundle = |bundle_id: &str, bundle_version: &str, kind: FeatureComponentKind, body: &[u8]| {
    let (cap, comp_id, path, file_key) = match kind {
      FeatureComponentKind::MailCatalog => ("mailCatalog", "mail.catalog", "mail/_layout.html", "_layout.html"),
      FeatureComponentKind::HtmlCatalog => (
        "htmlCatalog",
        "html.catalog",
        "html/public_page.html.tera",
        "public_page.html.tera",
      ),
      _ => unreachable!(),
    };
    let files = BTreeMap::from([(path.to_string(), body.to_vec())]);
    let manifest = FeatureBundleManifest {
      format_version: 1,
      id: bundle_id.into(),
      version: bundle_version.into(),
      capabilities: BTreeMap::from([(cap.into(), 1)]),
      components: vec![FeatureComponent {
        id: comp_id.into(),
        kind,
        path: path.into(),
        sha256: hex::encode(Sha256::digest(body)),
        native_identity: None,
        artwork: None,
      }],
      files: BTreeMap::from([(path.into(), hex::encode(Sha256::digest(body)))]),
      links: vec![],
      exports: vec![],
    };
    let archive = FeatureArchive::new(serde_json::to_vec(&manifest).unwrap());
    let mut mail_catalogs = BTreeMap::new();
    let mut html_catalogs = BTreeMap::new();
    let catalog_files = BTreeMap::from([(file_key.to_string(), body.to_vec())]);
    match kind {
      FeatureComponentKind::MailCatalog => {
        mail_catalogs.insert(
          comp_id.into(),
          super::super::CapturedMailCatalog { files: catalog_files },
        );
      }
      FeatureComponentKind::HtmlCatalog => {
        html_catalogs.insert(
          comp_id.into(),
          super::super::CapturedHtmlCatalog { files: catalog_files },
        );
      }
      _ => unreachable!(),
    }
    CapturedFeatureBundle {
      inventory: FeatureInventory { manifest, files }.validate().unwrap(),
      archive,
      databases: BTreeMap::new(),
      assistants: BTreeMap::new(),
      workflows: BTreeMap::new(),
      pdf_templates: BTreeMap::new(),
      mail_catalogs,
      html_catalogs,
    }
  };

  for (kind, dup_msg) in [
    (
      FeatureComponentKind::MailCatalog,
      "duplicate active native provider: mail-catalog",
    ),
    (
      FeatureComponentKind::HtmlCatalog,
      "duplicate active native provider: html-catalog",
    ),
  ] {
    let old_b = system_catalog_bundle("myoxus.features.sys-a", "1.1.0", kind, b"v1.1");
    let same_transfer = system_catalog_bundle("myoxus.features.sys-b", "1.1.0", kind, b"v1.1");
    let mutated_transfer = system_catalog_bundle("myoxus.features.sys-b", "1.1.0", kind, b"tampered");
    let downgraded = system_catalog_bundle("myoxus.features.sys-b", "1.0.0", kind, b"v1.0");
    let (rel_old, cat_old) = source_with_bundles(&base, std::slice::from_ref(&old_b), &[], &[]);
    let (rel_same, cat_same) = source_with_bundles(&base, std::slice::from_ref(&same_transfer), &[], &[]);
    // Identical catalog files transferred across first-party bundles at equal version succeed.
    validate_feature_release_candidate(
      &rel_same,
      &cat_same,
      &[base.clone(), same_transfer],
      Some((&rel_old, &cat_old, &[base.clone(), old_b.clone()])),
    )
    .expect("identical first-party catalog transfer at equal version must succeed");

    // Mutated bytes at equal version across first-party bundles fail closed.
    let (rel_mut, cat_mut) = source_with_bundles(&base, std::slice::from_ref(&mutated_transfer), &[], &[]);
    assert!(
      validate_feature_release_candidate(
        &rel_mut,
        &cat_mut,
        &[base.clone(), mutated_transfer],
        Some((&rel_old, &cat_old, &[base.clone(), old_b.clone()])),
      )
      .unwrap_err()
      .contains("immutable native source changed")
    );

    // Downgrade fails closed.
    let (rel_down, cat_down) = source_with_bundles(&base, std::slice::from_ref(&downgraded), &[], &[]);
    assert!(
      validate_feature_release_candidate(
        &rel_down,
        &cat_down,
        &[base.clone(), downgraded],
        Some((&rel_old, &cat_old, &[base.clone(), old_b.clone()])),
      )
      .unwrap_err()
      .contains("native current source cannot downgrade")
    );

    // Duplicate active providers fail closed.
    let other_active = system_catalog_bundle("myoxus.features.sys-c", "1.2.0", kind, b"v1.2");
    let (rel_dup2, cat_dup2) = source_with_bundles(&base, &[old_b.clone(), other_active.clone()], &[], &[]);
    assert!(
      assemble_feature_catalogs(&rel_dup2, &cat_dup2, &[base.clone(), old_b, other_active])
        .unwrap_err()
        .contains(dup_msg)
    );
  }
}
