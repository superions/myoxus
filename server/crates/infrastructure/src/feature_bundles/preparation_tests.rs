// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use crate::template_files::decode_yaml;
use myoxus_application::feature_bundle::CapturedFeatureBundle;
use myoxus_contracts::config_document::encode_config_yaml;
use myoxus_domain::{assistant_package::AssistantLocalizedText, feature_bundle::*};
use sha2::{Digest, Sha256};
use std::{collections::BTreeMap, path::Path, sync::LazyLock};

static BASE: LazyLock<CapturedFeatureBundle> = LazyLock::new(|| {
  capture_feature_source(
    &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates"),
    "features/base/manifest.yaml",
  )
  .unwrap()
});
fn version(version: &str) -> CapturedFeatureBundle {
  let mut manifest = BASE.manifest.clone();
  manifest.version = version.into();
  read_feature_bundle(&pack_captured_feature_bundle(&manifest, &BASE.files).unwrap()).unwrap()
}
fn optional(id: &str) -> CapturedFeatureBundle {
  // Optional providers cannot own the platform Task core. This fixture only
  // measures ordered provider retention; use the implemented static asset kind.
  let bytes = br#"<svg xmlns="http://www.w3.org/2000/svg" width="12" height="8"><path d="M0 0L12 8"/></svg>"#.to_vec();
  let sha256 = hex::encode(Sha256::digest(&bytes));
  let manifest = FeatureBundleManifest {
    format_version: 1,
    id: id.into(),
    version: "1.0.0".into(),
    capabilities: BTreeMap::from([("artwork".into(), 1)]),
    components: vec![FeatureComponent {
      id: "artwork".into(),
      kind: FeatureComponentKind::Artwork,
      path: "artwork.svg".into(),
      sha256: sha256.clone(),
      native_identity: None,
      artwork: Some(FeatureArtwork {
        role: None,
        media_type: "image/svg+xml".into(),
        width: 12,
        height: 8,
        alternative: AssistantLocalizedText {
          en: "Preview".into(),
          de: "Vorschau".into(),
          fr: "Aperçu".into(),
          es: "Vista previa".into(),
        },
        caption: None,
      }),
    }],
    files: BTreeMap::from([("artwork.svg".into(), sha256)]),
    links: vec![],
    exports: vec![],
  };
  read_feature_bundle(
    &pack_captured_feature_bundle(&manifest, &BTreeMap::from([("artwork.svg".into(), bytes)])).unwrap(),
  )
  .unwrap()
}
fn put(root: &Path, bundle: &CapturedFeatureBundle) {
  let path = root.join("features").join(bundle.pin().archive_path());
  std::fs::create_dir_all(path.parent().unwrap()).unwrap();
  std::fs::write(path, bundle.archive.as_ref()).unwrap();
}
fn catalog(
  root: &Path,
  base: &CapturedFeatureBundle,
  optional: &[CapturedFeatureBundle],
  retained: &[CapturedFeatureBundle],
) -> FeatureBundleCatalogSource {
  catalog_with_bundles(root, base, &[], optional, retained)
}
fn catalog_with_bundles(
  root: &Path,
  base: &CapturedFeatureBundle,
  bundles: &[CapturedFeatureBundle],
  optional: &[CapturedFeatureBundle],
  retained: &[CapturedFeatureBundle],
) -> FeatureBundleCatalogSource {
  for bundle in std::iter::once(base).chain(bundles).chain(optional).chain(retained) {
    put(root, bundle);
  }
  let catalog = FeatureBundleCatalogSource {
    format_version: 1,
    base: base.pin(),
    bundles: bundles.iter().map(CapturedFeatureBundle::pin).collect(),
    optional: optional.iter().map(CapturedFeatureBundle::pin).collect(),
    retained: retained.iter().map(CapturedFeatureBundle::pin).collect(),
  };
  std::fs::write(
    root.join("features/catalog.yaml"),
    encode_config_yaml(&catalog).unwrap(),
  )
  .unwrap();
  std::fs::write(
    root.join("release.yaml"),
    encode_config_yaml(&FeatureReleaseDescriptor {
      format_version: 1,
      base: base.pin(),
      bundles: bundles.iter().map(CapturedFeatureBundle::pin).collect(),
    })
    .unwrap(),
  )
  .unwrap();
  catalog
}
fn prepare(source: &Path, installed: Option<&Path>) -> PreparedFeatureSourceSet {
  prepare_feature_source_set(source, installed, &source.join("release.yaml"), None).unwrap()
}

#[test]
fn initial_selection_and_refresh_preserve_native_optional_order() {
  let source = tempfile::tempdir().unwrap();
  let installed = tempfile::tempdir().unwrap();
  let old = version("1.0.0");
  let selected = vec![optional("example.second"), optional("example.first")];
  let previous = catalog(installed.path(), &old, &selected, &[]);
  // A release's new optional suggestion cannot silently replace installed choices.
  let next = version("1.1.0");
  let suggestion = optional("example.suggestion");
  let source_catalog = catalog(source.path(), &next, &[suggestion], &[]);
  let initial = prepare(source.path(), None);
  let initial_catalog: FeatureBundleCatalogSource = decode_yaml(&initial.catalog_bytes).unwrap();
  assert_eq!(initial_catalog.optional, source_catalog.optional);
  let refreshed = prepare(source.path(), Some(installed.path()));
  let refreshed_catalog: FeatureBundleCatalogSource = decode_yaml(&refreshed.catalog_bytes).unwrap();
  assert_eq!(refreshed_catalog.optional, previous.optional);
  assert_eq!(
    refreshed.resolved.active.iter().skip(1).cloned().collect::<Vec<_>>(),
    previous.optional
  );
}

#[test]
fn admitted_output_survives_source_removal_and_refuses_to_overwrite_an_active_root() {
  let source = tempfile::tempdir().unwrap();
  let output = tempfile::tempdir().unwrap();
  let base = version("1.0.0");
  catalog(source.path(), &base, &[], &[]);
  let prepared = prepare(source.path(), None);
  let expected_catalog = prepared.catalog_bytes.clone();
  source.close().unwrap();
  write_prepared_feature_source_set(&prepared, output.path()).unwrap();
  assert_eq!(
    std::fs::read(output.path().join("features/catalog.yaml")).unwrap(),
    expected_catalog
  );
  let loaded = capture_feature_source_set(output.path(), &output.path().join("features/release.yaml")).unwrap();
  assert_eq!(loaded.resolved.active, vec![base.pin()]);
  assert!(
    write_prepared_feature_source_set(&prepared, output.path())
      .unwrap_err()
      .to_string()
      .contains("fresh empty")
  );
  assert_eq!(
    std::fs::read(output.path().join("features/catalog.yaml")).unwrap(),
    expected_catalog
  );
}

#[test]
fn source_set_decode_shares_expansion_budget_across_valid_archives() {
  use super::archive::archive_limits;
  use super::source_set::{CapturedArchives, decode_captured_archives, decode_captured_archives_with_budget};
  use myoxus_application::template_registry::bundle::NestedArchiveBudget;

  let first = optional("budget-first");
  let second = optional("budget-second");
  let archives: CapturedArchives = [&first, &second]
    .into_iter()
    .map(|bundle| {
      (
        (bundle.manifest.id.clone(), bundle.manifest.version.clone()),
        (bundle.pin(), bundle.archive.clone()),
      )
    })
    .collect();
  let expanded = [&first, &second].map(|bundle| {
    NestedArchiveBudget::new(archive_limits())
      .account(bundle.archive.as_ref())
      .unwrap()
      .expanded_bytes
  });
  let mut limits = archive_limits();
  limits.max_total_uncompressed_size = *expanded.iter().max().unwrap();
  assert!(expanded.iter().sum::<u64>() > limits.max_total_uncompressed_size);
  // Both exact archives are individually valid even with this small limit.
  // Only cumulative source-set expansion is forbidden.
  for (key, value) in &archives {
    let single = BTreeMap::from([(key.clone(), value.clone())]);
    let mut budget = NestedArchiveBudget::new(limits);
    let decoded = decode_captured_archives_with_budget("budget-first", &[], &single, &mut budget).unwrap();
    assert_eq!(decoded[0].pin(), value.0);
  }
  let mut budget = NestedArchiveBudget::new(limits);
  let error = decode_captured_archives_with_budget("budget-first", &[], &archives, &mut budget).unwrap_err();
  assert!(
    error.to_string().contains("aggregate nested archive limit exceeded"),
    "{error}"
  );
  // A collection can admit both valid inputs without increasing either ZIP's
  // own expansion limit. The larger collection still has a cumulative ceiling.
  let total = expanded.iter().sum::<u64>();
  let mut collection = NestedArchiveBudget::with_aggregate_limit(limits, total);
  assert_eq!(
    decode_captured_archives_with_budget("budget-first", &[], &archives, &mut collection)
      .unwrap()
      .len(),
    2
  );
  let mut too_small = NestedArchiveBudget::with_aggregate_limit(limits, total - 1);
  assert!(
    decode_captured_archives_with_budget("budget-first", &[], &archives, &mut too_small)
      .unwrap_err()
      .to_string()
      .contains("aggregate nested archive limit exceeded")
  );
  let mut per_archive = limits;
  per_archive.max_total_uncompressed_size = expanded.iter().min().unwrap() - 1;
  let mut collection = NestedArchiveBudget::with_aggregate_limit(per_archive, total);
  assert!(
    decode_captured_archives_with_budget("budget-first", &[], &archives, &mut collection)
      .unwrap_err()
      .to_string()
      .contains("ZIP_LIMIT_TOTAL_SIZE")
  );

  let decoded = decode_captured_archives("budget-first", &[], &archives).unwrap();
  assert_eq!(
    decoded.iter().map(CapturedFeatureBundle::pin).collect::<Vec<_>>(),
    vec![first.pin(), second.pin()]
  );
}

#[test]
fn legacy_single_base_upgrades_to_split_multi_bundle_and_enforces_bundle_pins() {
  let installed = tempfile::tempdir().unwrap();
  let split_source = tempfile::tempdir().unwrap();
  let step2_installed = tempfile::tempdir().unwrap();
  let step2_source = tempfile::tempdir().unwrap();

  // Ensure the legacy single-base fixture owns `business-daily` regardless of whether
  // the authored base manifest has already been split in Phase 3, then move it into
  // a thematic bundle at base@1.0.57.
  let template_root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates");
  let doc_path = "documents/business-daily/1.4.0.zip".to_string();
  let doc_bytes = std::fs::read(template_root.join(&doc_path)).unwrap();
  let doc_sha = hex::encode(Sha256::digest(&doc_bytes));
  let doc_component = FeatureComponent {
    id: "document.business-daily.1.4.0".into(),
    kind: FeatureComponentKind::DocumentTemplate,
    path: doc_path.clone(),
    sha256: doc_sha.clone(),
    native_identity: Some(FeatureBundleIdentity {
      id: "business-daily".into(),
      version: "1.4.0".into(),
    }),
    artwork: None,
  };
  let doc_export = FeatureExport {
    id: "document.business-daily".into(),
    source: FeatureNativeReference {
      component: doc_component.id.clone(),
      export: "business-daily@1.4.0".into(),
      key: None,
    },
    contexts: vec![],
    document: Some(FeatureDocumentPolicy {
      new_workspace_default: true,
    }),
  };

  let mut legacy_manifest = BASE.manifest.clone();
  legacy_manifest.version = "1.0.56".into();
  let mut legacy_files = BASE.files.clone();
  if !legacy_manifest
    .components
    .iter()
    .any(|c| c.native_identity.as_ref().is_some_and(|id| id.id == "business-daily"))
  {
    legacy_manifest.capabilities.insert("documentTemplate".into(), 1);
    legacy_manifest.components.push(doc_component.clone());
    legacy_manifest.files.insert(doc_path.clone(), doc_sha.clone());
    legacy_manifest.exports.push(doc_export.clone());
    legacy_files.insert(doc_path.clone(), doc_bytes.clone());
  }
  let legacy_base =
    read_feature_bundle(&pack_captured_feature_bundle(&legacy_manifest, &legacy_files).unwrap()).unwrap();
  let selected_optional = vec![optional("example.second"), optional("example.first")];
  let installed_catalog = catalog(installed.path(), &legacy_base, &selected_optional, &[]);
  // Legacy single-base catalog YAML omits empty `bundles` for wire compatibility.
  let legacy_yaml = std::fs::read_to_string(installed.path().join("features/catalog.yaml")).unwrap();
  assert!(!legacy_yaml.contains("bundles:"));

  let moved_components: Vec<_> = legacy_manifest
    .components
    .iter()
    .filter(|c| c.native_identity.as_ref().is_some_and(|id| id.id == "business-daily"))
    .cloned()
    .collect();
  let moved_ids: std::collections::BTreeSet<_> = moved_components.iter().map(|c| c.id.clone()).collect();
  let moved_paths: std::collections::BTreeSet<_> = moved_components.iter().map(|c| c.path.clone()).collect();
  let moved_exports: Vec<_> = legacy_manifest
    .exports
    .iter()
    .filter(|e| moved_ids.contains(&e.source.component))
    .cloned()
    .collect();

  let mut slim_manifest = legacy_manifest.clone();
  slim_manifest.version = "1.0.57".into();
  slim_manifest.components.retain(|c| !moved_ids.contains(&c.id));
  slim_manifest
    .exports
    .retain(|e| !moved_ids.contains(&e.source.component));
  slim_manifest.files.retain(|p, _| !moved_paths.contains(p));
  let slim_files: BTreeMap<_, _> = legacy_files
    .iter()
    .filter(|(p, _)| !moved_paths.contains(p.as_str()))
    .map(|(k, v)| (k.clone(), v.clone()))
    .collect();
  let slim_base = read_feature_bundle(&pack_captured_feature_bundle(&slim_manifest, &slim_files).unwrap()).unwrap();

  let make_thematic = |ver: &str| {
    let files: BTreeMap<_, _> = moved_paths
      .iter()
      .map(|p| (p.clone(), legacy_files[p].clone()))
      .collect();
    let manifest = FeatureBundleManifest {
      format_version: 1,
      id: "myoxus.features.test-docs".into(),
      version: ver.into(),
      capabilities: BTreeMap::from([("documentTemplate".into(), 1)]),
      components: moved_components.clone(),
      files: files
        .iter()
        .map(|(p, b)| (p.clone(), hex::encode(Sha256::digest(b))))
        .collect(),
      links: vec![],
      exports: moved_exports.clone(),
    };
    read_feature_bundle(&pack_captured_feature_bundle(&manifest, &files).unwrap()).unwrap()
  };
  let thematic_100 = make_thematic("1.0.0");
  let thematic_101 = make_thematic("1.0.1");

  catalog_with_bundles(
    split_source.path(),
    &slim_base,
    std::slice::from_ref(&thematic_100),
    &[],
    &[],
  );
  // Step 1: Legacy single-base (bundles: []) -> split multi-bundle preserves installed optional order.
  let split_prepared = prepare(split_source.path(), Some(installed.path()));
  let split_catalog: FeatureBundleCatalogSource = decode_yaml(&split_prepared.catalog_bytes).unwrap();
  assert_eq!(split_catalog.base, slim_base.pin());
  assert_eq!(split_catalog.bundles, vec![thematic_100.pin()]);
  assert_eq!(split_catalog.optional, installed_catalog.optional);
  assert_eq!(
    split_prepared.resolved.active,
    vec![
      slim_base.pin(),
      thematic_100.pin(),
      selected_optional[0].pin(),
      selected_optional[1].pin(),
    ]
  );

  // Explicit --optional-catalog omitting `bundles` is admitted; mismatched non-empty `bundles` fails closed.
  let explicit_omit_path = split_source.path().join("explicit-omit.yaml");
  std::fs::write(
    &explicit_omit_path,
    encode_config_yaml(&FeatureBundleCatalogSource {
      format_version: 1,
      base: slim_base.pin(),
      bundles: vec![],
      optional: installed_catalog.optional.clone(),
      retained: vec![],
    })
    .unwrap(),
  )
  .unwrap();
  let explicit_prepared = prepare_feature_source_set(
    split_source.path(),
    Some(installed.path()),
    &split_source.path().join("release.yaml"),
    Some(&explicit_omit_path),
  )
  .unwrap();
  let explicit_out: FeatureBundleCatalogSource = decode_yaml(&explicit_prepared.catalog_bytes).unwrap();
  assert_eq!(explicit_out.bundles, vec![thematic_100.pin()]);

  let explicit_bad_path = split_source.path().join("explicit-bad.yaml");
  std::fs::write(
    &explicit_bad_path,
    encode_config_yaml(&FeatureBundleCatalogSource {
      format_version: 1,
      base: slim_base.pin(),
      bundles: vec![thematic_101.pin()],
      optional: installed_catalog.optional.clone(),
      retained: vec![],
    })
    .unwrap(),
  )
  .unwrap();
  assert!(
    prepare_feature_source_set(
      split_source.path(),
      Some(installed.path()),
      &split_source.path().join("release.yaml"),
      Some(&explicit_bad_path),
    )
    .err()
    .expect("mismatched explicit shipped bundles must fail")
    .to_string()
    .contains("shipped bundles differ")
  );

  // Step 2: Multi-step upgrade (bundles@1.0.0 -> bundles@1.0.1) succeeds; downgrade 1.0.1 -> 1.0.0 fails.
  write_prepared_feature_source_set(&split_prepared, step2_installed.path()).unwrap();
  catalog_with_bundles(
    step2_source.path(),
    &slim_base,
    std::slice::from_ref(&thematic_101),
    &[],
    &[],
  );
  let step2_prepared = prepare(step2_source.path(), Some(step2_installed.path()));
  let step2_catalog: FeatureBundleCatalogSource = decode_yaml(&step2_prepared.catalog_bytes).unwrap();
  assert_eq!(step2_catalog.bundles, vec![thematic_101.pin()]);
  assert_eq!(step2_catalog.optional, installed_catalog.optional);

  let step2_written = tempfile::tempdir().unwrap();
  write_prepared_feature_source_set(&step2_prepared, step2_written.path()).unwrap();
  assert!(
    prepare_feature_source_set(
      split_source.path(),
      Some(step2_written.path()),
      &split_source.path().join("release.yaml"),
      None,
    )
    .err()
    .expect("shipped bundle downgrade must fail")
    .to_string()
    .contains("Feature provider cannot downgrade")
  );

  // Equal-version SHA-256 tamper on a shipped thematic bundle is rejected.
  let tampered_dir = tempfile::tempdir().unwrap();
  let mut tampered_manifest = thematic_101.manifest.clone();
  tampered_manifest.exports.clear();
  let tampered_thematic =
    read_feature_bundle(&pack_captured_feature_bundle(&tampered_manifest, &thematic_101.files).unwrap()).unwrap();
  assert_ne!(tampered_thematic.pin().sha256, thematic_101.pin().sha256);
  catalog_with_bundles(
    tampered_dir.path(),
    &slim_base,
    std::slice::from_ref(&tampered_thematic),
    &[],
    &[],
  );
  assert!(
    prepare_feature_source_set(
      tampered_dir.path(),
      Some(step2_written.path()),
      &tampered_dir.path().join("release.yaml"),
      None,
    )
    .err()
    .expect("tampered equal-version shipped bundle must fail")
    .to_string()
    .contains("immutable Feature archive changed")
  );
}
