// SPDX-License-Identifier: AGPL-3.0-or-later
//! Capture explicit authoring roots; packing never searches a checkout or copies providers.
use super::{
  CapturedFeatureSourceSet,
  archive::{
    archive_limits, catalog_prefix, diagram_identity, document_identity, html_catalog_prefix, invalid,
    mail_catalog_prefix, parse_and_validate_pdf_manifest, pdf_manifest_prefixes, presentation_identity,
  },
  pack::pack_captured_feature_bundle,
  read_feature_bundle_with_platform,
};
use crate::{
  assistant_packages::capture_assistant_package_files_at,
  database_templates::capture_database_template_files_at,
  mail::{MailTemplateRenderer, required_mail_catalog_files},
  pdf_export::SYSTEM_TEMPLATE_SLUGS,
  template_files::{decode_yaml, read_confined_file},
};
use myoxus_application::{
  feature_bundle::{
    CapturedFeatureBundle, CapturedHtmlCatalog, CapturedMailCatalog, CapturedPdfBundle, CapturedPdfCatalog,
    MAX_FEATURE_COMPONENTS, MAX_RELEASE_SHIPPED_BUNDLES, assemble_feature_catalogs, canonical_feature_path,
    resolve_feature_task_core, validate_feature_native_sources, validate_feature_references,
  },
  template_registry::bundle::NestedArchiveBudget,
};
use myoxus_domain::{database::DatabaseTemplateTaskCore, feature_bundle::*, repositories::RepoResult};
use myoxus_public_render::{HTML_CATALOG_FILES, HtmlRenderer};
use sha2::{Digest, Sha256};
use std::{
  collections::{BTreeMap, BTreeSet},
  path::Path,
};

/// Read one explicit authoring file through native capture's regular-file,
/// symlink and byte boundary. The caller owns the aggregate candidate budget.
pub fn read_feature_source_file(root: &Path, relative: &str, max_bytes: usize) -> RepoResult<Vec<u8>> {
  if !canonical_feature_path(relative) {
    return Err(invalid(relative, "noncanonical authoring file path"));
  }
  let root = root.canonicalize().map_err(|error| invalid(relative, error))?;
  read_confined_file(&root, relative, max_bytes, "Feature Bundle")
}

pub fn capture_feature_source(root: &Path, manifest_path: &str) -> RepoResult<CapturedFeatureBundle> {
  capture_feature_source_with_platform(root, manifest_path, &[])
}

/// Strictly decode and validate an authoring `shipped.yaml` index inside `root`.
pub fn read_shipped_feature_manifest_set(root: &Path, manifest_path: &str) -> RepoResult<ShippedFeatureManifestSet> {
  if !canonical_feature_path(manifest_path) || !manifest_path.ends_with(".yaml") {
    return Err(invalid(manifest_path, "noncanonical shipped manifest index path"));
  }
  let root = root.canonicalize().map_err(|error| invalid(manifest_path, error))?;
  let bytes = read_confined_file(&root, manifest_path, 4 * 1024 * 1024, "Feature Bundle")?;
  let set: ShippedFeatureManifestSet = decode_yaml(&bytes).map_err(|error| invalid(manifest_path, error))?;
  if set.format_version != 1 {
    return Err(invalid(manifest_path, "unsupported shipped manifest formatVersion"));
  }
  if set.bundles.len() > MAX_RELEASE_SHIPPED_BUNDLES {
    return Err(invalid(manifest_path, "shipped bundle count exceeds release bound"));
  }
  if !canonical_feature_path(&set.base) || !set.base.ends_with(".yaml") {
    return Err(invalid(&set.base, "noncanonical base manifest path in shipped index"));
  }
  let mut seen = BTreeSet::from([set.base.as_str()]);
  for path in &set.bundles {
    if !canonical_feature_path(path) || !path.ends_with(".yaml") {
      return Err(invalid(path, "noncanonical bundle manifest path in shipped index"));
    }
    if !seen.insert(path.as_str()) {
      return Err(invalid(path, "duplicate manifest path in shipped index"));
    }
  }
  Ok(set)
}

/// Capture the complete shipped authoring set from `features/shipped.yaml`
/// (falling back cleanly to single `features/base/manifest.yaml` when absent)
/// and validate the assembled multi-bundle selection.
pub fn capture_shipped_feature_source_set(root: &Path) -> RepoResult<CapturedFeatureSourceSet> {
  let root = root
    .canonicalize()
    .map_err(|error| invalid("features/shipped.yaml", error))?;
  let manifest_set = match std::fs::symlink_metadata(root.join("features/shipped.yaml")) {
    Err(error) if error.kind() == std::io::ErrorKind::NotFound => ShippedFeatureManifestSet {
      format_version: 1,
      base: "features/base/manifest.yaml".into(),
      bundles: Vec::new(),
    },
    _ => read_shipped_feature_manifest_set(&root, "features/shipped.yaml")?,
  };
  let base = capture_feature_source(&root, &manifest_set.base)?;
  validate_feature_native_sources(&base, &[]).map_err(|error| invalid(&manifest_set.base, error))?;
  validate_feature_references(&base, &[]).map_err(|error| invalid(&manifest_set.base, error))?;

  let mut bundles = vec![base.clone()];
  let mut bundle_pins = Vec::with_capacity(manifest_set.bundles.len());
  let mut seen_ids = BTreeSet::from([base.manifest.id.clone()]);
  for bundle_path in &manifest_set.bundles {
    let thematic = capture_feature_source_with_platform(&root, bundle_path, std::slice::from_ref(&base))?;
    if thematic.manifest.id == "myoxus.features.base" || !seen_ids.insert(thematic.manifest.id.clone()) {
      return Err(invalid(
        bundle_path,
        format!("invalid or duplicate shipped bundle id: {}", thematic.manifest.id),
      ));
    }
    validate_feature_native_sources(&thematic, std::slice::from_ref(&base))
      .map_err(|error| invalid(bundle_path, error))?;
    validate_feature_references(&thematic, std::slice::from_ref(&base)).map_err(|error| invalid(bundle_path, error))?;
    bundle_pins.push(thematic.pin());
    bundles.push(thematic);
  }
  let release = FeatureReleaseDescriptor {
    format_version: 1,
    base: base.pin(),
    bundles: bundle_pins.clone(),
  };
  let catalog = FeatureBundleCatalogSource {
    format_version: 1,
    base: base.pin(),
    bundles: bundle_pins,
    optional: Vec::new(),
    retained: Vec::new(),
  };
  let resolved =
    assemble_feature_catalogs(&release, &catalog, &bundles).map_err(|error| invalid("features/shipped.yaml", error))?;
  Ok(CapturedFeatureSourceSet {
    release,
    catalog,
    bundles,
    resolved,
  })
}

/// Every local payload belongs to the explicit root. Platform cores enter only
/// the native decoder namespace and never become locally owned archive members.
pub fn capture_feature_source_with_platform(
  root: &Path,
  manifest_path: &str,
  platform: &[CapturedFeatureBundle],
) -> RepoResult<CapturedFeatureBundle> {
  if !canonical_feature_path(manifest_path) || !manifest_path.ends_with(".yaml") {
    return Err(invalid(manifest_path, "noncanonical source manifest path"));
  }
  let root = root.canonicalize().map_err(|error| invalid(manifest_path, error))?;
  let source_bytes = read_confined_file(&root, manifest_path, 4 * 1024 * 1024, "Feature Bundle")?;
  let source: FeatureBundleSource = decode_yaml(&source_bytes).map_err(|error| invalid(manifest_path, error))?;
  if source.components.is_empty() || source.components.len() > MAX_FEATURE_COMPONENTS {
    return Err(invalid(manifest_path, "invalid component count"));
  }
  let mut files = BTreeMap::new();
  let mut total = 0usize;
  for component in &source.components {
    if !canonical_feature_path(&component.path) {
      return Err(invalid(&component.path, "noncanonical component path"));
    }
    match component.kind {
      FeatureComponentKind::DatabaseCatalog => {
        let prefix = catalog_prefix(&component.path)?;
        let mut external = BTreeSet::new();
        let native = capture_database_template_files_at(&root, &component.path, |definition, core| {
          let bytes = resolve_feature_task_core(
            &source.links,
            &component.id,
            &definition.id,
            &definition.version,
            core,
            platform,
          )
          .map_err(|error| invalid(&component.path, error))?;
          if bytes.is_some() {
            external.insert(core.path.clone());
          }
          Ok(bytes)
        })
        .map_err(|error| invalid(&component.path, error))?;
        for (path, bytes) in native {
          if !external.contains(&path) {
            insert_file(&mut files, &mut total, format!("{prefix}{path}"), bytes)?;
          }
        }
      }
      FeatureComponentKind::AssistantCatalog => {
        let prefix = catalog_prefix(&component.path)?;
        for (path, bytes) in
          capture_assistant_package_files_at(&root, &component.path).map_err(|error| invalid(&component.path, error))?
        {
          insert_file(&mut files, &mut total, format!("{prefix}{path}"), bytes)?;
        }
      }
      FeatureComponentKind::PdfTemplate => {
        let (pdf_root, slug_dir, expected_slug) = pdf_manifest_prefixes(&component.path)?;
        let manifest_bytes = read_confined_file(&root, &component.path, 256 * 1024, "Feature Bundle")?;
        let manifest = parse_and_validate_pdf_manifest(&manifest_bytes, expected_slug, &component.path)?;
        insert_file(&mut files, &mut total, component.path.clone(), manifest_bytes)?;
        for asset in &manifest.assets {
          let rel = if manifest.id.starts_with("presentation-") && asset.starts_with("vendor/") {
            format!("{pdf_root}{asset}")
          } else {
            format!("{slug_dir}{asset}")
          };
          let bytes = read_confined_file(&root, &rel, 4 * 1024 * 1024, "Feature Bundle")?;
          insert_file(&mut files, &mut total, rel, bytes)?;
        }
      }
      FeatureComponentKind::MailCatalog => {
        let prefix = mail_catalog_prefix(&component.path)?;
        for relative in required_mail_catalog_files() {
          let rel = format!("{prefix}{relative}");
          let bytes = read_confined_file(&root, &rel, 4 * 1024 * 1024, "Feature Bundle")?;
          insert_file(&mut files, &mut total, rel, bytes)?;
        }
      }
      FeatureComponentKind::HtmlCatalog => {
        let prefix = html_catalog_prefix(&component.path)?;
        for &relative in HTML_CATALOG_FILES {
          let rel = format!("{prefix}{relative}");
          let bytes = read_confined_file(&root, &rel, 1024 * 1024, "Feature Bundle")?;
          insert_file(&mut files, &mut total, rel, bytes)?;
        }
      }
      FeatureComponentKind::TaskCore
      | FeatureComponentKind::DocumentTemplate
      | FeatureComponentKind::PresentationTemplate
      | FeatureComponentKind::DiagramTemplate
      | FeatureComponentKind::Artwork
      | FeatureComponentKind::Workflow => {
        let max_bytes = if matches!(
          component.kind,
          FeatureComponentKind::TaskCore | FeatureComponentKind::Workflow
        ) {
          4 * 1024 * 1024
        } else {
          50 * 1024 * 1024
        };
        let bytes = read_confined_file(&root, &component.path, max_bytes, "Feature Bundle")?;
        insert_file(&mut files, &mut total, component.path.clone(), bytes)?;
      }
    }
  }
  let mut budget = NestedArchiveBudget::new(archive_limits());
  let mut components = Vec::new();
  for component in source.components {
    let bytes = &files[&component.path];
    let native_identity = match component.kind {
      FeatureComponentKind::TaskCore => {
        let core: DatabaseTemplateTaskCore = decode_yaml(bytes).map_err(|error| invalid(&component.path, error))?;
        Some(FeatureBundleIdentity {
          id: core.id,
          version: core.version,
        })
      }
      FeatureComponentKind::DocumentTemplate => Some(document_identity(bytes, &component.path, &mut budget)?),
      FeatureComponentKind::PresentationTemplate => Some(presentation_identity(bytes, &component.path, &mut budget)?),
      FeatureComponentKind::DiagramTemplate => Some(diagram_identity(bytes, &component.path, &mut budget)?),
      FeatureComponentKind::PdfTemplate => {
        let (_, _, expected_slug) = pdf_manifest_prefixes(&component.path)?;
        let manifest = parse_and_validate_pdf_manifest(bytes, expected_slug, &component.path)?;
        Some(FeatureBundleIdentity {
          id: manifest.id,
          version: manifest.version,
        })
      }
      FeatureComponentKind::Workflow => {
        let workflow: myoxus_domain::assistant_package::AssistantWorkflowSource =
          decode_yaml(bytes).map_err(|error| invalid(&component.path, error))?;
        Some(FeatureBundleIdentity {
          id: workflow.id,
          version: workflow.version,
        })
      }
      _ => None,
    };
    components.push(FeatureComponent {
      id: component.id,
      kind: component.kind,
      path: component.path,
      sha256: hex::encode(Sha256::digest(bytes)),
      native_identity,
      artwork: component.artwork,
    });
  }
  let manifest = FeatureBundleManifest {
    format_version: source.format_version,
    id: source.id,
    version: source.version,
    capabilities: source.capabilities,
    components,
    files: files
      .iter()
      .map(|(path, bytes)| (path.clone(), hex::encode(Sha256::digest(bytes))))
      .collect(),
    links: source.links,
    exports: source.exports,
  };
  let archive = pack_captured_feature_bundle(&manifest, &files)?;
  // Source and uploaded archives share closed-inventory, native decoding and
  // cumulative outer/child/content ZIP admission without reopening any path.
  read_feature_bundle_with_platform(&archive, platform)
}
fn insert_file(
  files: &mut BTreeMap<String, Vec<u8>>,
  total: &mut usize,
  path: String,
  bytes: Vec<u8>,
) -> RepoResult<()> {
  if !canonical_feature_path(&path) || path == "manifest.yaml" {
    return Err(invalid(&path, "noncanonical or reserved payload path"));
  }
  if let Some(existing) = files.get(&path) {
    if existing != &bytes {
      return Err(invalid(&path, "captured path changed or conflicting native ownership"));
    }
    return Ok(());
  }
  *total = total
    .checked_add(bytes.len())
    .ok_or_else(|| invalid(&path, "source byte size overflow"))?;
  if files.len() >= 4096 || bytes.is_empty() || bytes.len() > 50 * 1024 * 1024 || *total > 200 * 1024 * 1024 {
    return Err(invalid(&path, "source inventory size limit exceeded"));
  }
  files.insert(path, bytes);
  Ok(())
}

/// Transitional authoring-root helper capturing all 7 system Typst PDF bundles
/// from `<templates_root>/pdf` (used during `UT10-02`–`UT10-04`, retired in `UT10-05`).
pub fn capture_pdf_catalog_from_root(pdf_root: &Path) -> RepoResult<CapturedPdfCatalog> {
  let root = pdf_root.canonicalize().map_err(|error| invalid("pdf", error))?;
  let mut bundles = BTreeMap::new();
  for &slug in SYSTEM_TEMPLATE_SLUGS {
    let manifest_rel = format!("{slug}/manifest.json");
    let manifest_bytes = read_confined_file(&root, &manifest_rel, 256 * 1024, "PDF template catalog")?;
    let manifest = parse_and_validate_pdf_manifest(&manifest_bytes, slug, &manifest_rel)?;
    let mut files = BTreeMap::new();
    let mut total = manifest_bytes.len();
    for asset in &manifest.assets {
      let rel = if slug.starts_with("presentation-") && asset.starts_with("vendor/") {
        asset.clone()
      } else {
        format!("{slug}/{asset}")
      };
      let bytes = read_confined_file(&root, &rel, 4 * 1024 * 1024, "PDF template catalog")?;
      total = total
        .checked_add(bytes.len())
        .ok_or_else(|| invalid(&rel, "PDF bundle byte size overflow"))?;
      if total > 16 * 1024 * 1024 {
        return Err(invalid(&manifest_rel, "PDF bundle exceeds size limit"));
      }
      files.insert(asset.clone(), bytes);
    }
    bundles.insert(
      slug.to_string(),
      CapturedPdfBundle {
        slug: slug.to_string(),
        manifest,
        manifest_bytes,
        files,
      },
    );
  }
  Ok(CapturedPdfCatalog { bundles })
}

/// Transitional authoring-root helper capturing the closed Mail catalog from
/// `<templates_root>/mail` (used during `UT10-03`–`UT10-04`, retired in `UT10-05`).
pub fn capture_mail_catalog_from_root(mail_root: &Path) -> RepoResult<CapturedMailCatalog> {
  let root = mail_root.canonicalize().map_err(|error| invalid("mail", error))?;
  let mut files = BTreeMap::new();
  let mut total = 0usize;
  for relative in required_mail_catalog_files() {
    let bytes = read_confined_file(&root, &relative, 4 * 1024 * 1024, "Mail template catalog")?;
    total = total
      .checked_add(bytes.len())
      .ok_or_else(|| invalid(&relative, "Mail catalog byte size overflow"))?;
    if total > 16 * 1024 * 1024 {
      return Err(invalid(&relative, "Mail catalog exceeds byte limit"));
    }
    files.insert(relative, bytes);
  }
  MailTemplateRenderer::from_files(&files).map_err(|error| invalid("mail", error))?;
  Ok(CapturedMailCatalog { files })
}

/// Transitional authoring-root helper capturing the closed HTML catalog from
/// `<templates_root>/html` (used during `UT10-03`–`UT10-04`, retired in `UT10-05`).
pub fn capture_html_catalog_from_root(html_root: &Path) -> RepoResult<CapturedHtmlCatalog> {
  let root = html_root.canonicalize().map_err(|error| invalid("html", error))?;
  let mut files = BTreeMap::new();
  let mut total = 0usize;
  for &relative in HTML_CATALOG_FILES {
    let bytes = read_confined_file(&root, relative, 1024 * 1024, "HTML template catalog")?;
    total = total
      .checked_add(bytes.len())
      .ok_or_else(|| invalid(relative, "HTML catalog byte size overflow"))?;
    if total > 8 * 1024 * 1024 {
      return Err(invalid(relative, "HTML catalog exceeds byte limit"));
    }
    files.insert(relative.to_string(), bytes);
  }
  HtmlRenderer::from_files(files.clone()).map_err(|error| invalid("html", error))?;
  Ok(CapturedHtmlCatalog { files })
}
