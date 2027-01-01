// SPDX-License-Identifier: AGPL-3.0-or-later
//! Bounded archive admission projects captured bytes into existing native decoders.
use crate::{
  assistant_packages::{decode_assistant_package_catalog, decode_assistant_package_sources},
  database_templates::decode_database_template_sources_with_core_provider,
  mail::{MailTemplateRenderer, required_mail_catalog_files},
  template_files::{decode_yaml, read_confined_file},
};
use myoxus_application::{
  feature_bundle::{
    CapturedFeatureBundle, CapturedHtmlCatalog, CapturedMailCatalog, CapturedPdfBundle, FeatureArchive,
    FeatureAssistantSources, FeatureDatabaseSources, FeatureInventory, canonical_feature_path,
    resolve_feature_task_core,
  },
  template_registry::bundle::{
    NestedArchiveBudget, TemplateBundleZipLimits, TemplateInputFormat, ValidationSeverity, parse_bundle_with_limits,
    validate_content_checksum, validate_manifest,
  },
};
use myoxus_domain::{
  database::{DatabaseTemplateCatalogSource, DatabaseTemplateTaskCore},
  feature_bundle::*,
  pdf_template_manifest::PdfTemplateManifest,
  repositories::{RepoResult, RepositoryError},
};
use myoxus_pdf_export::template_v2::TYPST_ENGINE_VERSION;
use myoxus_public_render::{HTML_CATALOG_FILES, HtmlRenderer};

use std::{
  collections::{BTreeMap, BTreeSet},
  io::Read,
  path::Path,
};

pub(super) fn invalid(path: &str, message: impl std::fmt::Display) -> RepositoryError {
  RepositoryError::Validation(format!("Feature Bundle {path}: {message}"))
}
pub(super) fn archive_limits() -> TemplateBundleZipLimits {
  TemplateBundleZipLimits {
    max_entries: 4096,
    ..TemplateBundleZipLimits::default()
  }
}
/// Read an explicit archive path through the same nonblocking regular-file
/// boundary as source capture; directories, FIFOs and symlinks fail closed.
pub fn read_feature_bundle_file(path: &Path, platform: &[CapturedFeatureBundle]) -> RepoResult<CapturedFeatureBundle> {
  let absolute = std::path::absolute(path).map_err(|error| invalid("archive", error))?;
  let filename = absolute
    .file_name()
    .and_then(|name| name.to_str())
    .filter(|name| canonical_feature_path(name))
    .ok_or_else(|| invalid("archive", "expected a normal archive filename"))?;
  let parent = absolute
    .parent()
    .ok_or_else(|| invalid("archive", "archive parent missing"))?;
  for ancestor in absolute.ancestors() {
    let metadata = std::fs::symlink_metadata(ancestor).map_err(|error| invalid(filename, error))?;
    if metadata.file_type().is_symlink() {
      return Err(invalid(filename, "archive path contains a symlink"));
    }
  }
  let root = parent.canonicalize().map_err(|error| invalid(filename, error))?;
  let bytes = read_confined_file(&root, filename, 200 * 1024 * 1024, "Feature Bundle")?;
  read_feature_bundle_with_platform(&bytes, platform)
}

pub fn read_feature_bundle(bytes: &[u8]) -> RepoResult<CapturedFeatureBundle> {
  read_feature_bundle_with_platform(bytes, &[])
}

/// Platform inputs are already captured pins. Only an explicit native TaskCore
/// link may add their bytes to a Database decoder's private namespace.
pub fn read_feature_bundle_with_platform(
  bytes: &[u8],
  platform: &[CapturedFeatureBundle],
) -> RepoResult<CapturedFeatureBundle> {
  let mut budget = NestedArchiveBudget::new(archive_limits());
  if bytes.is_empty() || bytes.len() > 200 * 1024 * 1024 {
    return Err(invalid("archive", "archive byte limit exceeded"));
  }
  read_feature_bundle_with_budget(&FeatureArchive::new(bytes.to_vec()), platform, &mut budget)
}

/// Source-set decoding shares this budget across wrappers and every native ZIP
/// layer. Standalone archive callers retain their own independent budget.
pub(super) fn read_feature_bundle_with_budget(
  captured: &FeatureArchive,
  platform: &[CapturedFeatureBundle],
  budget: &mut NestedArchiveBudget,
) -> RepoResult<CapturedFeatureBundle> {
  let bytes = captured.as_ref();
  if bytes.is_empty() || bytes.len() > 200 * 1024 * 1024 {
    return Err(invalid("archive", "archive byte limit exceeded"));
  }
  let (mut archive, index) = budget.open(bytes).map_err(|error| invalid("archive", error))?;
  let mut files = BTreeMap::new();
  // The shared inspector rejects aliases/case-folded duplicates and symlinks.
  // Require the raw spelling too, so by-name access can never resolve an alias.
  for i in 0..archive.len() {
    let mut member = archive.by_index(i).map_err(|error| invalid("archive", error))?;
    let name = member.name().map_err(|error| invalid("archive", error))?.into_owned();
    if member.is_dir()
      || member
        .unix_mode()
        .is_some_and(|mode| !matches!(mode & 0o170000, 0 | 0o100000))
      || !canonical_feature_path(&name)
      || !index.entries.iter().any(|entry| entry.name == name && !entry.directory)
    {
      return Err(invalid(&name, "noncanonical or non-file ZIP member"));
    }
    let mut content = Vec::new();
    member
      .by_ref()
      .take(50 * 1024 * 1024 + 1)
      .read_to_end(&mut content)
      .map_err(|error| invalid(&name, error))?;
    if content.len() as u64 != member.size() || content.len() > 50 * 1024 * 1024 {
      return Err(invalid(&name, "entry byte limit or size mismatch"));
    }
    if files.insert(name.clone(), content).is_some() {
      return Err(invalid(&name, "duplicate ZIP member"));
    }
  }
  let manifest_bytes = files
    .remove("manifest.yaml")
    .ok_or_else(|| invalid("manifest.yaml", "manifest missing"))?;
  if manifest_bytes.len() > 4 * 1024 * 1024 {
    return Err(invalid("manifest.yaml", "manifest byte limit exceeded"));
  }
  let manifest: FeatureBundleManifest =
    decode_yaml(&manifest_bytes).map_err(|error| invalid("manifest.yaml", error))?;
  let inventory = FeatureInventory { manifest, files }
    .validate()
    .map_err(|error| invalid("manifest.yaml", error))?;
  let manifest = &inventory.manifest;
  let files = &inventory.files;
  let mut used = BTreeSet::new();
  let mut databases = BTreeMap::new();
  let mut assistants = BTreeMap::new();
  let mut workflows = BTreeMap::new();
  let mut pdf_templates = BTreeMap::new();
  let mut mail_catalogs = BTreeMap::new();
  let mut html_catalogs = BTreeMap::new();
  let mut documents: BTreeMap<(FeatureComponentKind, String), FeatureBundleIdentity> = BTreeMap::new();
  for component in &manifest.components {
    let component_bytes = payload(files, &component.path, &mut used)?;
    match component.kind {
      FeatureComponentKind::DatabaseCatalog => {
        let prefix = catalog_prefix(&component.path)?;
        let source: DatabaseTemplateCatalogSource =
          decode_yaml(component_bytes).map_err(|error| invalid(&component.path, error))?;
        let mut namespace = BTreeMap::from([("catalog.yaml".into(), component_bytes.to_vec())]);
        for entry in &source.templates {
          for reference in &entry.definitions {
            let path = format!("{prefix}{}", reference.path);
            let bytes = payload(files, &path, &mut used)?;
            namespace.insert(reference.path.clone(), bytes.to_vec());
          }
          for reference in &entry.updates {
            let path = format!("{prefix}{}", reference.path);
            let bytes = payload(files, &path, &mut used)?;
            namespace.insert(reference.path.clone(), bytes.to_vec());
          }
        }
        let (catalog, definitions, updates) =
          decode_database_template_sources_with_core_provider(&namespace, |definition, core| {
            let path = format!("{prefix}{}", core.path);
            let provided = resolve_feature_task_core(
              &manifest.links,
              &component.id,
              &definition.id,
              &definition.version,
              core,
              platform,
            )
            .map_err(|error| invalid(&path, error))?;
            match (files.get(&path), provided) {
              (Some(local), Some(provided)) => {
                if local != &provided {
                  return Err(invalid(&path, "local Task core differs from pinned platform source"));
                }
                used.insert(path);
                Ok(local.clone())
              }
              (None, Some(provided)) => Ok(provided),
              (Some(local), None) => {
                used.insert(path);
                Ok(local.clone())
              }
              (None, None) => Err(invalid(
                &path,
                "native Task core is missing and has no pinned platform dependency",
              )),
            }
          })
          .map_err(|error| invalid(&component.path, error))?;
        databases.insert(
          component.id.clone(),
          FeatureDatabaseSources {
            catalog,
            definitions,
            updates,
          },
        );
      }
      FeatureComponentKind::AssistantCatalog => {
        let prefix = catalog_prefix(&component.path)?;
        let source =
          decode_assistant_package_catalog(component_bytes).map_err(|error| invalid(&component.path, error))?;
        let mut namespace = BTreeMap::from([("catalog.yaml".into(), component_bytes.to_vec())]);
        for entry in &source.packages {
          for reference in &entry.definitions {
            let path = format!("{prefix}{}", reference.path);
            namespace.insert(reference.path.clone(), payload(files, &path, &mut used)?.to_vec());
          }
        }
        let (catalog, definitions) =
          decode_assistant_package_sources(&namespace).map_err(|error| invalid(&component.path, error))?;
        assistants.insert(component.id.clone(), FeatureAssistantSources { catalog, definitions });
      }
      FeatureComponentKind::TaskCore => {
        if component_bytes.len() > 4 * 1024 * 1024 {
          return Err(invalid(&component.path, "native Task core byte limit exceeded"));
        }
        let core: DatabaseTemplateTaskCore =
          decode_yaml(component_bytes).map_err(|error| invalid(&component.path, error))?;
        if core.format_version != 1
          || component.native_identity.as_ref()
            != Some(&FeatureBundleIdentity {
              id: core.id,
              version: core.version,
            })
        {
          return Err(invalid(&component.path, "native Task core identity/version mismatch"));
        }
      }
      FeatureComponentKind::DocumentTemplate => {
        let cache_key = (FeatureComponentKind::DocumentTemplate, component.path.clone());
        let identity = if let Some(identity) = documents.get(&cache_key) {
          identity.clone()
        } else {
          let identity = document_identity(component_bytes, &component.path, budget)?;
          documents.insert(cache_key, identity.clone());
          identity
        };
        if component.native_identity.as_ref() != Some(&identity) {
          return Err(invalid(&component.path, "native document identity/version mismatch"));
        }
      }
      FeatureComponentKind::PresentationTemplate => {
        let cache_key = (FeatureComponentKind::PresentationTemplate, component.path.clone());
        let identity = if let Some(identity) = documents.get(&cache_key) {
          identity.clone()
        } else {
          let identity = presentation_identity(component_bytes, &component.path, budget)?;
          documents.insert(cache_key, identity.clone());
          identity
        };
        if component.native_identity.as_ref() != Some(&identity) {
          return Err(invalid(
            &component.path,
            "native presentation identity/version mismatch",
          ));
        }
      }
      FeatureComponentKind::DiagramTemplate => {
        let cache_key = (FeatureComponentKind::DiagramTemplate, component.path.clone());
        let identity = if let Some(identity) = documents.get(&cache_key) {
          identity.clone()
        } else {
          let identity = diagram_identity(component_bytes, &component.path, budget)?;
          documents.insert(cache_key, identity.clone());
          identity
        };
        if component.native_identity.as_ref() != Some(&identity) {
          return Err(invalid(&component.path, "native diagram identity/version mismatch"));
        }
      }
      FeatureComponentKind::PdfTemplate => {
        let (pdf_root, slug_dir, expected_slug) = pdf_manifest_prefixes(&component.path)?;
        let manifest = parse_and_validate_pdf_manifest(component_bytes, expected_slug, &component.path)?;
        if component
          .native_identity
          .as_ref()
          .is_none_or(|identity| identity.id != manifest.id || identity.version != manifest.version)
        {
          return Err(invalid(&component.path, "PDF template identity/version mismatch"));
        }
        let mut pdf_files = BTreeMap::new();
        let mut pdf_total = component_bytes.len();
        for asset in &manifest.assets {
          let archive_path = if manifest.id.starts_with("presentation-") && asset.starts_with("vendor/") {
            format!("{pdf_root}{asset}")
          } else {
            format!("{slug_dir}{asset}")
          };
          let bytes = payload(files, &archive_path, &mut used)?;
          pdf_total = pdf_total
            .checked_add(bytes.len())
            .ok_or_else(|| invalid(&component.path, "PDF template byte size overflow"))?;
          if bytes.len() > 4 * 1024 * 1024 || pdf_total > 16 * 1024 * 1024 {
            return Err(invalid(&component.path, "PDF template bundle exceeds byte limit"));
          }
          pdf_files.insert(asset.clone(), bytes.to_vec());
        }
        pdf_templates.insert(
          component.id.clone(),
          CapturedPdfBundle {
            slug: manifest.id.clone(),
            manifest,
            manifest_bytes: component_bytes.to_vec(),
            files: pdf_files,
          },
        );
      }
      FeatureComponentKind::MailCatalog => {
        let prefix = mail_catalog_prefix(&component.path)?;
        let mut mail_files = BTreeMap::new();
        let mut mail_total = 0usize;
        for relative in required_mail_catalog_files() {
          let archive_path = format!("{prefix}{relative}");
          let bytes = payload(files, &archive_path, &mut used)?;
          mail_total = mail_total
            .checked_add(bytes.len())
            .ok_or_else(|| invalid(&component.path, "Mail catalog byte size overflow"))?;
          if bytes.len() > 4 * 1024 * 1024 || mail_total > 16 * 1024 * 1024 {
            return Err(invalid(&component.path, "Mail catalog exceeds byte limit"));
          }
          mail_files.insert(relative, bytes.to_vec());
        }
        MailTemplateRenderer::from_files(&mail_files).map_err(|error| invalid(&component.path, error))?;
        mail_catalogs.insert(component.id.clone(), CapturedMailCatalog { files: mail_files });
      }
      FeatureComponentKind::HtmlCatalog => {
        let prefix = html_catalog_prefix(&component.path)?;
        let mut html_files = BTreeMap::new();
        let mut html_total = 0usize;
        for &relative in HTML_CATALOG_FILES {
          let archive_path = format!("{prefix}{relative}");
          let bytes = payload(files, &archive_path, &mut used)?;
          html_total = html_total
            .checked_add(bytes.len())
            .ok_or_else(|| invalid(&component.path, "HTML catalog byte size overflow"))?;
          if bytes.len() > 1024 * 1024 || html_total > 8 * 1024 * 1024 {
            return Err(invalid(&component.path, "HTML catalog exceeds byte limit"));
          }
          html_files.insert(relative.to_string(), bytes.to_vec());
        }
        HtmlRenderer::from_files(html_files.clone()).map_err(|error| invalid(&component.path, error))?;
        html_catalogs.insert(component.id.clone(), CapturedHtmlCatalog { files: html_files });
      }
      FeatureComponentKind::Workflow => {
        if component_bytes.len() > 4 * 1024 * 1024 {
          return Err(invalid(&component.path, "native workflow byte limit exceeded"));
        }
        let workflow: myoxus_domain::assistant_package::AssistantWorkflowSource =
          decode_yaml(component_bytes).map_err(|error| invalid(&component.path, error))?;
        myoxus_application::feature_bundle::validate_assistant_workflow_source(&workflow)
          .map_err(|error| invalid(&component.path, error))?;
        if component
          .native_identity
          .as_ref()
          .is_none_or(|identity| identity.id != workflow.id || identity.version != workflow.version)
        {
          return Err(invalid(&component.path, "native workflow identity mismatch"));
        }
        workflows.insert(component.id.clone(), workflow);
      }
      FeatureComponentKind::Artwork => {}
    }
  }
  if let Some(path) = files.keys().find(|path| !used.contains(*path)) {
    return Err(invalid(path, "undeclared native closure member"));
  }
  Ok(CapturedFeatureBundle {
    inventory,
    archive: captured.clone(),
    databases,
    assistants,
    workflows,
    pdf_templates,
    mail_catalogs,
    html_catalogs,
  })
}
fn payload<'a>(files: &'a BTreeMap<String, Vec<u8>>, path: &str, used: &mut BTreeSet<String>) -> RepoResult<&'a [u8]> {
  if !canonical_feature_path(path) {
    return Err(invalid(path, "noncanonical native file reference"));
  }
  let bytes = files
    .get(path)
    .ok_or_else(|| invalid(path, "declared native file missing"))?;
  used.insert(path.into());
  Ok(bytes)
}
pub(super) fn catalog_prefix(path: &str) -> RepoResult<&str> {
  path
    .strip_suffix("catalog.yaml")
    .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
    .ok_or_else(|| invalid(path, "native catalog component root must be catalog.yaml"))
}

/// Split `pdf/<slug>/manifest.json` into `("pdf/", "pdf/<slug>/", "<slug>")`.
pub(super) fn pdf_manifest_prefixes(path: &str) -> RepoResult<(&str, &str, &str)> {
  let slug_dir = path
    .strip_suffix("manifest.json")
    .filter(|dir| dir.ends_with('/'))
    .ok_or_else(|| invalid(path, "PDF template component path must end with <slug>/manifest.json"))?;
  let without_trailing = &slug_dir[..slug_dir.len() - 1];
  let (pdf_root, slug) = match without_trailing.rsplit_once('/') {
    Some((parent, slug)) if !slug.is_empty() => (&slug_dir[..=parent.len()], slug),
    None if !without_trailing.is_empty() => ("", without_trailing),
    _ => {
      return Err(invalid(
        path,
        "PDF template component path must include a template slug",
      ));
    }
  };
  Ok((pdf_root, slug_dir, slug))
}

pub(super) fn mail_catalog_prefix(path: &str) -> RepoResult<&str> {
  path
    .strip_suffix("_layout.html")
    .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
    .ok_or_else(|| invalid(path, "Mail catalog component path must end with _layout.html"))
}

pub(super) fn html_catalog_prefix(path: &str) -> RepoResult<&str> {
  path
    .strip_suffix("public_page.html.tera")
    .filter(|prefix| prefix.is_empty() || prefix.ends_with('/'))
    .ok_or_else(|| invalid(path, "HTML catalog component path must end with public_page.html.tera"))
}

/// Shared strict parser/validator for first-party system Typst PDF manifests.
pub(super) fn parse_and_validate_pdf_manifest(
  bytes: &[u8],
  expected_slug: &str,
  path: &str,
) -> RepoResult<PdfTemplateManifest> {
  if bytes.is_empty() || bytes.len() > 256 * 1024 {
    return Err(invalid(path, "PDF manifest is empty or exceeds size limit"));
  }
  let manifest: PdfTemplateManifest = serde_json::from_slice(bytes).map_err(|error| invalid(path, error))?;
  manifest
    .validate_package_metadata()
    .and_then(|_| manifest.validate_locale())
    .and_then(|_| manifest.validate_engine_compatibility(TYPST_ENGINE_VERSION))
    .map_err(|error| invalid(path, error))?;
  if manifest.id != expected_slug
    || !manifest.entry.ends_with(".typ")
    || manifest.assets.is_empty()
    || manifest.assets.len() > 256
    || !manifest.assets.contains(&manifest.entry)
  {
    return Err(invalid(path, "PDF manifest has invalid identity, entry, or assets"));
  }
  let language = &manifest.capabilities.language;
  let mut locales = std::collections::HashSet::new();
  if language.kind != "enum" || language.values.is_empty() || !language.values.contains(&language.default) {
    return Err(invalid(path, "PDF manifest has invalid locale capabilities"));
  }
  for locale in &language.values {
    let mut parts = locale.split('-');
    let base = parts.next().unwrap_or_default();
    let mut locale_manifest = manifest.clone();
    locale_manifest.capabilities.language.default = base.to_ascii_lowercase();
    if !(2..=8).contains(&base.len())
      || !base.bytes().all(|c| c.is_ascii_alphabetic())
      || parts.any(|part| part.is_empty() || part.len() > 8 || !part.bytes().all(|c| c.is_ascii_alphanumeric()))
      || locale_manifest.validate_locale().is_err()
      || !locales.insert(locale.to_ascii_lowercase())
    {
      return Err(invalid(path, format!("PDF manifest has invalid locale: {locale}")));
    }
  }
  let mut seen_assets = BTreeSet::new();
  for asset in &manifest.assets {
    if asset.is_empty()
      || asset == "manifest.json"
      || asset.len() > 256
      || asset.split('/').any(|p| p.is_empty() || p == "." || p == "..")
      || asset.chars().any(|c| !c.is_ascii_alphanumeric() && !"/._-".contains(c))
      || !seen_assets.insert(asset.as_str())
    {
      return Err(invalid(
        path,
        format!("PDF manifest has invalid or duplicate asset path: {asset}"),
      ));
    }
  }
  Ok(manifest)
}
pub(super) fn document_identity(
  bytes: &[u8],
  path: &str,
  budget: &mut NestedArchiveBudget,
) -> RepoResult<FeatureBundleIdentity> {
  budget.account(bytes).map_err(|error| invalid(path, error))?;
  let parsed = parse_bundle_with_limits(bytes, archive_limits()).map_err(|error| invalid(path, error))?;
  if parsed.format != TemplateInputFormat::TemplateBundle {
    return Err(invalid(
      path,
      "document component requires a canonical native TemplateBundle",
    ));
  }
  if let Some(error) = validate_manifest(&parsed.manifest)
    .into_iter()
    .find(|error| matches!(error.severity, ValidationSeverity::Error))
  {
    return Err(invalid(path, error.message));
  }
  validate_content_checksum(&parsed.manifest, &parsed.content_checksum)
    .map_err(|error| invalid(path, error.message))?;
  for content in std::iter::once(&parsed.content_bytes).chain(parsed.localized_contents.values()) {
    if content.starts_with(b"PK") {
      budget.account(content).map_err(|error| invalid(path, error))?;
    }
  }
  Ok(FeatureBundleIdentity {
    id: parsed.manifest.template_id,
    version: parsed.manifest.version,
  })
}
pub(super) fn presentation_identity(
  bytes: &[u8],
  path: &str,
  budget: &mut NestedArchiveBudget,
) -> RepoResult<FeatureBundleIdentity> {
  budget.account(bytes).map_err(|error| invalid(path, error))?;
  let parsed = parse_bundle_with_limits(bytes, archive_limits()).map_err(|error| invalid(path, error))?;
  if parsed.format != TemplateInputFormat::PresentationTemplateBundle
    || parsed.manifest.kind.as_deref() != Some("presentation")
  {
    return Err(invalid(
      path,
      "presentation component requires a canonical native PresentationTemplateBundle",
    ));
  }
  if let Some(error) = validate_manifest(&parsed.manifest)
    .into_iter()
    .find(|error| matches!(error.severity, ValidationSeverity::Error))
  {
    return Err(invalid(path, error.message));
  }
  validate_content_checksum(&parsed.manifest, &parsed.content_checksum)
    .map_err(|error| invalid(path, error.message))?;
  if parsed.content_bytes.starts_with(b"PK") {
    budget
      .account(&parsed.content_bytes)
      .map_err(|error| invalid(path, error))?;
  }
  if let Some(master) = parsed.master_potx_bytes.as_deref() {
    budget.account(master).map_err(|error| invalid(path, error))?;
  }
  Ok(FeatureBundleIdentity {
    id: parsed.manifest.template_id,
    version: parsed.manifest.version,
  })
}
pub(super) fn diagram_identity(
  bytes: &[u8],
  path: &str,
  budget: &mut NestedArchiveBudget,
) -> RepoResult<FeatureBundleIdentity> {
  budget.account(bytes).map_err(|error| invalid(path, error))?;
  let parsed = parse_bundle_with_limits(bytes, archive_limits()).map_err(|error| invalid(path, error))?;
  if parsed.format != TemplateInputFormat::DiagramTemplateBundle || parsed.manifest.kind.as_deref() != Some("diagram") {
    return Err(invalid(
      path,
      "diagram component requires a canonical native DiagramTemplateBundle",
    ));
  }
  if let Some(error) = validate_manifest(&parsed.manifest)
    .into_iter()
    .find(|error| matches!(error.severity, ValidationSeverity::Error))
  {
    return Err(invalid(path, error.message));
  }
  validate_content_checksum(&parsed.manifest, &parsed.content_checksum)
    .map_err(|error| invalid(path, error.message))?;
  Ok(FeatureBundleIdentity {
    id: parsed.manifest.template_id,
    version: parsed.manifest.version,
  })
}
