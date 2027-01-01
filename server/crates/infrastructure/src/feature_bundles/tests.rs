// SPDX-License-Identifier: AGPL-3.0-or-later
use super::*;
use myoxus_application::{
  feature_bundle::CapturedFeatureBundle,
  template_registry::bundle::{TemplateBundleZipLimits, create_export_bundle, parse_bundle_with_limits},
};
use myoxus_contracts::config_document::encode_config_yaml;
use myoxus_domain::{assistant_package::AssistantLocalizedText, feature_bundle::*};
use sha2::{Digest, Sha256};
use std::{
  collections::{BTreeMap, BTreeSet},
  io::{Cursor, Write},
  path::Path,
};

fn shipped() -> std::path::PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates")
}
fn copy_tree(from: &Path, to: &Path) {
  std::fs::create_dir_all(to).unwrap();
  for entry in std::fs::read_dir(from).unwrap() {
    let entry = entry.unwrap();
    let to = to.join(entry.file_name());
    if entry.file_type().unwrap().is_dir() {
      copy_tree(&entry.path(), &to);
    } else {
      std::fs::copy(entry.path(), to).unwrap();
    }
  }
}
fn text() -> AssistantLocalizedText {
  AssistantLocalizedText {
    en: "Preview".into(),
    de: "Vorschau".into(),
    fr: "Aperçu".into(),
    es: "Vista previa".into(),
  }
}
fn component(id: &str, kind: FeatureComponentKind, path: &str) -> FeatureComponentSource {
  FeatureComponentSource {
    id: id.into(),
    kind,
    path: path.into(),
    artwork: None,
  }
}
fn source(components: Vec<FeatureComponentSource>) -> FeatureBundleSource {
  FeatureBundleSource {
    format_version: 1,
    id: "example.feature".into(),
    version: "1.0.0".into(),
    capabilities: [
      ("database".into(), 1),
      ("assistant".into(), 1),
      ("documentTemplate".into(), 1),
      ("artwork".into(), 1),
    ]
    .into(),
    components,
    links: vec![],
    exports: vec![],
  }
}
fn write_source(root: &Path, source: &FeatureBundleSource) {
  std::fs::write(root.join("feature.yaml"), encode_config_yaml(source).unwrap()).unwrap();
}
fn fixture() -> tempfile::TempDir {
  let root = tempfile::tempdir().unwrap();
  copy_tree(&shipped().join("databases"), &root.path().join("native/databases"));
  copy_tree(&shipped().join("assistants"), &root.path().join("native/assistants"));
  std::fs::copy(
    shipped().join("documents/meeting-notes/1.0.0.zip"),
    root.path().join("document.zip"),
  )
  .unwrap();
  std::fs::write(
    root.path().join("preview.svg"),
    b"<svg xmlns=\"http://www.w3.org/2000/svg\" width=\"1\" height=\"1\"></svg>",
  )
  .unwrap();
  let mut artwork = component("preview", FeatureComponentKind::Artwork, "preview.svg");
  artwork.artwork = Some(FeatureArtwork {
    role: None,
    media_type: "image/svg+xml".into(),
    width: 1,
    height: 1,
    alternative: text(),
    caption: None,
  });
  write_source(
    root.path(),
    &source(vec![
      component(
        "databases",
        FeatureComponentKind::DatabaseCatalog,
        "native/databases/catalog.yaml",
      ),
      component(
        "assistants",
        FeatureComponentKind::AssistantCatalog,
        "native/assistants/catalog.yaml",
      ),
      component("document", FeatureComponentKind::DocumentTemplate, "document.zip"),
      artwork,
    ]),
  );
  root
}
fn digest(bytes: &[u8]) -> String {
  hex::encode(Sha256::digest(bytes))
}
#[test]
fn tampered_undeclared_or_wrong_native_components_fail_before_any_publication() {
  let root = fixture();
  let captured = capture_feature_source(root.path(), "feature.yaml").unwrap();
  let mut files = captured.files.clone();
  files.get_mut("document.zip").unwrap().push(0);
  assert!(
    pack_captured_feature_bundle(&captured.manifest, &files)
      .unwrap_err()
      .to_string()
      .contains("SHA-256")
  );
  let mut manifest = captured.manifest.clone();
  files = captured.files.clone();
  files.insert("undeclared.yaml".into(), b"x: 1\n".to_vec());
  manifest
    .files
    .insert("undeclared.yaml".into(), digest(&files["undeclared.yaml"]));
  let archive = pack_captured_feature_bundle(&manifest, &files).unwrap();
  assert!(
    read_feature_bundle(&archive)
      .unwrap_err()
      .to_string()
      .contains("undeclared native closure")
  );
  let mut manifest = captured.manifest.clone();
  manifest
    .components
    .iter_mut()
    .find(|component| component.id == "document")
    .unwrap()
    .native_identity
    .as_mut()
    .unwrap()
    .id = "other-document".into();
  let archive = pack_captured_feature_bundle(&manifest, &captured.files).unwrap();
  assert!(
    read_feature_bundle(&archive)
      .unwrap_err()
      .to_string()
      .contains("native document identity/version mismatch")
  );
}

#[test]
fn source_and_packed_admission_share_the_component_capacity() {
  let root = fixture();
  let mut authored: FeatureBundleSource =
    crate::template_files::decode_yaml(&std::fs::read(root.path().join("feature.yaml")).unwrap()).unwrap();
  let artwork = authored
    .components
    .iter()
    .find(|component| component.id == "preview")
    .unwrap()
    .clone();
  for index in authored.components.len()..256 {
    let mut component = artwork.clone();
    component.id = format!("preview-{index}");
    authored.components.push(component);
  }
  write_source(root.path(), &authored);
  // Capture reopens its packed archive through the native admission owner.
  let admitted = capture_feature_source(root.path(), "feature.yaml").unwrap();
  assert_eq!(admitted.manifest.components.len(), 256);

  let mut extra = artwork;
  extra.id = "preview-over-capacity".into();
  authored.components.push(extra);
  write_source(root.path(), &authored);
  assert!(
    capture_feature_source(root.path(), "feature.yaml")
      .unwrap_err()
      .to_string()
      .contains("invalid component count")
  );
  let mut over_capacity = admitted.manifest.clone();
  let mut extra = over_capacity
    .components
    .iter()
    .find(|component| component.id == "preview")
    .unwrap()
    .clone();
  extra.id = "preview-over-capacity".into();
  over_capacity.components.push(extra);
  assert!(myoxus_application::feature_bundle::validate_feature_manifest(&over_capacity, &admitted.files).is_err());
}

fn raw_archive(entries: &[(&str, &[u8])]) -> Vec<u8> {
  let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
  let options = zip::write::FileOptions::<()>::default().compression_method(zip::CompressionMethod::Stored);
  for (name, bytes) in entries {
    writer.start_file(*name, options).unwrap();
    writer.write_all(bytes).unwrap();
  }
  writer.finish().unwrap().into_inner()
}
#[test]
fn archive_aliases_traversal_and_document_wrapper_substitution_are_rejected() {
  for paths in [
    ["native/a.yaml", "native/./a.yaml"],
    ["native/a.yaml", "native/A.yaml"],
    ["manifest.yaml", "../escape.yaml"],
  ] {
    let bytes = raw_archive(&[(paths[0], b"a"), (paths[1], b"b")]);
    assert!(read_feature_bundle(&bytes).is_err(), "{paths:?}");
  }
  let root = fixture();
  std::fs::write(
    root.path().join("document.zip"),
    raw_archive(&[("onboarding-manifest.json", b"{}")]),
  )
  .unwrap();
  assert!(capture_feature_source(root.path(), "feature.yaml").is_err());
  let raw = raw_archive(&[("doc-data/abc.snapshot", b"snapshot-data")]);
  assert_eq!(
    parse_bundle_with_limits(&raw, TemplateBundleZipLimits::default())
      .unwrap()
      .format,
    myoxus_application::template_registry::bundle::TemplateInputFormat::RawWorkspaceZip
  );
  std::fs::write(root.path().join("document.zip"), raw).unwrap();
  assert!(
    capture_feature_source(root.path(), "feature.yaml")
      .unwrap_err()
      .to_string()
      .contains("canonical native TemplateBundle")
  );
}
#[test]
fn source_capture_rejects_symlink_and_parent_escape_without_reading_outside_its_root() {
  let root = fixture();
  assert!(capture_feature_source(root.path(), "../feature.yaml").is_err());
  #[cfg(unix)]
  {
    let outside = tempfile::tempdir().unwrap();
    let document = root.path().join("document.zip");
    std::fs::rename(&document, outside.path().join("document.zip")).unwrap();
    std::os::unix::fs::symlink(outside.path().join("document.zip"), &document).unwrap();
    assert!(capture_feature_source(root.path(), "feature.yaml").is_err());
  }
}
fn platform_fixture(versions: &BTreeSet<String>) -> (tempfile::TempDir, CapturedFeatureBundle) {
  let root = tempfile::tempdir().unwrap();
  let mut authored = source(Vec::new());
  for version in versions {
    let path = format!("core-{version}.yaml");
    let id = format!("core-{}", version.replace('.', "-"));
    std::fs::copy(
      shipped().join(format!("databases/myoxus.project.task-core/{version}.yaml")),
      root.path().join(&path),
    )
    .unwrap();
    authored
      .components
      .push(component(&id, FeatureComponentKind::TaskCore, &path));
    authored.exports.push(FeatureExport {
      id: format!("task-core-{}", version.replace('.', "-")),
      source: FeatureNativeReference {
        component: id,
        export: format!("myoxus.project.task-core@{version}"),
        key: None,
      },
      contexts: vec![],
      document: None,
    });
  }
  write_source(root.path(), &authored);
  let captured = capture_feature_source(root.path(), "feature.yaml").unwrap();
  (root, captured)
}
#[test]
fn explicit_pinned_platform_task_core_is_decoder_only_and_never_copied_as_local_ownership() {
  let root = tempfile::tempdir().unwrap();
  copy_tree(&shipped().join("databases"), &root.path().join("db"));
  let files = crate::database_templates::capture_database_template_files(&root.path().join("db")).unwrap();
  let (_, definitions, _) = crate::database_templates::decode_database_template_sources(&files).unwrap();
  let versions = definitions
    .iter()
    .filter_map(|definition| definition.task_core.as_ref())
    .map(|core| core.version.clone())
    .collect::<BTreeSet<_>>();
  let (_platform_root, platform) = platform_fixture(&versions);
  let mut authored = source(vec![component(
    "database",
    FeatureComponentKind::DatabaseCatalog,
    "db/catalog.yaml",
  )]);
  for definition in definitions.iter().filter(|definition| definition.task_core.is_some()) {
    authored.links.push(FeatureLink::TaskCore {
      from: FeatureNativeReference {
        component: "database".into(),
        export: format!("{}@{}", definition.id, definition.version),
        key: None,
      },
      to: FeatureReference::Platform {
        bundle: platform.pin(),
        export: format!(
          "task-core-{}",
          definition.task_core.as_ref().unwrap().version.replace('.', "-")
        ),
      },
    });
  }
  let core_paths = versions
    .iter()
    .map(|version| format!("db/myoxus.project.task-core/{version}.yaml"))
    .collect::<Vec<_>>();
  for path in &core_paths {
    std::fs::remove_file(root.path().join(path)).unwrap();
  }
  write_source(root.path(), &authored);
  assert!(capture_feature_source(root.path(), "feature.yaml").is_err());
  let capture =
    capture_feature_source_with_platform(root.path(), "feature.yaml", std::slice::from_ref(&platform)).unwrap();
  for path in &core_paths {
    assert!(!capture.files.contains_key(path));
    assert!(!capture.manifest.files.contains_key(path));
  }
  assert_eq!(
    serde_json::to_value(&capture.databases["database"].definitions).unwrap(),
    serde_json::to_value(&definitions).unwrap()
  );
  assert!(read_feature_bundle(capture.archive.as_ref()).is_err());
  read_feature_bundle_with_platform(capture.archive.as_ref(), std::slice::from_ref(&platform)).unwrap();
  // Every definition needs its own exact dependency link even when preceding
  // definitions referenced the same already decoded Core bytes.
  let mut incomplete = capture.manifest.clone();
  incomplete.links.pop().unwrap();
  let archive = pack_captured_feature_bundle(&incomplete, &capture.files).unwrap();
  assert!(read_feature_bundle_with_platform(&archive, std::slice::from_ref(&platform)).is_err());
  let mut wrong = platform.clone();
  wrong.archive = myoxus_application::feature_bundle::FeatureArchive::new(b"another archive".to_vec());
  assert!(read_feature_bundle_with_platform(capture.archive.as_ref(), &[wrong]).is_err());
  std::fs::write(root.path().join(&core_paths[0]), b"different local core").unwrap();
  assert!(
    capture_feature_source_with_platform(root.path(), "feature.yaml", &[platform])
      .unwrap_err()
      .to_string()
      .contains("local Task core differs")
  );
}
#[test]
fn nested_document_layers_share_one_aggregate_entry_budget() {
  let root = tempfile::tempdir().unwrap();
  let entries = (0..4093).map(|index| format!("{index}.txt")).collect::<Vec<_>>();
  let payload = raw_archive(
    &entries
      .iter()
      .map(|path| (path.as_str(), b"x".as_slice()))
      .collect::<Vec<_>>(),
  );
  let original = std::fs::read(shipped().join("documents/meeting-notes/1.0.0.zip")).unwrap();
  let mut native = parse_bundle_with_limits(&original, TemplateBundleZipLimits::default())
    .unwrap()
    .manifest;
  native.localized_contents.clear();
  native.checksum = Some(digest(&payload));
  let child = create_export_bundle(&native, &payload, None, &BTreeMap::new()).unwrap();
  std::fs::write(root.path().join("document.zip"), &child).unwrap();
  write_source(
    root.path(),
    &source(vec![component(
      "document",
      FeatureComponentKind::DocumentTemplate,
      "document.zip",
    )]),
  );
  let error = capture_feature_source(root.path(), "feature.yaml")
    .unwrap_err()
    .to_string();
  assert!(error.contains("aggregate nested archive limit exceeded"), "{error}");
}

#[test]
fn feature_database_update_files_remain_required_pinned_native_children() {
  let root = fixture();
  let captured = capture_feature_source(root.path(), "feature.yaml").unwrap();
  let reference = &captured.databases["databases"].updates[0].1;
  let path = format!("native/databases/{}", reference.path);
  assert_eq!(captured.manifest.files[&path], reference.sha256);
  let mut files = captured.files.clone();
  files.remove(&path).unwrap();
  let mut manifest = captured.manifest.clone();
  manifest.files.remove(&path).unwrap();
  let archive = pack_captured_feature_bundle(&manifest, &files).unwrap();
  let error = read_feature_bundle(&archive).unwrap_err().to_string();
  assert!(error.contains(&path), "{error}");

  let mut files = captured.files.clone();
  files.get_mut(&path).unwrap().push(b' ');
  let mut manifest = captured.manifest.clone();
  // Re-pin only the enclosing delivery inventory; the native catalog pin must
  // still reject altered child bytes through the sole Database decoder.
  manifest.files.insert(path.clone(), digest(&files[&path]));
  let archive = pack_captured_feature_bundle(&manifest, &files).unwrap();
  let error = read_feature_bundle(&archive).unwrap_err().to_string();
  assert!(
    error.contains(&reference.path) && error.contains("SHA-256 mismatch"),
    "{error}"
  );
}

#[test]
fn base_feature_bundle_admits_external_starter_presentation_templates_with_webp_previews() {
  use myoxus_application::feature_bundle::{validate_feature_native_sources, validate_feature_references};
  use myoxus_application::template_registry::bundle::TemplateInputFormat;

  let shipped_set = capture_shipped_feature_source_set(&shipped())
    .expect("complete shipped multi-bundle source set must capture cleanly");
  assert_eq!(
    shipped_set.bundles.len(),
    8,
    "shipped.yaml must assemble all 8 first-party Feature Bundles (base + 7 thematic)"
  );
  assert_eq!(
    shipped_set.resolved.pdf_catalog.as_ref().map(|c| c.len()),
    Some(crate::pdf_export::SYSTEM_TEMPLATE_SLUGS.len()),
    "shipped pdf-templates bundle must resolve all 7 system Typst PDF templates"
  );
  assert!(
    shipped_set.resolved.mail_catalog.is_some(),
    "shipped mail-templates bundle must resolve Mail catalog"
  );
  assert!(
    shipped_set.resolved.html_catalog.is_some(),
    "shipped html-templates bundle must resolve HTML catalog"
  );
  let base = shipped_set
    .bundles
    .iter()
    .find(|b| b.manifest.id == "myoxus.features.base")
    .expect("myoxus.features.base in shipped set");
  assert!(
    base.manifest.components.len() <= 72,
    "myoxus.features.base must stay slim (<= 72 components), got {}",
    base.manifest.components.len()
  );
  assert!(
    !base.manifest.components.iter().any(|c| matches!(
      c.kind,
      FeatureComponentKind::PresentationTemplate | FeatureComponentKind::DiagramTemplate
    )),
    "myoxus.features.base must not retain presentationTemplate or diagramTemplate components"
  );
  assert!(
    !base
      .manifest
      .components
      .iter()
      .any(|c| c.native_identity.as_ref().is_some_and(|id| id.id.starts_with("block-"))),
    "myoxus.features.base must not retain building-block components"
  );
  let building_blocks = shipped_set
    .bundles
    .iter()
    .find(|b| b.manifest.id == "myoxus.features.building-blocks")
    .expect("myoxus.features.building-blocks in shipped set");
  assert_eq!(building_blocks.manifest.components.len(), 63);
  let document_templates = shipped_set
    .bundles
    .iter()
    .find(|b| b.manifest.id == "myoxus.features.document-templates")
    .expect("myoxus.features.document-templates in shipped set");
  assert_eq!(document_templates.manifest.components.len(), 25);
  assert_eq!(document_templates.manifest.exports.len(), 14);

  let captured = capture_feature_source(&shipped(), "features/presentations/manifest.yaml")
    .expect("presentations manifest must capture cleanly with presentationTemplate components");
  validate_feature_native_sources(&captured, std::slice::from_ref(base)).expect("presentations native sources valid");
  validate_feature_references(&captured, std::slice::from_ref(base)).expect("presentations references valid");

  let presentations: Vec<_> = captured
    .manifest
    .components
    .iter()
    .filter(|c| c.kind == FeatureComponentKind::PresentationTemplate)
    .collect();
  assert_eq!(
    presentations.len(),
    5,
    "expected 5 starter presentationTemplate components in myoxus.features.presentations"
  );
  for slug in [
    "myoxus-clean-16x9",
    "myoxus-executive-16x9",
    "myoxus-midnight-16x9",
    "myoxus-bold-brand-16x9",
    "myoxus-split-studio-16x9",
  ] {
    let comp = presentations
      .iter()
      .rev()
      .find(|c| c.native_identity.as_ref().is_some_and(|id| id.id == slug))
      .unwrap_or_else(|| panic!("missing starter presentationTemplate component {slug}"));
    let parsed = parse_bundle_with_limits(&captured.files[&comp.path], TemplateBundleZipLimits::default())
      .expect("parse shipped presentation bundle");
    assert_eq!(parsed.format, TemplateInputFormat::PresentationTemplateBundle);
    assert!(
      myoxus_application::pptx::manifest_is_theme_adaptive(&parsed.manifest),
      "{slug} latest revision must declare theme-adaptive tag"
    );
    let pres = parsed.manifest.presentation.as_ref().expect("presentation metadata");
    assert_eq!(pres.layouts.len(), 7, "{slug} must ship 7 layouts");
    assert!(
      myoxus_application::template_registry::bundle::is_valid_webp(
        parsed.preview_bytes.as_deref().expect("cover.webp")
      ),
      "{slug} cover preview must be valid WebP"
    );
    for layout in &pres.layouts {
      assert!(
        myoxus_application::template_registry::bundle::is_valid_webp(&parsed.layout_previews[&layout.id]),
        "{slug} layout {} preview must be valid WebP",
        layout.id
      );
    }
  }
}

#[test]
fn base_feature_bundle_admits_starter_diagram_template_bundles_with_svg_previews() {
  use myoxus_application::feature_bundle::{validate_feature_native_sources, validate_feature_references};
  use myoxus_application::template_registry::bundle::{
    CANONICAL_MERMAID_DIAGRAM_TYPES, DiagramTemplateFormat, TemplateInputFormat, compute_diagram_bundle_checksum,
    validate_content_checksum, validate_manifest, validate_static_svg_preview,
  };

  let captured = capture_feature_source(&shipped(), "features/diagrams/manifest.yaml")
    .expect("diagrams manifest must capture cleanly with diagramTemplate components");
  validate_feature_native_sources(&captured, &[]).expect("diagrams native sources valid");
  validate_feature_references(&captured, &[]).expect("diagrams references valid");

  let diagrams: Vec<_> = captured
    .manifest
    .components
    .iter()
    .filter(|c| c.kind == FeatureComponentKind::DiagramTemplate)
    .collect();
  assert_eq!(
    diagrams.len(),
    2,
    "expected 2 starter diagramTemplate components in myoxus.features.diagrams"
  );

  for (slug, expected_format) in [
    ("myoxus-mermaid-templates", DiagramTemplateFormat::Mermaid),
    ("myoxus-bpmn-templates", DiagramTemplateFormat::Bpmn),
  ] {
    let comp = diagrams
      .iter()
      .rev()
      .find(|c| c.native_identity.as_ref().is_some_and(|id| id.id == slug))
      .unwrap_or_else(|| panic!("missing starter diagramTemplate component {slug}"));
    let export = captured
      .manifest
      .exports
      .iter()
      .find(|entry| entry.source.component == comp.id)
      .unwrap_or_else(|| panic!("missing diagrams bundle export for diagramTemplate {slug}"));
    assert!(
      export
        .document
        .as_ref()
        .is_some_and(|policy| policy.new_workspace_default),
      "{slug} must be enabled for newWorkspaceDefault"
    );

    let parsed = parse_bundle_with_limits(&captured.files[&comp.path], TemplateBundleZipLimits::default())
      .unwrap_or_else(|err| panic!("parse shipped diagram bundle {slug}: {err}"));
    assert_eq!(parsed.format, TemplateInputFormat::DiagramTemplateBundle);
    assert!(
      validate_manifest(&parsed.manifest).is_empty(),
      "{slug} manifest must have zero errors and zero warnings: {:?}",
      validate_manifest(&parsed.manifest)
    );
    validate_content_checksum(&parsed.manifest, &parsed.content_checksum)
      .unwrap_or_else(|err| panic!("{slug} content checksum mismatch: {}", err.message));
    let expected_checksum = compute_diagram_bundle_checksum(&parsed.manifest, parsed.preview_bytes.as_deref())
      .expect("canonical diagram checksum");
    assert_eq!(parsed.manifest.checksum.as_deref(), Some(expected_checksum.as_str()));
    assert_eq!(parsed.content_checksum, expected_checksum);

    let cover_svg = parsed.preview_bytes.as_deref().expect("cover SVG preview");
    validate_static_svg_preview(cover_svg).expect("cover SVG must pass static SVG validation");
    for required_locale in ["de", "es", "fr"] {
      assert!(
        parsed.manifest.locales.contains_key(required_locale),
        "{slug} bundle missing locale {required_locale}"
      );
    }

    let diagram = parsed.manifest.diagram.as_ref().expect("diagram metadata");
    assert_eq!(diagram.format, expected_format);
    for entry in &diagram.templates {
      assert!(
        parsed.diagram_sources.contains_key(&entry.id),
        "{slug} missing parsed source bytes for {}",
        entry.id
      );
      let preview_svg = parsed
        .diagram_previews
        .get(&entry.id)
        .unwrap_or_else(|| panic!("{slug} missing preview SVG for {}", entry.id));
      validate_static_svg_preview(preview_svg)
        .unwrap_or_else(|err| panic!("{slug} preview SVG invalid for {}: {err}", entry.id));
      for required_locale in ["de", "es", "fr"] {
        assert!(
          entry.locales.contains_key(required_locale),
          "{slug} entry {} missing locale {required_locale}",
          entry.id
        );
      }
    }

    match expected_format {
      DiagramTemplateFormat::Mermaid => {
        let covered: BTreeSet<&str> = diagram.templates.iter().map(|t| t.diagram_type.as_str()).collect();
        for family in CANONICAL_MERMAID_DIAGRAM_TYPES {
          assert!(
            covered.contains(family),
            "myoxus-mermaid-templates must cover canonical family {family}"
          );
        }
        for required_flow in [
          "flowchart-approval-starter",
          "flowchart-enterprise-approval",
          "flowchart-incident-response",
          "flowchart-order-fulfillment",
          "flowchart-cicd-release",
        ] {
          assert!(
            diagram.templates.iter().any(|t| t.id == required_flow),
            "myoxus-mermaid-templates missing required flowchart {required_flow}"
          );
        }
      }
      DiagramTemplateFormat::Bpmn => {
        assert!(
          diagram.templates.len() >= 5,
          "myoxus-bpmn-templates must ship >= 5 templates"
        );
        for required_bpmn in [
          "bpmn-approval",
          "bpmn-service-escalation",
          "bpmn-cross-functional-lanes",
          "bpmn-order-to-cash",
          "bpmn-change-management",
        ] {
          assert!(
            diagram.templates.iter().any(|t| t.id == required_bpmn),
            "myoxus-bpmn-templates missing required BPMN template {required_bpmn}"
          );
        }
      }
    }
  }
}

#[test]
fn capture_shipped_feature_source_set_loads_multi_bundle_index_and_rejects_duplicate_slugs() {
  let root = tempfile::tempdir().unwrap();
  // Base fixture: real base manifest (minus business-daily if present) + thematic bundle owning business-daily.
  let base_source_bytes = std::fs::read(shipped().join("features/base/manifest.yaml")).unwrap();
  let mut base_manifest: FeatureBundleSource = crate::template_files::decode_yaml(&base_source_bytes).unwrap();
  let doc_path = "documents/business-daily/1.4.0.zip";
  let moved_ids: BTreeSet<_> = base_manifest
    .components
    .iter()
    .filter(|c| c.path.starts_with("documents/business-daily/"))
    .map(|c| c.id.clone())
    .collect();
  base_manifest.components.retain(|c| !moved_ids.contains(&c.id));
  base_manifest
    .exports
    .retain(|e| !moved_ids.contains(&e.source.component));

  // Copy required native families referenced by base_manifest plus the thematic doc zip.
  for dir in [
    "databases",
    "assistants",
    "documents",
    "presentations",
    "diagrams",
    "workflows",
  ] {
    let src = shipped().join(dir);
    if src.exists() {
      copy_tree(&src, &root.path().join(dir));
    }
  }
  copy_tree(&shipped().join("features"), &root.path().join("features"));
  std::fs::create_dir_all(root.path().join("features/base")).unwrap();
  std::fs::create_dir_all(root.path().join("features/document-templates")).unwrap();
  std::fs::write(
    root.path().join("features/base/manifest.yaml"),
    encode_config_yaml(&base_manifest).unwrap(),
  )
  .unwrap();

  let thematic = FeatureBundleSource {
    format_version: 1,
    id: "myoxus.features.document-templates".into(),
    version: "1.0.0".into(),
    capabilities: BTreeMap::from([("documentTemplate".into(), 1)]),
    components: vec![component(
      "document.business-daily.1.4.0",
      FeatureComponentKind::DocumentTemplate,
      doc_path,
    )],
    links: vec![],
    exports: vec![FeatureExport {
      id: "document.business-daily".into(),
      source: FeatureNativeReference {
        component: "document.business-daily.1.4.0".into(),
        export: "business-daily@1.4.0".into(),
        key: None,
      },
      contexts: vec![],
      document: Some(FeatureDocumentPolicy {
        new_workspace_default: true,
      }),
    }],
  };
  std::fs::write(
    root.path().join("features/document-templates/manifest.yaml"),
    encode_config_yaml(&thematic).unwrap(),
  )
  .unwrap();
  let index = ShippedFeatureManifestSet {
    format_version: 1,
    base: "features/base/manifest.yaml".into(),
    bundles: vec!["features/document-templates/manifest.yaml".into()],
  };
  std::fs::write(
    root.path().join("features/shipped.yaml"),
    encode_config_yaml(&index).unwrap(),
  )
  .unwrap();

  let captured = capture_shipped_feature_source_set(root.path()).unwrap();
  assert_eq!(captured.release.bundles.len(), 1);
  assert_eq!(captured.release.bundles[0].id, "myoxus.features.document-templates");
  assert_eq!(captured.catalog.bundles, captured.release.bundles);
  assert_eq!(captured.resolved.active.len(), 2);
  assert_eq!(captured.resolved.active[0], captured.release.base);
  assert_eq!(captured.resolved.active[1], captured.release.bundles[0]);

  // Reject listing myoxus.features.base as a thematic bundle.
  let mut bad_thematic = thematic.clone();
  bad_thematic.id = "myoxus.features.base".into();
  std::fs::write(
    root.path().join("features/document-templates/manifest.yaml"),
    encode_config_yaml(&bad_thematic).unwrap(),
  )
  .unwrap();
  let err = capture_shipped_feature_source_set(root.path())
    .err()
    .expect("base id in bundles must fail")
    .to_string();
  assert!(err.contains("invalid or duplicate shipped bundle id"), "{err}");

  // Restore thematic id and introduce a cross-bundle duplicate document slug (`business-daily` in both base & thematic).
  std::fs::write(
    root.path().join("features/document-templates/manifest.yaml"),
    encode_config_yaml(&thematic).unwrap(),
  )
  .unwrap();
  base_manifest.components.push(component(
    "document.business-daily.1.4.0",
    FeatureComponentKind::DocumentTemplate,
    doc_path,
  ));
  base_manifest.exports.push(thematic.exports[0].clone());
  std::fs::write(
    root.path().join("features/base/manifest.yaml"),
    encode_config_yaml(&base_manifest).unwrap(),
  )
  .unwrap();
  let dup_err = capture_shipped_feature_source_set(root.path())
    .err()
    .expect("cross-bundle duplicate slug must fail")
    .to_string();
  assert!(
    dup_err.contains("duplicate active native provider") || dup_err.contains("duplicate active document"),
    "{dup_err}"
  );
}

#[test]
fn pdf_mail_and_html_feature_bundles_capture_pack_decode_and_reject_tamper_or_stray_files() {
  use myoxus_application::feature_bundle::assemble_feature_catalogs;
  use myoxus_public_render::HTML_CATALOG_FILES;

  let root = tempfile::tempdir().unwrap();
  for dir in ["pdf", "mail", "html"] {
    copy_tree(&shipped().join(dir), &root.path().join(dir));
  }
  std::fs::create_dir_all(root.path().join("features/pdf-templates")).unwrap();
  std::fs::create_dir_all(root.path().join("features/mail-templates")).unwrap();
  std::fs::create_dir_all(root.path().join("features/html-templates")).unwrap();

  // 1. PDF templates bundle with all 7 system slugs + deduplicated shared presentation vendor files.
  let pdf_source = FeatureBundleSource {
    format_version: 1,
    id: "myoxus.features.pdf-templates".into(),
    version: "1.0.0".into(),
    capabilities: BTreeMap::from([("pdfTemplate".into(), 1)]),
    components: crate::pdf_export::SYSTEM_TEMPLATE_SLUGS
      .iter()
      .map(|slug| {
        component(
          &format!("pdf.{slug}"),
          FeatureComponentKind::PdfTemplate,
          &format!("pdf/{slug}/manifest.json"),
        )
      })
      .collect(),
    links: vec![],
    exports: vec![],
  };
  std::fs::write(
    root.path().join("features/pdf-templates/manifest.yaml"),
    encode_config_yaml(&pdf_source).unwrap(),
  )
  .unwrap();
  let pdf_bundle = capture_feature_source(root.path(), "features/pdf-templates/manifest.yaml").unwrap();
  assert_eq!(pdf_bundle.pdf_templates.len(), 7);
  // `myoxus-doc` keeps slug-local `vendor/ilm.typ` distinct from shared `pdf/vendor/...`.
  assert!(pdf_bundle.files.contains_key("pdf/myoxus-doc/vendor/ilm.typ"));
  assert!(
    pdf_bundle.pdf_templates["pdf.myoxus-doc"]
      .files
      .contains_key("vendor/ilm.typ")
  );
  // Shared presentation adapter lives once in `pdf/vendor/...` and is mapped into every presentation bundle.
  assert!(
    pdf_bundle
      .files
      .contains_key("pdf/vendor/myoxus/presentation-adapter.typ")
  );
  assert!(
    pdf_bundle.pdf_templates["pdf.presentation-clean"]
      .files
      .contains_key("vendor/myoxus/presentation-adapter.typ")
  );
  assert!(
    pdf_bundle.pdf_templates["pdf.presentation-focus"]
      .files
      .contains_key("vendor/myoxus/presentation-adapter.typ")
  );
  assert!(pdf_bundle.pdf_templates["pdf.default"].files.contains_key("main.typ"));

  // 2. Mail catalog bundle: exact closed inventory, zero `assets/inter-OFL.txt` archive member.
  let mail_source = FeatureBundleSource {
    format_version: 1,
    id: "myoxus.features.mail-templates".into(),
    version: "1.0.0".into(),
    capabilities: BTreeMap::from([("mailCatalog".into(), 1)]),
    components: vec![component(
      "mail.catalog",
      FeatureComponentKind::MailCatalog,
      "mail/_layout.html",
    )],
    links: vec![],
    exports: vec![],
  };
  std::fs::write(
    root.path().join("features/mail-templates/manifest.yaml"),
    encode_config_yaml(&mail_source).unwrap(),
  )
  .unwrap();
  let mail_bundle = capture_feature_source(root.path(), "features/mail-templates/manifest.yaml").unwrap();
  assert_eq!(mail_bundle.mail_catalogs.len(), 1);
  assert!(!mail_bundle.files.contains_key("mail/assets/inter-OFL.txt"));
  assert!(
    mail_bundle.mail_catalogs["mail.catalog"]
      .files
      .contains_key("_layout.html")
  );

  // 3. HTML catalog bundle: all 17 files including split `i18n/mcp_oauth/{en,de,fr,es}.json`.
  let html_source = FeatureBundleSource {
    format_version: 1,
    id: "myoxus.features.html-templates".into(),
    version: "1.0.0".into(),
    capabilities: BTreeMap::from([("htmlCatalog".into(), 1)]),
    components: vec![component(
      "html.catalog",
      FeatureComponentKind::HtmlCatalog,
      "html/public_page.html.tera",
    )],
    links: vec![],
    exports: vec![],
  };
  std::fs::write(
    root.path().join("features/html-templates/manifest.yaml"),
    encode_config_yaml(&html_source).unwrap(),
  )
  .unwrap();
  let html_bundle = capture_feature_source(root.path(), "features/html-templates/manifest.yaml").unwrap();
  assert_eq!(html_bundle.html_catalogs.len(), 1);
  assert_eq!(html_bundle.files.len(), HTML_CATALOG_FILES.len());
  assert!(html_bundle.files.contains_key("html/i18n/mcp_oauth/de.json"));
  assert_eq!(
    html_bundle.html_catalogs["html.catalog"].files.len(),
    HTML_CATALOG_FILES.len()
  );

  // 4. First-party assembly wires all 3 catalogs; optional provider claim fails closed.
  let base = capture_feature_source(&shipped(), "features/base/manifest.yaml").unwrap();
  let release = FeatureReleaseDescriptor {
    format_version: 1,
    base: base.pin(),
    bundles: vec![pdf_bundle.pin(), mail_bundle.pin(), html_bundle.pin()],
  };
  let catalog = FeatureBundleCatalogSource {
    format_version: 1,
    base: base.pin(),
    bundles: vec![pdf_bundle.pin(), mail_bundle.pin(), html_bundle.pin()],
    optional: vec![],
    retained: vec![],
  };
  let resolved = assemble_feature_catalogs(
    &release,
    &catalog,
    &[
      base.clone(),
      pdf_bundle.clone(),
      mail_bundle.clone(),
      html_bundle.clone(),
    ],
  )
  .expect("first-party assembly with PDF, Mail, HTML bundles");
  assert_eq!(resolved.pdf_catalog.as_ref().unwrap().len(), 7);
  assert!(resolved.mail_catalog.is_some());
  assert!(resolved.html_catalog.is_some());

  // Optional provider attempting to ship any system template kind must be rejected fail-closed.
  for (label, forbidden) in [
    ("pdf", pdf_bundle.clone()),
    ("mail", mail_bundle.clone()),
    ("html", html_bundle.clone()),
  ] {
    let opt_release = FeatureReleaseDescriptor {
      format_version: 1,
      base: base.pin(),
      bundles: vec![],
    };
    let opt_catalog = FeatureBundleCatalogSource {
      format_version: 1,
      base: base.pin(),
      bundles: vec![],
      optional: vec![forbidden.pin()],
      retained: vec![],
    };
    let err = assemble_feature_catalogs(&opt_release, &opt_catalog, &[base.clone(), forbidden])
      .err()
      .unwrap_or_else(|| panic!("optional {label} bundle must be rejected"));
    assert!(
      err.contains("optional provider") && err.contains("cannot own first-party system template catalogs"),
      "{label}: {err}"
    );
  }

  // 5. Tampering with a packed HTML file breaks SHA-256 verification fail-closed
  // at both pack time and archive read time.
  let mut bad_files = html_bundle.files.clone();
  bad_files.insert("html/assets/public.css".into(), b"/* tampered */".to_vec());
  assert!(
    pack_captured_feature_bundle(&html_bundle.manifest, &bad_files)
      .unwrap_err()
      .to_string()
      .contains("SHA-256")
  );
  let valid_zip = pack_captured_feature_bundle(&html_bundle.manifest, &html_bundle.files).unwrap();
  assert!(read_feature_bundle(&valid_zip).is_ok());
  let mut reader = zip::ZipArchive::new(std::io::Cursor::new(&valid_zip)).unwrap();
  let mut tampered_zip = Vec::new();
  {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(&mut tampered_zip));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
    for i in 0..reader.len() {
      let mut entry = reader.by_index(i).unwrap();
      let name = entry.name().unwrap().into_owned();
      writer.start_file(&name, options).unwrap();
      if name == "html/assets/public.css" {
        std::io::Write::write_all(&mut writer, b"/* tampered */").unwrap();
      } else {
        std::io::copy(&mut entry, &mut writer).unwrap();
      }
    }
    writer.finish().unwrap();
  }
  assert!(read_feature_bundle(&tampered_zip).is_err());

  // 6. Undeclared stray file (`mail/assets/inter-OFL.txt`) inside a Mail archive is rejected fail-closed.
  let mut stray_manifest = mail_bundle.manifest.clone();
  let mut stray_files = mail_bundle.files.clone();
  let ofl = b"SIL OFL".to_vec();
  stray_manifest.files.insert(
    "mail/assets/inter-OFL.txt".into(),
    hex::encode(sha2::Sha256::digest(&ofl)),
  );
  stray_files.insert("mail/assets/inter-OFL.txt".into(), ofl);
  let stray_archive = pack_captured_feature_bundle(&stray_manifest, &stray_files).unwrap();
  let stray_err = read_feature_bundle(&stray_archive)
    .expect_err("stray archive member must fail")
    .to_string();
  assert!(stray_err.contains("undeclared native closure member"), "{stray_err}");
}
