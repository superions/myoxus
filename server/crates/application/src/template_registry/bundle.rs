//! Template bundle parsing, validation, and export.
//!
//! A template bundle is a ZIP archive containing:
//! - `manifest.json` — metadata (template_id, version, title, etc.)
//! - `content.template.zip` — the default native document payload
//! - declared locale payloads — fixed native alternatives with SHA-256 metadata
//! - `preview.svg` — optional preview image
//!
//! This module provides:
//! - [`parse_bundle`] — extract and validate bundle structure
//! - [`validate_manifest`] — check manifest field correctness
//! - [`create_export_bundle`] — assemble a ZIP bundle from stored data
//! - [`ParsedBundle`], [`Manifest`], [`ValidationError`] — data types

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::{Cursor, Read};
use std::time::{Duration, Instant};
use tracing::{debug, warn};
use zip::ZipArchive;

use crate::auth::AuthError;
use myoxus_workspace_import::{
  ArchiveIndex, ArchiveLimits, PortableArchiveKind, detect_portable_archive_kind, is_ignored_archive_entry,
  open_inspected_zip, validate_snapshot_archive,
};

const CANONICAL_CONTENT_ENTRY: &str = "content.template.zip";
const LEGACY_CONTENT_ENTRY: &str = "content.affine.zip";
const PREVIEW_ENTRY: &str = "preview.svg";
const MANIFEST_ENTRY: &str = "manifest.json";
pub const PRESENTATION_LAYOUTS_ENTRY: &str = "layouts.template.zip";
pub const PRESENTATION_MASTER_POTX_ENTRY: &str = "master.potx";
pub const PRESENTATION_COVER_PREVIEW_ENTRY: &str = "previews/cover.webp";
pub const DIAGRAM_COVER_PREVIEW_ENTRY: &str = "previews/cover.svg";
const MAX_PRESENTATION_LAYOUTS: usize = 64;
pub const MAX_DIAGRAM_TEMPLATES_PER_BUNDLE: usize = 128;
pub const MAX_DIAGRAM_TEMPLATE_ID_LEN: usize = 128;
const MAX_DIAGRAM_SOURCE_BYTES: usize = 2 * 1024 * 1024;
const MAX_DIAGRAM_PREVIEW_SVG_BYTES: usize = 1024 * 1024;
const MAX_DIAGRAM_TAGS: usize = 24;

const DEFAULT_MAX_ZIP_ENTRIES: usize = 512;
const DEFAULT_MAX_ZIP_SINGLE_FILE_SIZE: u64 = 50 * 1024 * 1024;
const DEFAULT_MAX_ZIP_TOTAL_UNCOMPRESSED_SIZE: u64 = 200 * 1024 * 1024;
const DEFAULT_MAX_ZIP_COMPRESSION_RATIO: f64 = 200.0;
const DEFAULT_MAX_ZIP_PATH_LENGTH: usize = 512;

// ─── Types ───────────────────────────────────────────────────────────────────

/// Severity level for bundle validation errors.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum ValidationSeverity {
  /// Fatal — bundle cannot be imported.
  Error,
  /// Non-fatal — bundle can be imported but something is suboptimal.
  Warning,
}

/// A single validation finding from manifest or bundle structure checks.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ValidationError {
  /// Machine-readable error code (e.g. `"MISSING_FIELD"`, `"INVALID_VERSION"`).
  pub code: String,
  /// Human-readable description of the problem.
  pub message: String,
  /// The manifest field that caused the error, if applicable.
  pub field: Option<String>,
  /// JSON pointer path to the failing value, if applicable.
  pub path: Option<String>,
  /// Whether this is a fatal error or a warning.
  pub severity: ValidationSeverity,
}

/// Parsed manifest from `manifest.json` inside a template bundle.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Manifest {
  /// Stable template identifier (slug-like, e.g. `"weekly-standup"`).
  pub template_id: String,
  /// Semantic version string (e.g. `"1.0.0"`).
  pub version: String,
  /// Display title for the template.
  pub title: String,
  /// Optional description of the template.
  pub description: Option<String>,
  /// Organisational category (e.g. `"project-management"`).
  pub category: Option<String>,
  /// Free-form tags for filtering.
  #[serde(default)]
  pub tags: Vec<String>,
  /// Default payload language; older single-language bundles used this as a hint.
  pub locale: Option<String>,
  /// Template kind (e.g. `"page"`, `"edgeless"`, `"presentation"`, `"diagram"`).
  pub kind: Option<String>,
  /// Optional manifest envelope schema version (used by diagram template bundles).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub schema_version: Option<u32>,
  /// Minimum server version required to use this template.
  pub min_server_version: Option<String>,
  /// SHA-256 checksum of `content.template.zip` (or `layouts.template.zip` for presentation templates,
  /// or canonical diagram payload preimage for diagram template bundles).
  pub checksum: Option<String>,
  /// Optional bundle cover preview relative path (e.g. `previews/cover.svg` for diagram bundles).
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub preview_path: Option<String>,
  /// Native alternatives are captured with the bundle, never generated at runtime.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub localized_contents: BTreeMap<String, LocalizedContent>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub title_policy: Option<TitlePolicy>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub purpose: Option<TemplatePurpose>,
  /// Localized display titles for templates that share one structural payload (e.g. presentations).
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub localized_titles: BTreeMap<String, String>,
  /// Localized display descriptions for templates that share one structural payload.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub localized_descriptions: BTreeMap<String, String>,
  /// Optional per-locale title/description overrides for diagram template bundles.
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub locales: BTreeMap<String, DiagramTemplateLocaleOverride>,
  /// Presentation-specific metadata present when `kind == Some("presentation")`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub presentation: Option<PresentationTemplateManifest>,
  /// Diagram-specific metadata present when `kind == Some("diagram")`.
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub diagram: Option<DiagramTemplateManifest>,
}

/// Slide canvas dimensions in Edgeless world points.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlideSize {
  pub width: f64,
  pub height: f64,
}

/// Visual theme summary carried by a presentation template manifest.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationThemeDescriptor {
  pub primary_font: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub heading_font: Option<String>,
  pub background: String,
  pub foreground: String,
  pub accent: String,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub palette: Vec<String>,
}

/// Descriptor for one slide layout included in a presentation template bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationLayoutDescriptor {
  pub id: String,
  pub role: String,
  pub title: String,
  pub preview_path: String,
}

/// Strict presentation template metadata embedded inside `manifest.json` when `kind == "presentation"`.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct PresentationTemplateManifest {
  pub aspect_ratio: String,
  pub slide_size: PresentationSlideSize,
  pub theme: PresentationThemeDescriptor,
  pub layouts: Vec<PresentationLayoutDescriptor>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub cover_preview: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub default_transition: Option<yjs::edgeless::SlideTransition>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub master_potx_sha256: Option<String>,
}

impl PresentationTemplateManifest {
  /// Effective relative archive path for the cover WebP preview.
  pub fn cover_preview_path(&self) -> &str {
    self
      .cover_preview
      .as_deref()
      .unwrap_or(PRESENTATION_COVER_PREVIEW_ENTRY)
  }
}

/// Source format carried by a canonical diagram template bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramTemplateFormat {
  Mermaid,
  Bpmn,
}

impl DiagramTemplateFormat {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Mermaid => "mermaid",
      Self::Bpmn => "bpmn",
    }
  }

  pub fn file_extension(self) -> &'static str {
    match self {
      Self::Mermaid => ".mmd",
      Self::Bpmn => ".bpmn",
    }
  }

  pub fn source_content_type(self) -> &'static str {
    match self {
      Self::Mermaid => "text/plain; charset=utf-8",
      Self::Bpmn => "application/xml; charset=utf-8",
    }
  }
}

/// Complexity tier for a curated diagram template entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramTemplateComplexity {
  Starter,
  Advanced,
}

impl DiagramTemplateComplexity {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Starter => "starter",
      Self::Advanced => "advanced",
    }
  }
}

/// Functional category for a curated diagram template entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum DiagramTemplateCategory {
  Processes,
  Software,
  Planning,
  Data,
}

impl DiagramTemplateCategory {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::Processes => "processes",
      Self::Software => "software",
      Self::Planning => "planning",
      Self::Data => "data",
    }
  }
}

/// Localized display copy override for a diagram bundle or diagram template entry.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateLocaleOverride {
  pub title: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub description: Option<String>,
}

/// One curated diagram template entry declared inside a diagram template bundle.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateEntry {
  pub id: String,
  pub diagram_type: String,
  pub category: DiagramTemplateCategory,
  pub complexity: DiagramTemplateComplexity,
  pub title: String,
  pub description: String,
  #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
  pub locales: BTreeMap<String, DiagramTemplateLocaleOverride>,
  #[serde(default, skip_serializing_if = "Vec::is_empty")]
  pub tags: Vec<String>,
  pub source_path: String,
  pub source_sha256: String,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub preview_path: Option<String>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub preview_sha256: Option<String>,
}

/// Strict diagram template metadata embedded inside `manifest.json` when `kind == "diagram"`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagramTemplateManifest {
  pub format: DiagramTemplateFormat,
  pub templates: Vec<DiagramTemplateEntry>,
}

/// Canonical 22 production visual Mermaid diagram families.
pub const CANONICAL_MERMAID_DIAGRAM_TYPES: &[&str] = &[
  "flowchart",
  "sequenceDiagram",
  "stateDiagram-v2",
  "classDiagram",
  "erDiagram",
  "architecture",
  "c4",
  "block",
  "requirementDiagram",
  "mindmap",
  "gitGraph",
  "gantt",
  "timeline",
  "kanban",
  "journey",
  "packet",
  "pie",
  "quadrantChart",
  "radar",
  "sankey",
  "xychart",
  "treemap",
];

/// Normalizes legacy or variant Mermaid/BPMN diagram type aliases into their canonical family key.
pub fn normalize_diagram_type(raw: &str) -> &str {
  match raw.trim() {
    "flowchart-elk" | "flowchart-v2" | "graph" => "flowchart",
    "stateDiagram" => "stateDiagram-v2",
    "classDiagram-v2" => "classDiagram",
    "architecture-beta" => "architecture",
    "block-beta" => "block",
    "packet-beta" => "packet",
    "radar-beta" => "radar",
    "sankey-beta" => "sankey",
    "xychart-beta" => "xychart",
    "treemap-beta" => "treemap",
    "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment" => "c4",
    other => other,
  }
}

/// Returns `true` when `diagram_type` is one of the 22 canonical Mermaid visual family keys.
pub fn is_valid_mermaid_diagram_type(diagram_type: &str) -> bool {
  CANONICAL_MERMAID_DIAGRAM_TYPES.contains(&diagram_type)
}

fn is_lower_sha256_hex(value: &str) -> bool {
  value.len() == 64 && value.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// Validates a diagram template entry identifier slug (lowercase ASCII slug, at most 128 bytes).
pub fn is_valid_diagram_template_id(id: &str) -> bool {
  id.len() <= MAX_DIAGRAM_TEMPLATE_ID_LEN && is_valid_slug(id)
}

/// Validates that a diagram source path stays strictly under `templates/<slug>.<ext>` with no traversal.
pub fn is_safe_diagram_source_path(path: &str, format: DiagramTemplateFormat) -> bool {
  let ext = format.file_extension();
  if path.is_empty()
    || path.len() > 256
    || path.contains('\\')
    || path.contains(':')
    || !path.starts_with("templates/")
    || !path.ends_with(ext)
  {
    return false;
  }
  let mut segments = path.split('/');
  let Some("templates") = segments.next() else {
    return false;
  };
  let Some(file) = segments.next() else {
    return false;
  };
  if segments.next().is_some() || file.len() <= ext.len() {
    return false;
  }
  let stem = &file[..file.len() - ext.len()];
  is_valid_slug(stem)
}

/// Validates that a diagram SVG preview path stays strictly under `previews/<slug>.svg` with no traversal.
pub fn is_safe_diagram_preview_svg_path(path: &str) -> bool {
  if path.is_empty()
    || path.len() > 256
    || path.contains('\\')
    || path.contains(':')
    || !path.starts_with("previews/")
    || !path.ends_with(".svg")
  {
    return false;
  }
  let mut segments = path.split('/');
  let Some("previews") = segments.next() else {
    return false;
  };
  let Some(file) = segments.next() else {
    return false;
  };
  if segments.next().is_some() || file.len() <= 4 {
    return false;
  }
  let stem = &file[..file.len() - 4];
  is_valid_slug(stem)
}

/// Builds the deterministic, compression-independent canonical preimage bytes hashed as `manifest.checksum`
/// for a diagram template bundle.
pub fn canonical_diagram_payload_bytes(manifest: &Manifest, cover_preview_bytes: Option<&[u8]>) -> Option<Vec<u8>> {
  let diagram = manifest.diagram.as_ref()?;
  let hash_str = |value: &str| hex::encode(Sha256::digest(value.as_bytes()));
  let mut lines = Vec::with_capacity(diagram.templates.len() + 7);
  lines.push("myoxus-diagram-bundle-v1".to_string());
  lines.push(format!("template_id:{}", manifest.template_id));
  lines.push(format!("version:{}", manifest.version));
  lines.push(format!("format:{}", diagram.format.as_str()));
  lines.push(format!("title_sha256:{}", hash_str(&manifest.title)));
  lines.push(format!(
    "description_sha256:{}",
    hash_str(manifest.description.as_deref().unwrap_or(""))
  ));
  if let Some(cover_bytes) = cover_preview_bytes {
    let cover_path = manifest.preview_path.as_deref().unwrap_or(DIAGRAM_COVER_PREVIEW_ENTRY);
    lines.push(format!(
      "cover:{}:{}",
      cover_path,
      hex::encode(Sha256::digest(cover_bytes))
    ));
  }
  let mut entries: Vec<&DiagramTemplateEntry> = diagram.templates.iter().collect();
  entries.sort_by(|a, b| a.source_path.cmp(&b.source_path).then_with(|| a.id.cmp(&b.id)));
  for entry in entries {
    lines.push(format!(
      "entry:{}:{}:{}:{}:{}:{}:{}:{}:{}:{}",
      entry.source_path,
      entry.source_sha256,
      entry.preview_path.as_deref().unwrap_or("-"),
      entry.preview_sha256.as_deref().unwrap_or("-"),
      entry.id,
      entry.diagram_type,
      entry.category.as_str(),
      entry.complexity.as_str(),
      hash_str(&entry.title),
      hash_str(&entry.description),
    ));
  }
  let mut out = lines.join("\n");
  out.push('\n');
  Some(out.into_bytes())
}

/// Computes the deterministic SHA-256 hex digest of a diagram template bundle independently of ZIP framing.
pub fn compute_diagram_bundle_checksum(manifest: &Manifest, cover_preview_bytes: Option<&[u8]>) -> Option<String> {
  let payload = canonical_diagram_payload_bytes(manifest, cover_preview_bytes)?;
  Some(hex::encode(Sha256::digest(&payload)))
}

fn first_mermaid_directive_token(source: &str) -> Option<&str> {
  let mut text = source.strip_prefix('\u{feff}').unwrap_or(source);
  // Skip optional YAML frontmatter block (`---` ... `---`).
  let trimmed_start = text.trim_start();
  if let Some(after_open) = trimmed_start.strip_prefix("---")
    && (after_open.starts_with('\n') || after_open.starts_with("\r\n"))
  {
    let body = after_open.trim_start_matches(['\r', '\n']);
    let mut offset = 0usize;
    let mut found_close = false;
    for line in body.split_inclusive('\n') {
      offset += line.len();
      if line.trim() == "---" {
        found_close = true;
        break;
      }
    }
    if found_close {
      text = &body[offset..];
    }
  }

  let mut in_directive_block = false;
  for raw_line in text.lines() {
    let line = raw_line.trim();
    if in_directive_block {
      if line.contains("}%%") {
        in_directive_block = false;
      }
      continue;
    }
    if line.is_empty() {
      continue;
    }
    if line.starts_with("%%{") {
      if !line.contains("}%%") {
        in_directive_block = true;
      }
      continue;
    }
    if line.starts_with("%%") {
      continue;
    }
    return line.split(|c: char| c.is_whitespace() || c == ':' || c == '(').next();
  }
  None
}

fn mermaid_header_matches_family(diagram_type: &str, token: &str) -> bool {
  match diagram_type {
    "flowchart" => matches!(token, "flowchart" | "flowchart-elk" | "flowchart-v2" | "graph"),
    "sequenceDiagram" => token == "sequenceDiagram",
    "stateDiagram-v2" => matches!(token, "stateDiagram-v2" | "stateDiagram"),
    "classDiagram" => matches!(token, "classDiagram" | "classDiagram-v2"),
    "erDiagram" => token == "erDiagram",
    "architecture" => matches!(token, "architecture-beta" | "architecture"),
    "c4" => matches!(
      token,
      "C4Context" | "C4Container" | "C4Component" | "C4Dynamic" | "C4Deployment"
    ),
    "block" => matches!(token, "block-beta" | "block"),
    "requirementDiagram" => token == "requirementDiagram",
    "mindmap" => token == "mindmap",
    "gitGraph" => token == "gitGraph",
    "gantt" => token == "gantt",
    "timeline" => token == "timeline",
    "kanban" => token == "kanban",
    "journey" => token == "journey",
    "packet" => matches!(token, "packet-beta" | "packet"),
    "pie" => token == "pie",
    "quadrantChart" => token == "quadrantChart",
    "radar" => matches!(token, "radar-beta" | "radar"),
    "sankey" => matches!(token, "sankey-beta" | "sankey"),
    "xychart" => matches!(token, "xychart-beta" | "xychart"),
    "treemap" => matches!(token, "treemap-beta" | "treemap"),
    _ => false,
  }
}

/// Validates a Mermaid template source payload for UTF-8, bounded size, and family directive header sanity.
pub fn validate_mermaid_source(bytes: &[u8], diagram_type: &str) -> Result<(), AuthError> {
  if bytes.is_empty() || bytes.len() > MAX_DIAGRAM_SOURCE_BYTES {
    return Err(template_input_error(
      "INVALID_MERMAID_SOURCE",
      "Mermaid template source must be non-empty and at most 2 MiB",
    ));
  }
  let text = std::str::from_utf8(bytes)
    .map_err(|_| template_input_error("INVALID_MERMAID_SOURCE", "Mermaid template source must be valid UTF-8"))?;
  let Some(token) = first_mermaid_directive_token(text) else {
    return Err(template_input_error(
      "INVALID_MERMAID_SOURCE",
      "Mermaid template source is missing a diagram directive header",
    ));
  };
  if !mermaid_header_matches_family(diagram_type, token) {
    return Err(template_input_error(
      "INVALID_MERMAID_SOURCE",
      format!("Mermaid source header '{token}' does not match declared diagramType '{diagram_type}'"),
    ));
  }
  Ok(())
}

fn xml_local_name(raw: &[u8]) -> &[u8] {
  match raw.iter().rposition(|b| *b == b':') {
    Some(idx) => &raw[idx + 1..],
    None => raw,
  }
}

/// Validates a BPMN 2.0 XML payload for UTF-8, strict XXE rejection (`<!DOCTYPE` / `<!ENTITY`),
/// well-formedness, single BPMN 2.0 `definitions` root, and at least one `process` element.
pub fn validate_bpmn_source(bytes: &[u8]) -> Result<(), AuthError> {
  const BPMN_NS: &str = "http://www.omg.org/spec/BPMN/20100524/MODEL";
  if bytes.is_empty() || bytes.len() > MAX_DIAGRAM_SOURCE_BYTES {
    return Err(template_input_error(
      "INVALID_BPMN_XML",
      "BPMN template source must be non-empty and at most 2 MiB",
    ));
  }
  let text = std::str::from_utf8(bytes)
    .map_err(|_| template_input_error("INVALID_BPMN_XML", "BPMN template source must be valid UTF-8"))?;
  let text = text.strip_prefix('\u{feff}').unwrap_or(text);
  let lower = text.to_ascii_lowercase();
  if lower.contains("<!doctype") || lower.contains("<!entity") {
    return Err(template_input_error(
      "INVALID_BPMN_XXE",
      "BPMN template XML must not contain DOCTYPE or ENTITY declarations",
    ));
  }

  let mut reader = quick_xml::Reader::from_str(text);
  reader.config_mut().check_end_names = true;
  let mut buf = Vec::new();
  let mut saw_root = false;
  let mut root_closed = false;
  let mut has_bpmn_namespace = false;
  let mut has_process = false;
  let mut depth: usize = 0;

  loop {
    match reader.read_event_into(&mut buf) {
      Ok(quick_xml::events::Event::DocType(_)) => {
        return Err(template_input_error(
          "INVALID_BPMN_XXE",
          "BPMN template XML must not contain DOCTYPE declarations",
        ));
      }
      Ok(quick_xml::events::Event::Start(ref e)) => {
        if root_closed {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML must have a single root element",
          ));
        }
        let name = e.name();
        let local = xml_local_name(name.as_ref());
        let is_root = !saw_root;
        if is_root {
          if local != b"definitions" {
            return Err(template_input_error(
              "INVALID_BPMN_XML",
              "BPMN template XML root element must be <definitions>",
            ));
          }
          saw_root = true;
        }
        for attr in e.attributes() {
          let attr =
            attr.map_err(|err| template_input_error("INVALID_BPMN_XML", format!("malformed BPMN attribute: {err}")))?;
          let decoded = attr
            .decoded_and_normalized_value(quick_xml::XmlVersion::Explicit1_0, reader.decoder())
            .map_err(|err| {
              template_input_error("INVALID_BPMN_XML", format!("malformed BPMN attribute value: {err}"))
            })?;
          if is_root {
            let key = attr.key.as_ref();
            let is_xmlns = key == b"xmlns" || (key.starts_with(b"xmlns:") && key.len() > b"xmlns:".len());
            if is_xmlns && decoded.trim() == BPMN_NS {
              has_bpmn_namespace = true;
            }
          }
        }
        if local == b"process" {
          has_process = true;
        }
        depth += 1;
        if depth > 128 {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML nesting exceeds safe depth limit",
          ));
        }
      }
      Ok(quick_xml::events::Event::Empty(ref e)) => {
        if root_closed {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML must have a single root element",
          ));
        }
        if !saw_root {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML root element must not be empty",
          ));
        }
        for attr in e.attributes() {
          let attr =
            attr.map_err(|err| template_input_error("INVALID_BPMN_XML", format!("malformed BPMN attribute: {err}")))?;
          attr
            .decoded_and_normalized_value(quick_xml::XmlVersion::Explicit1_0, reader.decoder())
            .map_err(|err| {
              template_input_error("INVALID_BPMN_XML", format!("malformed BPMN attribute value: {err}"))
            })?;
        }
        let name = e.name();
        let local = xml_local_name(name.as_ref());
        if local == b"process" {
          has_process = true;
        }
      }
      Ok(quick_xml::events::Event::End(_)) => {
        if depth == 0 {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "unexpected closing tag in BPMN template XML",
          ));
        }
        depth -= 1;
        if depth == 0 {
          root_closed = true;
        }
      }
      Ok(quick_xml::events::Event::Text(ref text)) => {
        if depth == 0 && !text.iter().all(|b| b.is_ascii_whitespace()) {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML must not contain non-whitespace text outside the root element",
          ));
        }
      }
      Ok(quick_xml::events::Event::CData(_)) => {
        if depth == 0 {
          return Err(template_input_error(
            "INVALID_BPMN_XML",
            "BPMN template XML must not contain CDATA outside the root element",
          ));
        }
      }
      Ok(quick_xml::events::Event::Eof) => break,
      Ok(_) => {}
      Err(err) => {
        return Err(template_input_error(
          "INVALID_BPMN_XML",
          format!("malformed BPMN XML: {err}"),
        ));
      }
    }
    buf.clear();
  }

  if depth != 0 {
    return Err(template_input_error(
      "INVALID_BPMN_XML",
      "BPMN template XML is truncated or contains unclosed elements",
    ));
  }
  if !saw_root || !root_closed || !has_bpmn_namespace || !has_process {
    return Err(template_input_error(
      "INVALID_BPMN_XML",
      "BPMN template XML must declare the BPMN 2.0 namespace and at least one <process>",
    ));
  }
  Ok(())
}

fn validate_svg_urls(lower_text: &str, context: &str) -> Result<(), AuthError> {
  let mut rest = lower_text;
  while let Some(idx) = rest.find("url(") {
    let after_open = &rest[idx + 4..];
    let Some(close_idx) = after_open.find(')') else {
      return Err(template_input_error(
        "UNSAFE_PREVIEW_SVG",
        format!("SVG preview contains malformed url(...) in {context}"),
      ));
    };
    let raw_arg = after_open[..close_idx].trim();
    let unquoted = if raw_arg.len() >= 2
      && ((raw_arg.starts_with('"') && raw_arg.ends_with('"'))
        || (raw_arg.starts_with('\'') && raw_arg.ends_with('\'')))
    {
      raw_arg[1..raw_arg.len() - 1].trim()
    } else {
      raw_arg
    };
    if !unquoted.starts_with('#')
      || unquoted.len() < 2
      || unquoted
        .chars()
        .any(|c| c.is_whitespace() || c.is_ascii_control() || matches!(c, '\'' | '"' | '(' | ')' | '\\'))
    {
      return Err(template_input_error(
        "UNSAFE_PREVIEW_SVG",
        format!("SVG preview contains forbidden external or non-fragment url(...) in {context}"),
      ));
    }
    rest = &after_open[close_idx + 1..];
  }
  Ok(())
}

fn validate_svg_style_css(css: &str, context: &str) -> Result<(), AuthError> {
  if css.contains('\\') || css.contains("/*") || css.contains("*/") {
    return Err(template_input_error(
      "UNSAFE_PREVIEW_SVG",
      format!("SVG preview contains forbidden CSS comment or escape sequence in {context}"),
    ));
  }
  let lower = css.to_ascii_lowercase();
  let compact: String = lower
    .chars()
    .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
    .collect();
  for forbidden in [
    "@import",
    "javascript:",
    "vbscript:",
    "data:text/html",
    "expression(",
    "image-set(",
    "-webkit-image-set(",
    "image(",
    "cross-fade(",
    "http://",
    "https://",
  ] {
    if lower.contains(forbidden) || compact.contains(forbidden) {
      return Err(template_input_error(
        "UNSAFE_PREVIEW_SVG",
        format!("SVG preview contains forbidden CSS construct '{forbidden}' in {context}"),
      ));
    }
  }
  validate_svg_urls(&lower, context)
}

fn is_reserved_diagram_cover_preview_path(manifest: &Manifest, preview_path: &str) -> bool {
  preview_path == DIAGRAM_COVER_PREVIEW_ENTRY || manifest.preview_path.as_deref() == Some(preview_path)
}

/// Validates a static SVG preview thumbnail: rejects active script/event/link/animation/PI/external-fetch
/// constructs (including XML entity and `<style>` CSS bypasses) while permitting safe `<style>` blocks
/// such as `@media (prefers-color-scheme: dark)` color rules, then verifies parseability via `usvg`.
pub fn validate_static_svg_preview(bytes: &[u8]) -> Result<(), AuthError> {
  const MAX_SVG_EVENTS: usize = 100_000;
  if bytes.is_empty() || bytes.len() > MAX_DIAGRAM_PREVIEW_SVG_BYTES || bytes.starts_with(&[0x1f, 0x8b]) {
    return Err(template_input_error(
      "INVALID_PREVIEW_SVG",
      "SVG preview must be non-empty, uncompressed, and at most 1 MiB",
    ));
  }
  let text = std::str::from_utf8(bytes)
    .map_err(|_| template_input_error("INVALID_PREVIEW_SVG", "SVG preview must be valid UTF-8"))?;
  let text = text.strip_prefix('\u{feff}').unwrap_or(text);
  let lower = text.to_ascii_lowercase();
  for forbidden in [
    "<!doctype",
    "<!entity",
    "<script",
    "</script",
    "<foreignobject",
    "</foreignobject",
    "javascript:",
    "vbscript:",
    "data:text/html",
  ] {
    if lower.contains(forbidden) {
      return Err(template_input_error(
        "UNSAFE_PREVIEW_SVG",
        format!("SVG preview contains forbidden construct '{forbidden}'"),
      ));
    }
  }

  let mut reader = quick_xml::Reader::from_str(text);
  reader.config_mut().check_end_names = true;
  let mut buf = Vec::new();
  let mut events = 0usize;
  let mut saw_svg_root = false;
  let mut root_closed = false;
  let mut depth = 0usize;
  let mut in_style_depth = 0usize;
  let mut style_buf = String::new();

  let check_element = |e: &quick_xml::events::BytesStart<'_>,
                       decoder: quick_xml::Decoder,
                       saw_svg_root: &mut bool,
                       root_closed: bool|
   -> Result<String, AuthError> {
    if root_closed {
      return Err(template_input_error(
        "INVALID_PREVIEW_SVG",
        "SVG preview must have a single root element",
      ));
    }
    let name = e.name();
    let local = std::str::from_utf8(xml_local_name(name.as_ref()))
      .map_err(|_| template_input_error("INVALID_PREVIEW_SVG", "invalid UTF-8 SVG element name"))?
      .to_ascii_lowercase();
    if !*saw_svg_root {
      if local != "svg" {
        return Err(template_input_error(
          "INVALID_PREVIEW_SVG",
          "SVG preview root element must be <svg>",
        ));
      }
      *saw_svg_root = true;
    }
    if matches!(
      local.as_str(),
      "script"
        | "foreignobject"
        | "iframe"
        | "object"
        | "embed"
        | "a"
        | "animate"
        | "animatemotion"
        | "animatetransform"
        | "set"
        | "handler"
    ) {
      return Err(template_input_error(
        "UNSAFE_PREVIEW_SVG",
        format!("SVG preview contains forbidden element <{local}>"),
      ));
    }
    for attr in e.attributes() {
      let attr =
        attr.map_err(|err| template_input_error("INVALID_PREVIEW_SVG", format!("malformed SVG attribute: {err}")))?;
      let attr_key = std::str::from_utf8(attr.key.as_ref())
        .map_err(|_| template_input_error("INVALID_PREVIEW_SVG", "invalid UTF-8 SVG attribute name"))?
        .to_ascii_lowercase();
      let attr_local = std::str::from_utf8(xml_local_name(attr.key.as_ref()))
        .map_err(|_| template_input_error("INVALID_PREVIEW_SVG", "invalid UTF-8 SVG attribute name"))?
        .to_ascii_lowercase();
      if attr_local.starts_with("on") || attr_key == "xml:base" {
        return Err(template_input_error(
          "UNSAFE_PREVIEW_SVG",
          format!("SVG preview contains forbidden attribute '{attr_key}'"),
        ));
      }
      let decoded = attr
        .decoded_and_normalized_value(quick_xml::XmlVersion::Explicit1_0, decoder)
        .map_err(|err| template_input_error("INVALID_PREVIEW_SVG", format!("malformed SVG attribute value: {err}")))?;
      if decoded.contains('\\') {
        return Err(template_input_error(
          "UNSAFE_PREVIEW_SVG",
          format!("SVG preview contains forbidden escape character in '{attr_key}'"),
        ));
      }
      let normalized = decoded.trim().to_ascii_lowercase();
      if matches!(attr_local.as_str(), "href" | "src")
        && (!normalized.starts_with('#')
          || normalized.len() < 2
          || normalized.chars().any(|c| c.is_whitespace() || c.is_ascii_control()))
      {
        return Err(template_input_error(
          "UNSAFE_PREVIEW_SVG",
          format!("SVG preview reference attribute '{attr_key}' must be a local #fragment"),
        ));
      }
      if attr_local == "style" {
        validate_svg_style_css(&decoded, "style")?;
      } else {
        let compact: String = normalized
          .chars()
          .filter(|c| !c.is_ascii_whitespace() && !c.is_ascii_control())
          .collect();
        for forbidden in ["javascript:", "vbscript:", "data:text/html"] {
          if normalized.contains(forbidden) || compact.contains(forbidden) {
            return Err(template_input_error(
              "UNSAFE_PREVIEW_SVG",
              format!("SVG preview contains forbidden scheme '{forbidden}' in '{attr_key}'"),
            ));
          }
        }
        validate_svg_urls(&normalized, &attr_key)?;
      }
    }
    Ok(local)
  };

  loop {
    events += 1;
    if events > MAX_SVG_EVENTS {
      return Err(template_input_error(
        "INVALID_PREVIEW_SVG",
        "SVG preview exceeds maximum XML event limit",
      ));
    }
    match reader.read_event_into(&mut buf) {
      Ok(quick_xml::events::Event::DocType(_)) | Ok(quick_xml::events::Event::PI(_)) => {
        return Err(template_input_error(
          "UNSAFE_PREVIEW_SVG",
          "SVG preview must not contain DOCTYPE or processing instruction declarations",
        ));
      }
      Ok(quick_xml::events::Event::Start(ref e)) => {
        let local = check_element(e, reader.decoder(), &mut saw_svg_root, root_closed)?;
        depth += 1;
        if local == "style" {
          in_style_depth += 1;
        }
      }
      Ok(quick_xml::events::Event::Empty(ref e)) => {
        let was_root = !saw_svg_root;
        check_element(e, reader.decoder(), &mut saw_svg_root, root_closed)?;
        if was_root {
          root_closed = true;
        }
      }
      Ok(quick_xml::events::Event::End(ref e)) => {
        let name = e.name();
        let local = std::str::from_utf8(xml_local_name(name.as_ref()))
          .unwrap_or("")
          .to_ascii_lowercase();
        if local == "style" && in_style_depth > 0 {
          in_style_depth -= 1;
          if in_style_depth == 0 {
            validate_svg_style_css(&style_buf, "<style>")?;
            style_buf.clear();
          }
        }
        if depth == 0 {
          return Err(template_input_error(
            "INVALID_PREVIEW_SVG",
            "unexpected closing tag in SVG preview",
          ));
        }
        depth -= 1;
        if depth == 0 {
          root_closed = true;
        }
      }
      Ok(quick_xml::events::Event::Text(ref e)) if in_style_depth > 0 => {
        let chunk = reader
          .decoder()
          .decode(e.as_ref())
          .map_err(|err| template_input_error("INVALID_PREVIEW_SVG", format!("invalid SVG <style> text: {err}")))?;
        style_buf.push_str(&chunk);
      }
      Ok(quick_xml::events::Event::CData(ref e)) if in_style_depth > 0 => {
        let chunk = reader
          .decoder()
          .decode(e.as_ref())
          .map_err(|err| template_input_error("INVALID_PREVIEW_SVG", format!("invalid SVG <style> CDATA: {err}")))?;
        style_buf.push_str(&chunk);
      }
      Ok(quick_xml::events::Event::GeneralRef(ref r)) if in_style_depth > 0 => {
        if let Ok(Some(ch)) = r.resolve_char_ref() {
          style_buf.push(ch);
        } else if let Ok(name) = r.decode()
          && let Some(resolved) = quick_xml::escape::resolve_predefined_entity(&name)
        {
          style_buf.push_str(resolved);
        } else {
          return Err(template_input_error(
            "UNSAFE_PREVIEW_SVG",
            "SVG preview <style> contains an unknown XML entity reference",
          ));
        }
      }
      Ok(quick_xml::events::Event::Eof) => break,
      Ok(_) => {}
      Err(err) => {
        return Err(template_input_error(
          "INVALID_PREVIEW_SVG",
          format!("malformed SVG XML: {err}"),
        ));
      }
    }
    buf.clear();
  }
  if in_style_depth > 0 {
    validate_svg_style_css(&style_buf, "<style>")?;
  }
  if depth != 0 {
    return Err(template_input_error(
      "INVALID_PREVIEW_SVG",
      "SVG preview is truncated or contains unclosed elements",
    ));
  }
  if !saw_svg_root {
    return Err(template_input_error(
      "INVALID_PREVIEW_SVG",
      "SVG preview is missing <svg> root element",
    ));
  }
  crate::svg_sanitizer::sanitize_svg(bytes)
    .map_err(|err| template_input_error("INVALID_PREVIEW_SVG", format!("SVG preview rejected: {err}")))?;
  Ok(())
}

/// Maximum pixel dimension (width or height) accepted for presentation template WebP previews.
pub const MAX_PREVIEW_WEBP_DIMENSION: u32 = 4096;

fn parse_vp8_keyframe_dims(payload: &[u8]) -> Option<(u32, u32)> {
  if payload.len() < 10 || (payload[0] & 0x01) != 0 || payload[3..6] != [0x9D, 0x01, 0x2A] {
    return None;
  }
  let width = u32::from(u16::from_le_bytes([payload[6], payload[7]]) & 0x3FFF);
  let height = u32::from(u16::from_le_bytes([payload[8], payload[9]]) & 0x3FFF);
  if (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&width) && (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&height) {
    Some((width, height))
  } else {
    None
  }
}

fn parse_vp8l_dims(payload: &[u8]) -> Option<(u32, u32)> {
  if payload.len() < 5 || payload[0] != 0x2F {
    return None;
  }
  let bits = u32::from_le_bytes([payload[1], payload[2], payload[3], payload[4]]);
  let width = (bits & 0x3FFF) + 1;
  let height = ((bits >> 14) & 0x3FFF) + 1;
  if (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&width) && (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&height) {
    Some((width, height))
  } else {
    None
  }
}

/// Parses and structurally validates a RIFF/WEBP container (`VP8 `, `VP8L`, or `VP8X` + sub-chunks),
/// ensuring RIFF/chunk bounds are consistent, an image bitstream chunk exists, and every canvas/frame
/// dimension stays within `1..=MAX_PREVIEW_WEBP_DIMENSION`.
pub fn webp_dimensions(bytes: &[u8]) -> Option<(u32, u32)> {
  if bytes.len() < 20 || &bytes[0..4] != b"RIFF" || &bytes[8..12] != b"WEBP" {
    return None;
  }
  let riff_size = u32::from_le_bytes([bytes[4], bytes[5], bytes[6], bytes[7]]) as usize;
  if riff_size < 12 {
    return None;
  }
  let riff_end = 8usize.checked_add(riff_size)?;
  if riff_end > bytes.len() || bytes.len() - riff_end > 1 {
    return None;
  }

  let mut pos = 12usize;
  let mut is_extended = false;
  let mut canvas_dims: Option<(u32, u32)> = None;
  let mut has_image_chunk = false;
  let mut has_anim = false;
  let mut has_anmf = false;
  let mut chunks_seen = 0usize;

  while pos < riff_end {
    if riff_end - pos < 8 || chunks_seen >= 256 {
      return None;
    }
    let fourcc = &bytes[pos..pos + 4];
    let chunk_size = u32::from_le_bytes([bytes[pos + 4], bytes[pos + 5], bytes[pos + 6], bytes[pos + 7]]) as usize;
    let payload_start = pos + 8;
    let payload_end = payload_start.checked_add(chunk_size)?;
    if payload_end > riff_end {
      return None;
    }
    let payload = &bytes[payload_start..payload_end];

    if chunks_seen == 0 {
      match fourcc {
        b"VP8 " => {
          canvas_dims = Some(parse_vp8_keyframe_dims(payload)?);
          has_image_chunk = true;
        }
        b"VP8L" => {
          canvas_dims = Some(parse_vp8l_dims(payload)?);
          has_image_chunk = true;
        }
        b"VP8X" => {
          if chunk_size != 10 {
            return None;
          }
          let width = 1 + (u32::from(payload[4]) | (u32::from(payload[5]) << 8) | (u32::from(payload[6]) << 16));
          let height = 1 + (u32::from(payload[7]) | (u32::from(payload[8]) << 8) | (u32::from(payload[9]) << 16));
          if !(1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&width) || !(1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&height) {
            return None;
          }
          canvas_dims = Some((width, height));
          is_extended = true;
        }
        _ => return None,
      }
    } else {
      if !is_extended {
        // Simple VP8/VP8L WebP containers must contain only the single bitstream chunk.
        return None;
      }
      let (canvas_w, canvas_h) = canvas_dims?;
      match fourcc {
        b"VP8 " => {
          let (w, h) = parse_vp8_keyframe_dims(payload)?;
          if w > canvas_w || h > canvas_h {
            return None;
          }
          has_image_chunk = true;
        }
        b"VP8L" => {
          let (w, h) = parse_vp8l_dims(payload)?;
          if w > canvas_w || h > canvas_h {
            return None;
          }
          has_image_chunk = true;
        }
        b"ANIM" => {
          if chunk_size < 6 {
            return None;
          }
          has_anim = true;
        }
        b"ANMF" => {
          if chunk_size < 16 {
            return None;
          }
          let frame_w = 1 + (u32::from(payload[6]) | (u32::from(payload[7]) << 8) | (u32::from(payload[8]) << 16));
          let frame_h = 1 + (u32::from(payload[9]) | (u32::from(payload[10]) << 8) | (u32::from(payload[11]) << 16));
          if frame_w > canvas_w || frame_h > canvas_h {
            return None;
          }
          // Validate nested bitstream chunks inside the animation frame payload.
          let mut fpos = 16usize;
          let mut frame_has_bitstream = false;
          while fpos < payload.len() {
            if payload.len() - fpos < 8 {
              return None;
            }
            let ffourcc = &payload[fpos..fpos + 4];
            let fsize = u32::from_le_bytes([
              payload[fpos + 4],
              payload[fpos + 5],
              payload[fpos + 6],
              payload[fpos + 7],
            ]) as usize;
            let fstart = fpos + 8;
            let fend = fstart.checked_add(fsize)?;
            if fend > payload.len() {
              return None;
            }
            let fdata = &payload[fstart..fend];
            match ffourcc {
              b"VP8 " => {
                let (w, h) = parse_vp8_keyframe_dims(fdata)?;
                if w > canvas_w || h > canvas_h {
                  return None;
                }
                frame_has_bitstream = true;
              }
              b"VP8L" => {
                let (w, h) = parse_vp8l_dims(fdata)?;
                if w > canvas_w || h > canvas_h {
                  return None;
                }
                frame_has_bitstream = true;
              }
              _ => {}
            }
            fpos = fend.checked_add(fsize & 1)?;
            if fpos > payload.len() && fpos != payload.len() + 1 {
              return None;
            }
          }
          if !frame_has_bitstream {
            return None;
          }
          has_anmf = true;
        }
        _ => {}
      }
    }

    chunks_seen += 1;
    let next_pos = payload_end.checked_add(chunk_size & 1)?;
    if next_pos > riff_end {
      // Allow the final odd-sized chunk's pad byte to sit at `riff_end` if present.
      if next_pos == riff_end + 1 && next_pos <= bytes.len() {
        pos = riff_end;
      } else {
        return None;
      }
    } else {
      pos = next_pos;
    }
  }

  let (w, h) = canvas_dims?;
  if !has_image_chunk && !(has_anim && has_anmf) {
    return None;
  }
  Some((w, h))
}

/// Validates RIFF/WEBP magic, bitstream header (`VP8 `, `VP8L`, `VP8X`), and bounded dimensions (`<= 4096x4096`).
pub fn is_valid_webp(bytes: &[u8]) -> bool {
  webp_dimensions(bytes).is_some_and(|(w, h)| {
    (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&w) && (1..=MAX_PREVIEW_WEBP_DIMENSION).contains(&h)
  })
}

/// Validates that a preview archive entry path stays strictly under `previews/*.webp` with no traversal.
pub fn is_safe_preview_webp_path(path: &str) -> bool {
  if path.is_empty()
    || path.len() > 256
    || path.contains('\\')
    || path.contains(':')
    || !path.starts_with("previews/")
    || !path.ends_with(".webp")
  {
    return false;
  }
  let mut segments = path.split('/');
  let Some("previews") = segments.next() else {
    return false;
  };
  let Some(file) = segments.next() else {
    return false;
  };
  if segments.next().is_some() || file.len() <= 5 {
    return false;
  }
  let stem = &file[..file.len() - 5];
  is_valid_slug(stem)
}

/// Derives the deterministic blob storage key for a presentation layout preview from its stored cover key.
pub fn presentation_layout_preview_blob_key(cover_preview_blob_id: &str, layout_id: &str) -> Option<String> {
  if !is_valid_slug(layout_id) {
    return None;
  }
  let prefix = cover_preview_blob_id.strip_suffix("/cover.webp")?;
  Some(format!("{prefix}/layouts/{layout_id}.webp"))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct LocalizedContent {
  pub path: String,
  pub sha256: String,
  pub title: String,
  pub description: Option<String>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "kebab-case")]
pub enum TitlePolicy {
  Template,
  TemplateDate,
  Date,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum TemplatePurpose {
  Template,
  Guide,
}

/// Input format detected while parsing an uploaded template bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum TemplateInputFormat {
  /// `manifest.json` + `content.template.zip`
  TemplateBundle,
  /// `manifest.json` + `layouts.template.zip` + `previews/*.webp` (+ optional `master.potx`)
  PresentationTemplateBundle,
  /// `manifest.json` + `templates/*.mmd|*.bpmn` (+ optional `previews/*.svg`)
  DiagramTemplateBundle,
  /// `manifest.json` + legacy `content.affine.zip`
  LegacyTemplateBundle,
  /// Raw workspace export ZIP
  RawWorkspaceZip,
  /// Raw upstream snapshot ZIP
  UpstreamSnapshotZip,
}

impl TemplateInputFormat {
  pub fn as_str(self) -> &'static str {
    match self {
      Self::TemplateBundle => "myoxus_bundle",
      Self::PresentationTemplateBundle => "presentation_template_bundle",
      Self::DiagramTemplateBundle => "diagram_template_bundle",
      Self::LegacyTemplateBundle => "legacy_myoxus_bundle",
      Self::RawWorkspaceZip => "raw_workspace_zip",
      Self::UpstreamSnapshotZip => "upstream_snapshot_zip",
    }
  }
}

/// Backwards-compatible alias for the detected bundle format.
pub type BundleFormat = TemplateInputFormat;

/// Normalized bundle payload extracted after format detection.
#[derive(Debug, Clone)]
pub struct TemplateNormalizationResult {
  /// Parsed manifest metadata after normalization.
  pub manifest: Manifest,
  /// Raw bytes of `content.template.zip`, `layouts.template.zip`, or raw workspace export payload.
  pub content_bytes: Vec<u8>,
  /// Locale-keyed payload bytes; every declared checksum is verified before use.
  pub localized_contents: BTreeMap<String, Vec<u8>>,
  /// Raw bytes of `preview.svg` or `previews/cover.webp` (if present in the bundle).
  pub preview_bytes: Option<Vec<u8>>,
  /// Raw bytes of each declared `previews/<layout-id>.webp` keyed by layout ID.
  pub layout_previews: BTreeMap<String, Vec<u8>>,
  /// Optional raw bytes of `master.potx` for presentation bundles.
  pub master_potx_bytes: Option<Vec<u8>>,
  /// Raw UTF-8 source bytes for each diagram template entry keyed by entry ID.
  pub diagram_sources: BTreeMap<String, Vec<u8>>,
  /// Optional raw SVG preview bytes for each diagram template entry keyed by entry ID.
  pub diagram_previews: BTreeMap<String, Vec<u8>>,
  /// Detected input format.
  pub format: TemplateInputFormat,
  /// Ignored archive entries such as macOS metadata noise.
  pub ignored_entries: Vec<String>,
  /// Timing breakdown for the normalization pipeline.
  pub timings: TemplateNormalizationTimings,
}

/// Timings captured while normalizing a bundle after detection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct TemplateNormalizationTimings {
  /// Time spent unpacking manifest, content, and preview bytes.
  pub unpack: Duration,
  /// Time spent normalizing the final parsed bundle.
  pub normalize: Duration,
}

/// A fully parsed template bundle ready for import.
#[derive(Debug)]
pub struct ParsedBundle {
  /// Parsed manifest metadata.
  pub manifest: Manifest,
  /// Raw bytes of `content.template.zip` or `layouts.template.zip`.
  pub content_bytes: Vec<u8>,
  /// Locale-keyed payload bytes; every declared checksum is verified before use.
  pub localized_contents: BTreeMap<String, Vec<u8>>,
  /// Raw bytes of `preview.svg` or `previews/cover.webp` (if present in the bundle).
  pub preview_bytes: Option<Vec<u8>>,
  /// Raw bytes of each declared `previews/<layout-id>.webp` keyed by layout ID.
  pub layout_previews: BTreeMap<String, Vec<u8>>,
  /// Optional raw bytes of `master.potx` for presentation bundles.
  pub master_potx_bytes: Option<Vec<u8>>,
  /// Raw UTF-8 source bytes for each diagram template entry keyed by entry ID.
  pub diagram_sources: BTreeMap<String, Vec<u8>>,
  /// Optional raw SVG preview bytes for each diagram template entry keyed by entry ID.
  pub diagram_previews: BTreeMap<String, Vec<u8>>,
  /// Detected bundle format.
  pub format: TemplateInputFormat,
  /// Ignored archive entries such as macOS metadata noise.
  pub ignored_entries: Vec<String>,
  /// SHA-256 hex digest of the entire bundle.
  pub bundle_checksum: String,
  /// SHA-256 hex digest of `content.template.zip` (or `layouts.template.zip`).
  pub content_checksum: String,
  /// Timing breakdown for the parse pipeline.
  pub parse_timings: ParseTimings,
}

impl Manifest {
  /// Resolve once at provisioning; callers persist this key on the source.
  pub fn select_locale(&self, requested: &str) -> String {
    let normalize = |value: &str| value.trim().replace('_', "-").to_ascii_lowercase();
    let requested = normalize(requested);
    let base = requested.split('-').next().unwrap_or_default();
    for candidate in [&requested[..], base] {
      if let Some(locale) = self
        .localized_contents
        .keys()
        .find(|locale| normalize(locale) == candidate)
      {
        return locale.clone();
      }
      if self
        .locale
        .as_deref()
        .is_some_and(|locale| normalize(locale) == candidate)
      {
        return self.locale.clone().expect("matched default locale");
      }
    }
    self.locale.clone().unwrap_or(requested)
  }
}

impl ParsedBundle {
  /// Resolve once at provisioning; callers persist this key on the source.
  pub fn select_locale(&self, requested: &str) -> String {
    self.manifest.select_locale(requested)
  }

  pub fn content_for_locale(&self, locale: &str) -> &[u8] {
    self
      .localized_contents
      .get(locale)
      .map(Vec::as_slice)
      .unwrap_or(&self.content_bytes)
  }
}

/// Timings captured while parsing a bundle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ParseTimings {
  /// Time spent detecting and validating the archive format.
  pub detect: Duration,
  /// Time spent unpacking manifest, content, and preview bytes.
  pub unpack: Duration,
  /// Time spent normalizing the final parsed bundle.
  pub normalize: Duration,
}

/// Result of the format-detection stage before normalization.
#[derive(Debug, Clone)]
pub struct TemplateFormatDetectionResult {
  /// Detected input format.
  pub format: TemplateInputFormat,
  /// Bundle entry names collected during archive inspection.
  pub entry_names: Vec<String>,
  /// Ignored archive entries such as macOS metadata noise.
  pub ignored_entries: Vec<String>,
  /// SHA-256 hex digest of the entire bundle.
  pub bundle_checksum: String,
  /// Time spent detecting and validating the archive format.
  pub detect_duration: Duration,
}

/// Security limits used while validating uploaded template bundle ZIPs.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemplateBundleZipLimits {
  /// Maximum number of archive entries accepted.
  pub max_entries: usize,
  /// Maximum uncompressed size of a single entry.
  pub max_single_file_size: u64,
  /// Maximum combined uncompressed size of the entire archive.
  pub max_total_uncompressed_size: u64,
  /// Maximum allowed uncompressed-to-compressed ratio for a single entry.
  pub max_compression_ratio: f64,
  /// Maximum archive entry path length in bytes.
  pub max_path_length: usize,
}

impl Default for TemplateBundleZipLimits {
  fn default() -> Self {
    Self {
      max_entries: DEFAULT_MAX_ZIP_ENTRIES,
      max_single_file_size: DEFAULT_MAX_ZIP_SINGLE_FILE_SIZE,
      max_total_uncompressed_size: DEFAULT_MAX_ZIP_TOTAL_UNCOMPRESSED_SIZE,
      max_compression_ratio: DEFAULT_MAX_ZIP_COMPRESSION_RATIO,
      max_path_length: DEFAULT_MAX_ZIP_PATH_LENGTH,
    }
  }
}

impl From<TemplateBundleZipLimits> for ArchiveLimits {
  fn from(value: TemplateBundleZipLimits) -> Self {
    Self {
      max_entries: value.max_entries,
      max_entry_bytes: value.max_single_file_size,
      max_expanded_bytes: value.max_total_uncompressed_size,
      max_compression_ratio: value.max_compression_ratio.floor() as u64,
      max_path_bytes: value.max_path_length,
    }
  }
}

/// A wrapper and its native document/payload ZIPs share one cumulative budget.
/// Counting each ZIP independently would admit an unbounded collection of valid
/// children. Call once for each actual archive layer, never for ordinary files.
pub struct NestedArchiveBudget {
  limits: TemplateBundleZipLimits,
  expanded: u64,
  max_expanded_bytes: u64,
  entries: usize,
}
impl NestedArchiveBudget {
  pub fn new(limits: TemplateBundleZipLimits) -> Self {
    Self::with_aggregate_limit(limits, limits.max_total_uncompressed_size)
  }

  /// A source set may contain multiple pinned versions. Its cumulative bound
  /// is separate from the unchanged limits inspected for each individual ZIP.
  pub fn with_aggregate_limit(limits: TemplateBundleZipLimits, max_expanded_bytes: u64) -> Self {
    Self {
      limits,
      expanded: 0,
      max_expanded_bytes,
      entries: 0,
    }
  }

  pub fn account(&mut self, bytes: &[u8]) -> Result<ArchiveIndex, AuthError> {
    self.open(bytes).map(|(_, index)| index)
  }

  pub fn open<'a>(&mut self, bytes: &'a [u8]) -> Result<OpenedBundleArchive<'a>, AuthError> {
    let (archive, index) =
      open_inspected_zip(bytes, self.limits.into()).map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    self.expanded = self
      .expanded
      .checked_add(index.expanded_bytes)
      .ok_or_else(|| AuthError::InvalidInput("expanded size overflow".into()))?;
    self.entries = self
      .entries
      .checked_add(index.entries.len())
      .ok_or_else(|| AuthError::InvalidInput("entry count overflow".into()))?;
    if self.expanded > self.max_expanded_bytes || self.entries > self.limits.max_entries {
      return Err(AuthError::InvalidInput(
        "aggregate nested archive limit exceeded".into(),
      ));
    }
    Ok((archive, index))
  }
}

// ─── Bundle Parsing ──────────────────────────────────────────────────────────

/// Sanitize a filename into a valid slug (lowercase alphanumeric + hyphens).
fn sanitize_slug(name: &str) -> String {
  let stem = name
    .trim_end_matches(".zip")
    .trim_end_matches(".template")
    .trim_end_matches(".affine");
  let slug: String = stem
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() {
        c.to_ascii_lowercase()
      } else {
        '-'
      }
    })
    .collect();
  // Collapse consecutive hyphens, trim leading/trailing hyphens
  let mut result = String::with_capacity(slug.len());
  let mut prev_hyphen = true; // treat start as hyphen to skip leading
  for ch in slug.chars() {
    if ch == '-' {
      if !prev_hyphen {
        result.push('-');
      }
      prev_hyphen = true;
    } else {
      result.push(ch);
      prev_hyphen = false;
    }
  }
  // Trim trailing hyphen
  while result.ends_with('-') {
    result.pop();
  }
  if result.is_empty() {
    "imported-template".to_string()
  } else {
    result
  }
}

/// Parse a template bundle from raw ZIP bytes.
///
/// Supports four bundle formats:
/// 1. ZIP with `manifest.json` + `content.template.zip` (canonical format)
/// 2. ZIP with `manifest.json` + legacy `content.affine.zip`
/// 3. ZIP with `content.template.zip` only (auto-generates manifest)
/// 4. ZIP that IS a raw workspace/snapshot export
///
/// Optionally extracts `preview.svg`.
/// Returns an error if the ZIP is malformed or no usable content is found.
pub fn parse_bundle(data: &[u8]) -> Result<ParsedBundle, AuthError> {
  parse_bundle_with_filename_and_limits(data, "import", TemplateBundleZipLimits::default())
}

/// Parse a template bundle, using the provided filename hint for auto-manifest generation.
pub fn parse_bundle_with_filename(data: &[u8], filename: &str) -> Result<ParsedBundle, AuthError> {
  parse_bundle_with_filename_and_limits(data, filename, TemplateBundleZipLimits::default())
}

/// Parse a template bundle with explicit ZIP security limits.
pub fn parse_bundle_with_limits(data: &[u8], limits: TemplateBundleZipLimits) -> Result<ParsedBundle, AuthError> {
  parse_bundle_with_filename_and_limits(data, "import", limits)
}

/// Parse a template bundle, using the provided filename hint and ZIP security limits.
pub fn parse_bundle_with_filename_and_limits(
  data: &[u8],
  filename: &str,
  limits: TemplateBundleZipLimits,
) -> Result<ParsedBundle, AuthError> {
  let (mut archive, detected) = open_template_input(data, limits)?;
  let TemplateFormatDetectionResult {
    format,
    entry_names,
    ignored_entries,
    bundle_checksum,
    detect_duration,
  } = detected;

  let normalized = normalize_template_input_from_archive(
    data,
    filename,
    &mut archive,
    &entry_names,
    format,
    ignored_entries,
    limits,
  )?;

  // Compute content checksum
  let mut content_hasher = Sha256::new();
  content_hasher.update(&normalized.content_bytes);
  let content_checksum = hex::encode(content_hasher.finalize());

  debug!(
    format = format.as_str(),
    template_id = %normalized.manifest.template_id,
    version = %normalized.manifest.version,
    content_size = normalized.content_bytes.len(),
    has_preview = normalized.preview_bytes.is_some(),
    ignored_entry_count = normalized.ignored_entries.len(),
    "template bundle parsed successfully"
  );

  Ok(ParsedBundle {
    manifest: normalized.manifest,
    content_bytes: normalized.content_bytes,
    localized_contents: normalized.localized_contents,
    preview_bytes: normalized.preview_bytes,
    layout_previews: normalized.layout_previews,
    master_potx_bytes: normalized.master_potx_bytes,
    diagram_sources: normalized.diagram_sources,
    diagram_previews: normalized.diagram_previews,
    format: normalized.format,
    ignored_entries: normalized.ignored_entries,
    bundle_checksum,
    content_checksum,
    parse_timings: ParseTimings {
      detect: detect_duration,
      unpack: normalized.timings.unpack,
      normalize: normalized.timings.normalize,
    },
  })
}

/// Detect the input format of an uploaded template bundle with ZIP limits.
pub fn detect_template_format_with_limits(
  data: &[u8],
  limits: TemplateBundleZipLimits,
) -> Result<TemplateFormatDetectionResult, AuthError> {
  open_template_input(data, limits).map(|(_, detection)| detection)
}

type OpenedBundleArchive<'a> = (ZipArchive<Cursor<&'a [u8]>>, ArchiveIndex);
type OpenedTemplateInput<'a> = (ZipArchive<Cursor<&'a [u8]>>, TemplateFormatDetectionResult);

fn open_template_input(data: &[u8], limits: TemplateBundleZipLimits) -> Result<OpenedTemplateInput<'_>, AuthError> {
  if looks_like_template_json(data) {
    warn!(
      error_code = "UNSUPPORTED_TEMPLATE_JSON",
      "rejecting unsupported upstream template JSON input"
    );
    return Err(template_input_error(
      "UNSUPPORTED_TEMPLATE_JSON",
      "upstream template JSON input is not supported; upload the ZIP bundle instead",
    ));
  }

  let detect_started = Instant::now();
  let archive_limits = ArchiveLimits::from(limits);
  let (mut archive, archive_index) =
    open_inspected_zip(data, archive_limits).map_err(|error| AuthError::InvalidInput(error.to_string()))?;
  let entry_names = archive_index.entry_names();
  let ignored_entries = archive_index.ignored_entry_names();
  if !ignored_entries.is_empty() {
    debug!(
      ignored_entry_count = ignored_entries.len(),
      ignored_entries = ?ignored_entries,
      "ignoring noisy template bundle entries"
    );
  }

  // Content-first detection: when `manifest.json` is present without document or presentation
  // archives, inspect the parsed manifest envelope before falling back to path heuristics.
  let manifest_present = entry_names.iter().any(|entry| entry == MANIFEST_ENTRY);
  let has_doc_or_pres_payload = entry_names.iter().any(|entry| {
    entry == CANONICAL_CONTENT_ENTRY || entry == LEGACY_CONTENT_ENTRY || entry == PRESENTATION_LAYOUTS_ENTRY
  });
  let format = if manifest_present && !has_doc_or_pres_payload {
    let mut peek_extracted = 0u64;
    if let Some(manifest_bytes) = extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut peek_extracted)? {
      match serde_json::from_slice::<Manifest>(&manifest_bytes) {
        Ok(manifest) if manifest.kind.as_deref() == Some("diagram") && manifest.diagram.is_some() => {
          TemplateInputFormat::DiagramTemplateBundle
        }
        Ok(manifest) if manifest.kind.as_deref() == Some("diagram") => {
          return Err(template_input_error(
            "MISSING_DIAGRAM_METADATA",
            "diagram template bundle manifest is missing diagram metadata",
          ));
        }
        Err(_) => {
          return Err(template_input_error(
            "MANIFEST_INVALID",
            "supplied manifest.json is malformed",
          ));
        }
        Ok(_) => detect_template_input_format(&entry_names)?,
      }
    } else {
      detect_template_input_format(&entry_names)?
    }
  } else {
    detect_template_input_format(&entry_names)?
  };
  if format == TemplateInputFormat::UpstreamSnapshotZip {
    validate_snapshot_archive(data, archive_limits).map_err(|error| AuthError::InvalidInput(error.to_string()))?;
  }
  let detect_duration = detect_started.elapsed();

  // Compute bundle-level checksum.
  let mut bundle_hasher = Sha256::new();
  bundle_hasher.update(data);
  let bundle_checksum = hex::encode(bundle_hasher.finalize());

  Ok((
    archive,
    TemplateFormatDetectionResult {
      format,
      entry_names,
      ignored_entries,
      bundle_checksum,
      detect_duration,
    },
  ))
}

fn open_zip_archive(data: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, AuthError> {
  let cursor = Cursor::new(data);
  ZipArchive::new(cursor).map_err(|e| {
    warn!(error = %e, "template bundle is not a valid ZIP archive");
    AuthError::InvalidInput(format!("invalid ZIP archive: {e}"))
  })
}

fn template_input_error(code: &str, message: impl Into<String>) -> AuthError {
  AuthError::InvalidInput(format!("{code}: {}", message.into()))
}

fn looks_like_template_json(data: &[u8]) -> bool {
  let text = match std::str::from_utf8(data) {
    Ok(text) => text,
    Err(_) => return false,
  };

  let trimmed = text.trim_start_matches('\u{feff}').trim_start();
  if !matches!(trimmed.as_bytes().first(), Some(b'{')) {
    return false;
  }

  let value: serde_json::Value = match serde_json::from_str(trimmed) {
    Ok(value) => value,
    Err(_) => return false,
  };

  let Some(object) = value.as_object() else {
    return false;
  };

  object.contains_key("name") && object.contains_key("type") && object.contains_key("content")
}

/// Extract an optional file from the ZIP archive under strict per-entry and cumulative uncompressed byte caps.
///
/// Guards against ZIP entries with forged central-directory sizes by bounding actual `Read` bytes via `.take()`
/// and verifying exact agreement with `file.size()`.
fn extract_file_bounded(
  archive: &mut ZipArchive<Cursor<&[u8]>>,
  name: &str,
  limits: TemplateBundleZipLimits,
  total_extracted: &mut u64,
) -> Result<Option<Vec<u8>>, AuthError> {
  let file = match archive.by_name(name) {
    Ok(file) => file,
    Err(zip::result::ZipError::FileNotFound) => return Ok(None),
    Err(err) => {
      return Err(template_input_error(
        "ZIP_ENTRY_INVALID",
        format!("failed to open archive entry '{name}': {err}"),
      ));
    }
  };
  let declared_size = file.size();
  if declared_size > limits.max_single_file_size {
    return Err(template_input_error(
      "ZIP_ENTRY_TOO_LARGE",
      format!("archive entry '{name}' exceeds single-file uncompressed limit"),
    ));
  }
  let remaining_total = limits
    .max_total_uncompressed_size
    .checked_sub(*total_extracted)
    .ok_or_else(|| template_input_error("ZIP_TOTAL_TOO_LARGE", "archive uncompressed size budget exceeded"))?;
  let read_cap = limits.max_single_file_size.min(remaining_total);
  if declared_size > read_cap {
    return Err(template_input_error(
      "ZIP_TOTAL_TOO_LARGE",
      format!("archive entry '{name}' exceeds cumulative uncompressed limit"),
    ));
  }

  let initial_cap = usize::try_from(declared_size.min(1024 * 1024)).unwrap_or(0);
  let mut buf = Vec::with_capacity(initial_cap);
  file
    .take(read_cap.saturating_add(1))
    .read_to_end(&mut buf)
    .map_err(|err| {
      template_input_error(
        "ZIP_ENTRY_INVALID",
        format!("failed to read archive entry '{name}': {err}"),
      )
    })?;
  let actual_len = buf.len() as u64;
  if actual_len > read_cap || actual_len != declared_size {
    return Err(template_input_error(
      "ZIP_ENTRY_SIZE_MISMATCH",
      format!("archive entry '{name}' uncompressed length violated declared size or limit"),
    ));
  }
  *total_extracted = total_extracted
    .checked_add(actual_len)
    .ok_or_else(|| template_input_error("ZIP_TOTAL_TOO_LARGE", "archive uncompressed size overflow"))?;
  Ok(Some(buf))
}

/// Extracts only `manifest.json` and `layouts.template.zip` from a presentation bundle without inflating
/// `master.potx` or WebP previews.
pub fn extract_presentation_layouts_payload_from_bundle(
  data: &[u8],
  limits: TemplateBundleZipLimits,
) -> Result<(Manifest, Vec<u8>), AuthError> {
  let (mut archive, detected) = open_template_input(data, limits)?;
  if detected.format != TemplateInputFormat::PresentationTemplateBundle {
    return Err(template_input_error(
      "INVALID_PRESENTATION_KIND",
      "bundle is not a presentation template bundle",
    ));
  }
  let mut total_extracted = 0u64;
  let manifest_bytes =
    extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)?.ok_or_else(|| {
      template_input_error(
        "MANIFEST_MISSING",
        "presentation template bundle requires manifest.json",
      )
    })?;
  let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
    .map_err(|_| template_input_error("MANIFEST_INVALID", "supplied manifest.json is malformed"))?;
  if manifest.kind.as_deref() != Some("presentation") || manifest.presentation.is_none() {
    return Err(template_input_error(
      "INVALID_PRESENTATION_KIND",
      "presentation template bundle manifest must declare kind \"presentation\" and presentation metadata",
    ));
  }
  let layouts_bytes = extract_file_bounded(&mut archive, PRESENTATION_LAYOUTS_ENTRY, limits, &mut total_extracted)?
    .ok_or_else(|| {
      template_input_error(
        "MISSING_LAYOUTS_ARCHIVE",
        format!("failed to extract {PRESENTATION_LAYOUTS_ENTRY} from presentation bundle"),
      )
    })?;
  Ok((manifest, layouts_bytes))
}

/// Extracts a single cover or layout preview image from a stored template bundle without inflating
/// unrelated entries such as `layouts.template.zip` or `master.potx`.
pub fn extract_bundle_preview_entry(
  data: &[u8],
  layout_id: Option<&str>,
  limits: TemplateBundleZipLimits,
) -> Result<Option<Vec<u8>>, AuthError> {
  let (mut archive, detected) = open_template_input(data, limits)?;
  let mut total_extracted = 0u64;
  if let Some(lid) = layout_id {
    if detected.format != TemplateInputFormat::PresentationTemplateBundle {
      return Ok(None);
    }
    let Some(manifest_bytes) = extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)? else {
      return Ok(None);
    };
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
      .map_err(|_| template_input_error("MANIFEST_INVALID", "supplied manifest.json is malformed"))?;
    let Some(pres) = manifest.presentation.as_ref() else {
      return Ok(None);
    };
    let Some(layout) = pres.layouts.iter().find(|entry| entry.id == lid) else {
      return Ok(None);
    };
    let preview_path = layout.preview_path.trim();
    if !is_safe_preview_webp_path(preview_path) {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid layout preview path '{preview_path}'"),
      ));
    }
    return extract_file_bounded(&mut archive, preview_path, limits, &mut total_extracted);
  }
  if detected.format == TemplateInputFormat::PresentationTemplateBundle {
    let manifest_bytes = extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)?;
    let cover_path = manifest_bytes
      .as_deref()
      .and_then(|bytes| serde_json::from_slice::<Manifest>(bytes).ok())
      .and_then(|manifest| manifest.presentation)
      .map(|pres| pres.cover_preview_path().to_string())
      .unwrap_or_else(|| PRESENTATION_COVER_PREVIEW_ENTRY.to_string());
    if !is_safe_preview_webp_path(&cover_path) {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid cover preview path '{cover_path}'"),
      ));
    }
    return extract_file_bounded(&mut archive, &cover_path, limits, &mut total_extracted);
  }
  if detected.format == TemplateInputFormat::DiagramTemplateBundle {
    let manifest_bytes = extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)?;
    let cover_path = manifest_bytes
      .as_deref()
      .and_then(|bytes| serde_json::from_slice::<Manifest>(bytes).ok())
      .and_then(|manifest| manifest.preview_path)
      .unwrap_or_else(|| DIAGRAM_COVER_PREVIEW_ENTRY.to_string());
    if !is_safe_diagram_preview_svg_path(&cover_path) {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid diagram cover preview path '{cover_path}'"),
      ));
    }
    return extract_file_bounded(&mut archive, &cover_path, limits, &mut total_extracted);
  }
  extract_file_bounded(&mut archive, PREVIEW_ENTRY, limits, &mut total_extracted)
}

/// Extracted diagram template source or optional SVG preview read selectively from a stored canonical bundle.
#[derive(Debug, Clone)]
pub struct ExtractedDiagramAsset {
  pub format: DiagramTemplateFormat,
  pub bytes: Vec<u8>,
  pub sha256: String,
  pub filename: String,
}

/// Extracts only `manifest.json` and one requested diagram source (`.mmd`/`.bpmn`) or optional preview
/// (`previews/<id>.svg`) from a stored diagram template bundle without inflating sibling templates.
pub fn extract_diagram_entry_from_bundle(
  data: &[u8],
  template_id: &str,
  preview: bool,
  limits: TemplateBundleZipLimits,
) -> Result<Option<ExtractedDiagramAsset>, AuthError> {
  if !is_valid_diagram_template_id(template_id) {
    return Err(template_input_error(
      "INVALID_TEMPLATE_ID",
      format!("invalid diagram template id '{template_id}'"),
    ));
  }
  let (mut archive, detected) = open_template_input(data, limits)?;
  if detected.format != TemplateInputFormat::DiagramTemplateBundle {
    return Err(template_input_error(
      "INVALID_DIAGRAM_KIND",
      "bundle is not a diagram template bundle",
    ));
  }
  let mut total_extracted = 0u64;
  let manifest_bytes = extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)?
    .ok_or_else(|| template_input_error("MANIFEST_MISSING", "diagram template bundle requires manifest.json"))?;
  let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
    .map_err(|_| template_input_error("MANIFEST_INVALID", "supplied manifest.json is malformed"))?;
  let diagram = manifest.diagram.as_ref().ok_or_else(|| {
    template_input_error(
      "MISSING_DIAGRAM_METADATA",
      "diagram template bundle manifest is missing diagram metadata",
    )
  })?;
  let Some(entry) = diagram.templates.iter().find(|entry| entry.id == template_id) else {
    return Ok(None);
  };
  if preview {
    let Some(preview_path) = entry.preview_path.as_deref() else {
      return Ok(None);
    };
    if !is_safe_diagram_preview_svg_path(preview_path)
      || is_reserved_diagram_cover_preview_path(&manifest, preview_path)
    {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid diagram preview path '{preview_path}'"),
      ));
    }
    let Some(bytes) = extract_file_bounded(&mut archive, preview_path, limits, &mut total_extracted)? else {
      return Ok(None);
    };
    let actual_sha = hex::encode(Sha256::digest(&bytes));
    if entry.preview_sha256.as_deref() != Some(actual_sha.as_str()) {
      return Err(template_input_error(
        "CHECKSUM_MISMATCH",
        format!("diagram preview '{}' checksum mismatch", entry.id),
      ));
    }
    return Ok(Some(ExtractedDiagramAsset {
      format: diagram.format,
      bytes,
      sha256: actual_sha,
      filename: format!("{}.svg", entry.id),
    }));
  }

  if !is_safe_diagram_source_path(&entry.source_path, diagram.format) {
    return Err(template_input_error(
      "INVALID_SOURCE_PATH",
      format!("invalid diagram source path '{}'", entry.source_path),
    ));
  }
  let Some(bytes) = extract_file_bounded(&mut archive, &entry.source_path, limits, &mut total_extracted)? else {
    return Ok(None);
  };
  let actual_sha = hex::encode(Sha256::digest(&bytes));
  if actual_sha != entry.source_sha256 {
    return Err(template_input_error(
      "CHECKSUM_MISMATCH",
      format!("diagram source '{}' checksum mismatch", entry.id),
    ));
  }
  Ok(Some(ExtractedDiagramAsset {
    format: diagram.format,
    bytes,
    sha256: actual_sha,
    filename: format!("{}{}", entry.id, diagram.format.file_extension()),
  }))
}

/// Extracts and verifies only `master.potx` (plus `manifest.json` metadata/checksum) from a presentation bundle
/// without inflating `layouts.template.zip` or WebP previews.
pub fn extract_presentation_master_potx_entry(
  data: &[u8],
  limits: TemplateBundleZipLimits,
) -> Result<Option<Vec<u8>>, AuthError> {
  let (mut archive, detected) = open_template_input(data, limits)?;
  if detected.format != TemplateInputFormat::PresentationTemplateBundle {
    return Err(template_input_error(
      "INVALID_PRESENTATION_KIND",
      "template revision is not a presentation template bundle",
    ));
  }
  let mut total_extracted = 0u64;
  let manifest_bytes =
    extract_file_bounded(&mut archive, MANIFEST_ENTRY, limits, &mut total_extracted)?.ok_or_else(|| {
      template_input_error(
        "MANIFEST_MISSING",
        "presentation template bundle requires manifest.json",
      )
    })?;
  let manifest: Manifest = serde_json::from_slice(&manifest_bytes)
    .map_err(|_| template_input_error("MANIFEST_INVALID", "supplied manifest.json is malformed"))?;
  let pres_meta = manifest.presentation.as_ref().ok_or_else(|| {
    template_input_error(
      "MISSING_PRESENTATION_METADATA",
      "presentation template bundle manifest is missing presentation metadata",
    )
  })?;
  let master_bytes = extract_file_bounded(
    &mut archive,
    PRESENTATION_MASTER_POTX_ENTRY,
    limits,
    &mut total_extracted,
  )?;
  match (&master_bytes, pres_meta.master_potx_sha256.as_deref()) {
    (None, Some(_)) => Err(template_input_error(
      "MISSING_MASTER_POTX",
      "manifest declares masterPotxSha256 but master.potx is absent",
    )),
    (Some(bytes), declared_sha) => {
      if deckcraft_pptx::is_encrypted(bytes) || !deckcraft_pptx::sniff(bytes) {
        return Err(template_input_error(
          "INVALID_MASTER_POTX",
          "master.potx is not a valid PowerPoint OpenXML package",
        ));
      }
      let mut master_limits = ArchiveLimits::from(limits);
      master_limits.max_entries = master_limits.max_entries.max(4096);
      open_inspected_zip(bytes, master_limits)
        .map_err(|err| template_input_error("INVALID_MASTER_POTX", format!("master.potx ZIP rejected: {err}")))?;
      let actual_sha = hex::encode(Sha256::digest(bytes));
      if let Some(expected_sha) = declared_sha
        && actual_sha != expected_sha
      {
        return Err(template_input_error(
          "CHECKSUM_MISMATCH",
          "master.potx checksum does not match manifest masterPotxSha256",
        ));
      }
      Ok(master_bytes)
    }
    (None, None) => Ok(None),
  }
}

pub fn detect_template_input_format(entry_names: &[String]) -> Result<TemplateInputFormat, AuthError> {
  let manifest_present = entry_names.iter().any(|entry| entry == MANIFEST_ENTRY);
  let canonical_content_present = entry_names.iter().any(|entry| entry == CANONICAL_CONTENT_ENTRY);
  let legacy_content_present = entry_names.iter().any(|entry| entry == LEGACY_CONTENT_ENTRY);
  let presentation_layouts_present = entry_names.iter().any(|entry| entry == PRESENTATION_LAYOUTS_ENTRY);
  let diagram_templates_present = entry_names
    .iter()
    .any(|entry| entry.starts_with("templates/") && (entry.ends_with(".mmd") || entry.ends_with(".bpmn")));
  let has_snapshot_entries = entry_names.iter().any(|entry| {
    if is_ignored_archive_entry(entry) {
      return false;
    }

    let lower = entry.to_ascii_lowercase();
    myoxus_workspace_import::is_snapshot_json_path(&lower)
  });

  if presentation_layouts_present && !canonical_content_present && !legacy_content_present {
    if !manifest_present {
      return Err(template_input_error(
        "MANIFEST_MISSING",
        "presentation template bundle requires manifest.json",
      ));
    }
    return Ok(TemplateInputFormat::PresentationTemplateBundle);
  }

  if manifest_present && diagram_templates_present && !canonical_content_present && !legacy_content_present {
    return Ok(TemplateInputFormat::DiagramTemplateBundle);
  }

  if canonical_content_present {
    return Ok(TemplateInputFormat::TemplateBundle);
  }

  if legacy_content_present {
    warn!(entry = LEGACY_CONTENT_ENTRY, "accepting legacy template content entry");
    return Ok(TemplateInputFormat::LegacyTemplateBundle);
  }

  if detect_portable_archive_kind(entry_names) == PortableArchiveKind::SnapshotIncomplete && !has_snapshot_entries {
    return Err(template_input_error(
      "SNAPSHOT_ENTRY_MISSING",
      "snapshot-like ZIP is missing required '*.snapshot.json' entries",
    ));
  }

  let raw_format = match detect_portable_archive_kind(entry_names) {
    PortableArchiveKind::Snapshot => Some(TemplateInputFormat::UpstreamSnapshotZip),
    PortableArchiveKind::RawWorkspace => Some(TemplateInputFormat::RawWorkspaceZip),
    PortableArchiveKind::SnapshotIncomplete | PortableArchiveKind::Unknown => None,
  };
  if let Some(raw_format) = raw_format {
    debug!(
      format = raw_format.as_str(),
      "ZIP appears to be a raw workspace export, treating it as content"
    );
    return Ok(raw_format);
  }

  Err(AuthError::InvalidInput(
    "This ZIP doesn't contain a template manifest or AFFiNE content. \
                     Expected either manifest.json + content.template.zip, manifest.json + legacy content.affine.zip, or a raw workspace export ZIP."
      .to_string(),
  ))
}

/// Normalize a detected input format into the canonical import payload.
pub fn normalize_template_input(
  data: &[u8],
  filename: &str,
  entry_names: &[String],
  format: TemplateInputFormat,
  ignored_entries: Vec<String>,
) -> Result<TemplateNormalizationResult, AuthError> {
  let limits = TemplateBundleZipLimits::default();
  let mut archive = open_zip_archive(data)?;
  normalize_template_input_from_archive(
    data,
    filename,
    &mut archive,
    entry_names,
    format,
    ignored_entries,
    limits,
  )
}

fn normalize_template_input_from_archive(
  data: &[u8],
  filename: &str,
  archive: &mut ZipArchive<Cursor<&[u8]>>,
  entry_names: &[String],
  format: TemplateInputFormat,
  ignored_entries: Vec<String>,
  limits: TemplateBundleZipLimits,
) -> Result<TemplateNormalizationResult, AuthError> {
  let unpack_started = Instant::now();
  let mut total_extracted = 0u64;
  let manifest_present = entry_names.iter().any(|entry| entry == MANIFEST_ENTRY);
  let canonical_content_present = entry_names.iter().any(|entry| entry == CANONICAL_CONTENT_ENTRY);
  let legacy_content_present = entry_names.iter().any(|entry| entry == LEGACY_CONTENT_ENTRY);

  let manifest_parsed: Option<Manifest> = if manifest_present {
    let manifest_bytes = extract_file_bounded(archive, MANIFEST_ENTRY, limits, &mut total_extracted)?
      .ok_or_else(|| AuthError::InvalidInput("failed to extract manifest.json from ZIP archive".to_string()))?;
    Some(serde_json::from_slice(&manifest_bytes).map_err(|error| {
      warn!(%error, "failed to parse supplied manifest.json");
      template_input_error("MANIFEST_INVALID", "supplied manifest.json is malformed")
    })?)
  } else {
    None
  };

  if format == TemplateInputFormat::PresentationTemplateBundle {
    let manifest = manifest_parsed.ok_or_else(|| {
      template_input_error(
        "MANIFEST_MISSING",
        "presentation template bundle requires manifest.json",
      )
    })?;
    if manifest.kind.as_deref() != Some("presentation") {
      return Err(template_input_error(
        "INVALID_PRESENTATION_KIND",
        "presentation template bundle manifest must declare kind \"presentation\"",
      ));
    }
    let pres_meta = manifest.presentation.as_ref().ok_or_else(|| {
      template_input_error(
        "MISSING_PRESENTATION_METADATA",
        "presentation template bundle manifest is missing presentation metadata",
      )
    })?;
    if !manifest.localized_contents.is_empty() {
      return Err(template_input_error(
        "UNSUPPORTED_LOCALIZED_CONTENTS",
        "presentation template bundles do not support localized_contents archives",
      ));
    }
    let content_bytes = extract_file_bounded(archive, PRESENTATION_LAYOUTS_ENTRY, limits, &mut total_extracted)?
      .ok_or_else(|| {
        template_input_error(
          "MISSING_LAYOUTS_ARCHIVE",
          format!("failed to extract {PRESENTATION_LAYOUTS_ENTRY} from presentation bundle"),
        )
      })?;

    let cover_path = pres_meta.cover_preview_path();
    if !is_safe_preview_webp_path(cover_path) {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid cover preview path '{cover_path}'"),
      ));
    }
    let cover_bytes = extract_file_bounded(archive, cover_path, limits, &mut total_extracted)?.ok_or_else(|| {
      template_input_error(
        "MISSING_COVER_PREVIEW",
        format!("presentation bundle is missing declared cover preview '{cover_path}'"),
      )
    })?;
    if !is_valid_webp(&cover_bytes) {
      return Err(template_input_error(
        "INVALID_PREVIEW_MIME",
        format!("cover preview '{cover_path}' is not a valid WebP image"),
      ));
    }

    let mut allowed_entries = std::collections::HashSet::from([
      MANIFEST_ENTRY.to_string(),
      PRESENTATION_LAYOUTS_ENTRY.to_string(),
      cover_path.to_string(),
    ]);

    if pres_meta.layouts.is_empty() || pres_meta.layouts.len() > MAX_PRESENTATION_LAYOUTS {
      return Err(template_input_error(
        "INVALID_PRESENTATION_LAYOUTS",
        "presentation bundle must declare between 1 and 64 slide layouts",
      ));
    }

    let mut layout_previews = BTreeMap::new();
    let mut seen_layout_ids = std::collections::HashSet::new();
    for layout in &pres_meta.layouts {
      if !is_valid_slug(&layout.id) || !seen_layout_ids.insert(layout.id.as_str()) {
        return Err(template_input_error(
          "INVALID_LAYOUT_ID",
          format!("invalid or duplicate presentation layout id '{}'", layout.id),
        ));
      }
      if !is_safe_preview_webp_path(&layout.preview_path) {
        return Err(template_input_error(
          "INVALID_PREVIEW_PATH",
          format!("invalid layout preview path '{}'", layout.preview_path),
        ));
      }
      let preview_bytes = extract_file_bounded(archive, &layout.preview_path, limits, &mut total_extracted)?
        .ok_or_else(|| {
          template_input_error(
            "MISSING_LAYOUT_PREVIEW",
            format!(
              "presentation bundle is missing layout preview '{}'",
              layout.preview_path
            ),
          )
        })?;
      if !is_valid_webp(&preview_bytes) {
        return Err(template_input_error(
          "INVALID_PREVIEW_MIME",
          format!("layout preview '{}' is not a valid WebP image", layout.preview_path),
        ));
      }
      allowed_entries.insert(layout.preview_path.clone());
      layout_previews.insert(layout.id.clone(), preview_bytes);
    }

    let master_potx_bytes =
      extract_file_bounded(archive, PRESENTATION_MASTER_POTX_ENTRY, limits, &mut total_extracted)?;
    match (&master_potx_bytes, pres_meta.master_potx_sha256.as_deref()) {
      (None, Some(_)) => {
        return Err(template_input_error(
          "MISSING_MASTER_POTX",
          "manifest declares masterPotxSha256 but master.potx is absent",
        ));
      }
      (Some(bytes), declared_sha) => {
        if deckcraft_pptx::is_encrypted(bytes) || !deckcraft_pptx::sniff(bytes) {
          return Err(template_input_error(
            "INVALID_MASTER_POTX",
            "master.potx is not a valid PowerPoint OpenXML package",
          ));
        }
        let mut master_limits = ArchiveLimits::from(limits);
        master_limits.max_entries = master_limits.max_entries.max(4096);
        open_inspected_zip(bytes, master_limits)
          .map_err(|err| template_input_error("INVALID_MASTER_POTX", format!("master.potx archive rejected: {err}")))?;
        let actual_sha = hex::encode(Sha256::digest(bytes));
        if let Some(expected_sha) = declared_sha
          && actual_sha != expected_sha
        {
          return Err(template_input_error(
            "CHECKSUM_MISMATCH",
            "master.potx checksum does not match manifest masterPotxSha256",
          ));
        }
        allowed_entries.insert(PRESENTATION_MASTER_POTX_ENTRY.to_string());
      }
      (None, None) => {}
    }

    let unpack_duration = unpack_started.elapsed();
    let normalize_started = Instant::now();

    let archive_names = archive
      .file_names()
      .collect::<Result<Vec<_>, _>>()
      .map_err(|_| template_input_error("ZIP_ENTRY_INVALID", "ZIP entry name cannot be decoded"))?;
    let directories: std::collections::HashSet<String> = archive_names
      .iter()
      .filter(|name| name.ends_with('/'))
      .map(|name| {
        std::path::Path::new(name.as_ref())
          .components()
          .filter_map(|part| {
            if let std::path::Component::Normal(segment) = part {
              Some(segment.to_string_lossy().into_owned())
            } else {
              None
            }
          })
          .collect::<Vec<_>>()
          .join("/")
      })
      .collect();
    if entry_names
      .iter()
      .any(|name| !directories.contains(name) && !is_ignored_archive_entry(name) && !allowed_entries.contains(name))
    {
      return Err(template_input_error(
        "UNDECLARED_CONTENT",
        "presentation bundle contains undeclared payloads",
      ));
    }

    let normalize_duration = normalize_started.elapsed();
    return Ok(TemplateNormalizationResult {
      manifest,
      content_bytes,
      localized_contents: BTreeMap::new(),
      preview_bytes: Some(cover_bytes),
      layout_previews,
      master_potx_bytes,
      diagram_sources: BTreeMap::new(),
      diagram_previews: BTreeMap::new(),
      format,
      ignored_entries,
      timings: TemplateNormalizationTimings {
        unpack: unpack_duration,
        normalize: normalize_duration,
      },
    });
  }

  if format == TemplateInputFormat::DiagramTemplateBundle {
    let manifest = manifest_parsed
      .ok_or_else(|| template_input_error("MANIFEST_MISSING", "diagram template bundle requires manifest.json"))?;
    if manifest.kind.as_deref() != Some("diagram") {
      return Err(template_input_error(
        "INVALID_DIAGRAM_KIND",
        "diagram template bundle manifest must declare kind \"diagram\"",
      ));
    }
    if manifest.presentation.is_some() {
      return Err(template_input_error(
        "INVALID_PRESENTATION_METADATA",
        "diagram template bundle must not declare presentation metadata",
      ));
    }
    if !manifest.localized_contents.is_empty() {
      return Err(template_input_error(
        "UNSUPPORTED_LOCALIZED_CONTENTS",
        "diagram template bundles do not support localized_contents archives",
      ));
    }
    let diagram_meta = manifest.diagram.as_ref().ok_or_else(|| {
      template_input_error(
        "MISSING_DIAGRAM_METADATA",
        "diagram template bundle manifest is missing diagram metadata",
      )
    })?;
    if diagram_meta.templates.is_empty() || diagram_meta.templates.len() > MAX_DIAGRAM_TEMPLATES_PER_BUNDLE {
      return Err(template_input_error(
        "INVALID_DIAGRAM_TEMPLATES",
        "diagram bundle must declare between 1 and 128 templates",
      ));
    }

    let mut allowed_entries = std::collections::HashSet::from([MANIFEST_ENTRY.to_string()]);
    let cover_bytes = if let Some(cover_path) = manifest.preview_path.as_deref() {
      if !is_safe_diagram_preview_svg_path(cover_path) {
        return Err(template_input_error(
          "INVALID_PREVIEW_PATH",
          format!("invalid diagram cover preview path '{cover_path}'"),
        ));
      }
      let bytes = extract_file_bounded(archive, cover_path, limits, &mut total_extracted)?.ok_or_else(|| {
        template_input_error(
          "MISSING_COVER_PREVIEW",
          format!("diagram bundle is missing declared cover preview '{cover_path}'"),
        )
      })?;
      validate_static_svg_preview(&bytes)?;
      allowed_entries.insert(cover_path.to_string());
      Some(bytes)
    } else if !diagram_meta
      .templates
      .iter()
      .any(|entry| entry.preview_path.as_deref() == Some(DIAGRAM_COVER_PREVIEW_ENTRY))
      && let Some(bytes) = extract_file_bounded(archive, DIAGRAM_COVER_PREVIEW_ENTRY, limits, &mut total_extracted)?
    {
      validate_static_svg_preview(&bytes)?;
      allowed_entries.insert(DIAGRAM_COVER_PREVIEW_ENTRY.to_string());
      Some(bytes)
    } else {
      None
    };

    let mut diagram_sources = BTreeMap::new();
    let mut diagram_previews = BTreeMap::new();
    let mut seen_ids = std::collections::HashSet::new();
    let mut seen_source_paths = std::collections::HashSet::new();
    for entry in &diagram_meta.templates {
      if !is_valid_diagram_template_id(&entry.id) || !seen_ids.insert(entry.id.as_str()) {
        return Err(template_input_error(
          "INVALID_DIAGRAM_TEMPLATE_ID",
          format!("invalid or duplicate diagram template id '{}'", entry.id),
        ));
      }
      match diagram_meta.format {
        DiagramTemplateFormat::Mermaid => {
          if !is_valid_mermaid_diagram_type(&entry.diagram_type) {
            return Err(template_input_error(
              "INVALID_DIAGRAM_TYPE",
              format!("unsupported Mermaid diagramType '{}'", entry.diagram_type),
            ));
          }
        }
        DiagramTemplateFormat::Bpmn => {
          if entry.diagram_type != "bpmn" {
            return Err(template_input_error(
              "INVALID_DIAGRAM_TYPE",
              format!(
                "BPMN diagram bundle entry '{}' must declare diagramType 'bpmn'",
                entry.id
              ),
            ));
          }
        }
      }
      if !is_safe_diagram_source_path(&entry.source_path, diagram_meta.format)
        || !seen_source_paths.insert(entry.source_path.as_str())
      {
        return Err(template_input_error(
          "INVALID_SOURCE_PATH",
          format!("invalid or duplicate diagram sourcePath '{}'", entry.source_path),
        ));
      }
      if !is_lower_sha256_hex(&entry.source_sha256) {
        return Err(template_input_error(
          "INVALID_CHECKSUM",
          format!(
            "diagram entry '{}' sourceSha256 must be a 64-char lowercase SHA-256 hex digest",
            entry.id
          ),
        ));
      }
      let source_bytes =
        extract_file_bounded(archive, &entry.source_path, limits, &mut total_extracted)?.ok_or_else(|| {
          template_input_error(
            "MISSING_DIAGRAM_SOURCE",
            format!("diagram bundle is missing source '{}'", entry.source_path),
          )
        })?;
      let actual_source_sha = hex::encode(Sha256::digest(&source_bytes));
      if actual_source_sha != entry.source_sha256 {
        return Err(template_input_error(
          "CHECKSUM_MISMATCH",
          format!(
            "diagram source '{}' checksum mismatch: manifest declares '{}', computed '{}'",
            entry.source_path, entry.source_sha256, actual_source_sha
          ),
        ));
      }
      match diagram_meta.format {
        DiagramTemplateFormat::Mermaid => validate_mermaid_source(&source_bytes, &entry.diagram_type)?,
        DiagramTemplateFormat::Bpmn => validate_bpmn_source(&source_bytes)?,
      }
      allowed_entries.insert(entry.source_path.clone());
      diagram_sources.insert(entry.id.clone(), source_bytes);

      match (entry.preview_path.as_deref(), entry.preview_sha256.as_deref()) {
        (Some(preview_path), Some(declared_preview_sha)) => {
          let is_cover_collision = is_reserved_diagram_cover_preview_path(&manifest, preview_path);
          if !is_safe_diagram_preview_svg_path(preview_path) || is_cover_collision {
            return Err(template_input_error(
              "INVALID_PREVIEW_PATH",
              if is_cover_collision {
                format!(
                  "diagram entry '{}' previewPath '{preview_path}' is reserved for the bundle cover preview",
                  entry.id
                )
              } else {
                format!("invalid diagram previewPath '{preview_path}'")
              },
            ));
          }
          if !is_lower_sha256_hex(declared_preview_sha) {
            return Err(template_input_error(
              "INVALID_CHECKSUM",
              format!(
                "diagram entry '{}' previewSha256 must be a 64-char lowercase SHA-256 hex digest",
                entry.id
              ),
            ));
          }
          let preview_bytes =
            extract_file_bounded(archive, preview_path, limits, &mut total_extracted)?.ok_or_else(|| {
              template_input_error(
                "MISSING_DIAGRAM_PREVIEW",
                format!("diagram bundle is missing preview '{preview_path}'"),
              )
            })?;
          let actual_preview_sha = hex::encode(Sha256::digest(&preview_bytes));
          if actual_preview_sha != declared_preview_sha {
            return Err(template_input_error(
              "CHECKSUM_MISMATCH",
              format!("diagram preview '{preview_path}' checksum mismatch"),
            ));
          }
          validate_static_svg_preview(&preview_bytes)?;
          allowed_entries.insert(preview_path.to_string());
          diagram_previews.insert(entry.id.clone(), preview_bytes);
        }
        (Some(_), None) | (None, Some(_)) => {
          return Err(template_input_error(
            "INVALID_PREVIEW_METADATA",
            format!(
              "diagram entry '{}' must set previewPath and previewSha256 together",
              entry.id
            ),
          ));
        }
        (None, None) => {}
      }
    }

    let unpack_duration = unpack_started.elapsed();
    let normalize_started = Instant::now();

    let archive_names = archive
      .file_names()
      .collect::<Result<Vec<_>, _>>()
      .map_err(|_| template_input_error("ZIP_ENTRY_INVALID", "ZIP entry name cannot be decoded"))?;
    let directories: std::collections::HashSet<String> = archive_names
      .iter()
      .filter(|name| name.ends_with('/'))
      .map(|name| {
        std::path::Path::new(name.as_ref())
          .components()
          .filter_map(|part| {
            if let std::path::Component::Normal(segment) = part {
              Some(segment.to_string_lossy().into_owned())
            } else {
              None
            }
          })
          .collect::<Vec<_>>()
          .join("/")
      })
      .collect();
    if entry_names
      .iter()
      .any(|name| !directories.contains(name) && !is_ignored_archive_entry(name) && !allowed_entries.contains(name))
    {
      return Err(template_input_error(
        "UNDECLARED_CONTENT",
        "diagram bundle contains undeclared payloads",
      ));
    }

    let content_bytes = canonical_diagram_payload_bytes(&manifest, cover_bytes.as_deref()).ok_or_else(|| {
      template_input_error(
        "MISSING_DIAGRAM_METADATA",
        "failed to compute canonical diagram payload",
      )
    })?;
    let normalize_duration = normalize_started.elapsed();
    return Ok(TemplateNormalizationResult {
      manifest,
      content_bytes,
      localized_contents: BTreeMap::new(),
      preview_bytes: cover_bytes,
      layout_previews: BTreeMap::new(),
      master_potx_bytes: None,
      diagram_sources,
      diagram_previews,
      format,
      ignored_entries,
      timings: TemplateNormalizationTimings {
        unpack: unpack_duration,
        normalize: normalize_duration,
      },
    });
  }

  let content_bytes = if canonical_content_present {
    extract_file_bounded(archive, CANONICAL_CONTENT_ENTRY, limits, &mut total_extracted)?
      .ok_or_else(|| AuthError::InvalidInput(format!("failed to extract {CANONICAL_CONTENT_ENTRY} from ZIP archive")))?
  } else if legacy_content_present {
    extract_file_bounded(archive, LEGACY_CONTENT_ENTRY, limits, &mut total_extracted)?
      .ok_or_else(|| AuthError::InvalidInput(format!("failed to extract {LEGACY_CONTENT_ENTRY} from ZIP archive")))?
  } else {
    data.to_vec()
  };

  let preview_bytes = extract_file_bounded(archive, PREVIEW_ENTRY, limits, &mut total_extracted)?;
  let unpack_duration = unpack_started.elapsed();

  let normalize_started = Instant::now();
  let manifest: Manifest = manifest_parsed.unwrap_or_else(|| {
    let title = filename.trim_end_matches(".zip").to_string();
    debug!(filename = %filename, "auto-generating manifest for bundle without manifest.json");
    Manifest {
      template_id: sanitize_slug(filename),
      version: "1.0.0".to_string(),
      title,
      description: Some("Auto-imported template".to_string()),
      category: None,
      tags: vec![],
      locale: None,
      kind: Some("page".to_string()),
      schema_version: None,
      min_server_version: None,
      checksum: None,
      preview_path: None,
      localized_contents: BTreeMap::new(),
      title_policy: None,
      purpose: None,
      localized_titles: BTreeMap::new(),
      localized_descriptions: BTreeMap::new(),
      locales: BTreeMap::new(),
      presentation: None,
      diagram: None,
    }
  });
  if manifest.kind.as_deref() == Some("presentation") {
    return Err(template_input_error(
      "INVALID_PRESENTATION_KIND",
      "presentation templates must use layouts.template.zip and previews/*.webp",
    ));
  }
  if manifest.kind.as_deref() == Some("diagram") {
    return Err(template_input_error(
      "INVALID_DIAGRAM_KIND",
      "diagram template bundles must use templates/*.mmd or templates/*.bpmn without document content archives",
    ));
  }
  let mut localized_contents = BTreeMap::new();
  let mut declared_paths = std::collections::HashSet::new();
  let mut declared_locales = std::collections::HashSet::new();
  for (locale, variant) in &manifest.localized_contents {
    if !declared_locales.insert(locale.replace('_', "-").to_ascii_lowercase())
      || locale.trim().is_empty()
      || !locale
        .chars()
        .all(|c| c.is_ascii_alphanumeric() || c == '-' || c == '_')
    {
      return Err(template_input_error(
        "LOCALE_INVALID",
        "invalid localized content locale",
      ));
    }
    let path = std::path::Path::new(&variant.path);
    if path.is_absolute()
      || variant.path.contains('\\')
      || path
        .components()
        .any(|part| !matches!(part, std::path::Component::Normal(_)))
      || [
        MANIFEST_ENTRY,
        CANONICAL_CONTENT_ENTRY,
        LEGACY_CONTENT_ENTRY,
        PREVIEW_ENTRY,
      ]
      .contains(&variant.path.as_str())
      || !declared_paths.insert(variant.path.clone())
      || variant.title.trim().is_empty()
    {
      return Err(template_input_error(
        "LOCALIZED_CONTENT_INVALID",
        "invalid or duplicate localized content path/title",
      ));
    }
    let bytes = extract_file_bounded(archive, &variant.path, limits, &mut total_extracted)?
      .ok_or_else(|| template_input_error("LOCALIZED_CONTENT_MISSING", "declared localized payload is missing"))?;
    if hex::encode(Sha256::digest(&bytes)) != variant.sha256 {
      return Err(template_input_error(
        "CHECKSUM_MISMATCH",
        "localized payload checksum does not match manifest",
      ));
    }
    if manifest.locale.as_deref().is_some_and(|default| {
      default
        .replace('_', "-")
        .eq_ignore_ascii_case(&locale.replace('_', "-"))
    }) && bytes != content_bytes
    {
      return Err(template_input_error(
        "DEFAULT_LOCALE_CONFLICT",
        "default language has conflicting payloads",
      ));
    }
    localized_contents.insert(locale.clone(), bytes);
  }
  // The shared archive index canonicalizes directory names without a trailing
  // slash. Keep their type here: a folder is not an undeclared payload file.
  let archive_names = archive
    .file_names()
    .collect::<Result<Vec<_>, _>>()
    .map_err(|_| template_input_error("ZIP_ENTRY_INVALID", "ZIP entry name cannot be decoded"))?;
  let directories: std::collections::HashSet<String> = archive_names
    .iter()
    .filter(|name| name.ends_with('/'))
    .map(|name| {
      std::path::Path::new(name.as_ref())
        .components()
        .filter_map(|part| {
          if let std::path::Component::Normal(segment) = part {
            Some(segment.to_string_lossy().into_owned())
          } else {
            None
          }
        })
        .collect::<Vec<_>>()
        .join("/")
    })
    .collect();
  if entry_names.iter().any(|name| {
    !directories.contains(name)
      && !is_ignored_archive_entry(name)
      && ![
        MANIFEST_ENTRY,
        CANONICAL_CONTENT_ENTRY,
        LEGACY_CONTENT_ENTRY,
        PREVIEW_ENTRY,
      ]
      .contains(&name.as_str())
      && !declared_paths.contains(name)
      && (!localized_contents.is_empty() || name.starts_with("localized/") || name.ends_with(".template.zip"))
  }) {
    return Err(template_input_error(
      "UNDECLARED_CONTENT",
      "bundle contains undeclared payloads",
    ));
  }
  let normalize_duration = normalize_started.elapsed();

  Ok(TemplateNormalizationResult {
    manifest,
    content_bytes,
    localized_contents,
    preview_bytes,
    layout_previews: BTreeMap::new(),
    master_potx_bytes: None,
    diagram_sources: BTreeMap::new(),
    diagram_previews: BTreeMap::new(),
    format,
    ignored_entries,
    timings: TemplateNormalizationTimings {
      unpack: unpack_duration,
      normalize: normalize_duration,
    },
  })
}

// ─── Manifest Validation ────────────────────────────────────────────────────

/// Validate a parsed manifest, returning a list of validation findings.
///
/// An empty return value means the manifest is valid.  Fatal errors have
/// severity [`ValidationSeverity::Error`]; non-fatal issues are warnings.
pub fn validate_manifest(manifest: &Manifest) -> Vec<ValidationError> {
  let mut errors = Vec::new();
  let manifest_path = |field: &str| format!("/manifest/{field}");

  // template_id: required, must be a valid slug (lowercase alphanumeric + hyphens)
  if manifest.template_id.is_empty() {
    errors.push(ValidationError {
      code: "MISSING_FIELD".to_string(),
      message: "template_id is required".to_string(),
      field: Some("template_id".to_string()),
      path: Some(manifest_path("template_id")),
      severity: ValidationSeverity::Error,
    });
  } else if !is_valid_slug(&manifest.template_id) {
    errors.push(ValidationError {
      code: "INVALID_SLUG".to_string(),
      message: "template_id must contain only lowercase alphanumeric characters and hyphens, and must not start or end with a hyphen".to_string(),
      field: Some("template_id".to_string()),
      path: Some(manifest_path("template_id")),
      severity: ValidationSeverity::Error,
    });
  }

  // version: required, must be valid semver
  if manifest.version.is_empty() {
    errors.push(ValidationError {
      code: "MISSING_FIELD".to_string(),
      message: "version is required".to_string(),
      field: Some("version".to_string()),
      path: Some(manifest_path("version")),
      severity: ValidationSeverity::Error,
    });
  } else if semver::Version::parse(&manifest.version).is_err() {
    errors.push(ValidationError {
      code: "INVALID_VERSION".to_string(),
      message: format!(
        "version '{}' is not valid semver (expected format: MAJOR.MINOR.PATCH)",
        manifest.version
      ),
      field: Some("version".to_string()),
      path: Some(manifest_path("version")),
      severity: ValidationSeverity::Error,
    });
  }

  // title: required
  if manifest.title.is_empty() {
    errors.push(ValidationError {
      code: "MISSING_FIELD".to_string(),
      message: "title is required".to_string(),
      field: Some("title".to_string()),
      path: Some(manifest_path("title")),
      severity: ValidationSeverity::Error,
    });
  }

  // category: warn if missing (not fatal)
  if manifest.category.is_none() {
    errors.push(ValidationError {
      code: "MISSING_OPTIONAL_FIELD".to_string(),
      message: "category is not set; template will be uncategorized".to_string(),
      field: Some("category".to_string()),
      path: Some(manifest_path("category")),
      severity: ValidationSeverity::Warning,
    });
  }

  // tags: warn if empty
  if manifest.tags.is_empty() {
    errors.push(ValidationError {
      code: "EMPTY_TAGS".to_string(),
      message: "no tags specified; template may be harder to find".to_string(),
      field: Some("tags".to_string()),
      path: Some(manifest_path("tags")),
      severity: ValidationSeverity::Warning,
    });
  }

  if let Some(kind) = manifest.kind.as_deref()
    && !matches!(kind, "page" | "edgeless" | "presentation" | "diagram")
  {
    errors.push(ValidationError {
      code: "UNSUPPORTED_DOCUMENT_KIND".to_string(),
      message: format!("template kind '{kind}' is not supported"),
      field: Some("kind".to_string()),
      path: Some(manifest_path("kind")),
      severity: ValidationSeverity::Error,
    });
  }

  match (manifest.kind.as_deref(), manifest.presentation.as_ref()) {
    (Some("presentation"), None) => {
      errors.push(ValidationError {
        code: "MISSING_FIELD".to_string(),
        message: "presentation metadata is required when kind is 'presentation'".to_string(),
        field: Some("presentation".to_string()),
        path: Some(manifest_path("presentation")),
        severity: ValidationSeverity::Error,
      });
    }
    (Some("presentation"), Some(pres)) => {
      if pres.aspect_ratio.trim().is_empty() {
        errors.push(ValidationError {
          code: "INVALID_PRESENTATION_METADATA".to_string(),
          message: "presentation.aspectRatio must not be empty".to_string(),
          field: Some("presentation.aspectRatio".to_string()),
          path: Some(manifest_path("presentation/aspectRatio")),
          severity: ValidationSeverity::Error,
        });
      }
      if !pres.slide_size.width.is_finite()
        || !pres.slide_size.height.is_finite()
        || !(100.0..=10_000.0).contains(&pres.slide_size.width)
        || !(100.0..=10_000.0).contains(&pres.slide_size.height)
      {
        errors.push(ValidationError {
          code: "INVALID_PRESENTATION_METADATA".to_string(),
          message: "presentation.slideSize dimensions must be finite values between 100 and 10000".to_string(),
          field: Some("presentation.slideSize".to_string()),
          path: Some(manifest_path("presentation/slideSize")),
          severity: ValidationSeverity::Error,
        });
      }
      if pres.theme.primary_font.trim().is_empty() {
        errors.push(ValidationError {
          code: "INVALID_PRESENTATION_METADATA".to_string(),
          message: "presentation.theme.primaryFont is required".to_string(),
          field: Some("presentation.theme.primaryFont".to_string()),
          path: Some(manifest_path("presentation/theme/primaryFont")),
          severity: ValidationSeverity::Error,
        });
      }
      if !is_safe_preview_webp_path(pres.cover_preview_path()) {
        errors.push(ValidationError {
          code: "INVALID_PREVIEW_PATH".to_string(),
          message: format!("invalid presentation coverPreview path '{}'", pres.cover_preview_path()),
          field: Some("presentation.coverPreview".to_string()),
          path: Some(manifest_path("presentation/coverPreview")),
          severity: ValidationSeverity::Error,
        });
      }
      if let Some(sha) = pres.master_potx_sha256.as_deref()
        && (sha.len() != 64 || !sha.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b)))
      {
        errors.push(ValidationError {
          code: "INVALID_PRESENTATION_METADATA".to_string(),
          message: "presentation.masterPotxSha256 must be a 64-character lowercase SHA-256 hex digest".to_string(),
          field: Some("presentation.masterPotxSha256".to_string()),
          path: Some(manifest_path("presentation/masterPotxSha256")),
          severity: ValidationSeverity::Error,
        });
      }
      if pres.layouts.is_empty() || pres.layouts.len() > MAX_PRESENTATION_LAYOUTS {
        errors.push(ValidationError {
          code: "INVALID_PRESENTATION_LAYOUTS".to_string(),
          message: "presentation.layouts must contain between 1 and 64 layouts".to_string(),
          field: Some("presentation.layouts".to_string()),
          path: Some(manifest_path("presentation/layouts")),
          severity: ValidationSeverity::Error,
        });
      } else {
        let mut seen_ids = std::collections::HashSet::new();
        for (idx, layout) in pres.layouts.iter().enumerate() {
          if !is_valid_slug(&layout.id) || !seen_ids.insert(layout.id.as_str()) {
            errors.push(ValidationError {
              code: "INVALID_LAYOUT_ID".to_string(),
              message: format!("layout[{idx}] id '{}' must be a unique valid slug", layout.id),
              field: Some("presentation.layouts".to_string()),
              path: Some(format!("/manifest/presentation/layouts/{idx}/id")),
              severity: ValidationSeverity::Error,
            });
          }
          if layout.role.trim().is_empty() || layout.title.trim().is_empty() {
            errors.push(ValidationError {
              code: "INVALID_PRESENTATION_LAYOUTS".to_string(),
              message: format!("layout[{idx}] requires non-empty role and title"),
              field: Some("presentation.layouts".to_string()),
              path: Some(format!("/manifest/presentation/layouts/{idx}")),
              severity: ValidationSeverity::Error,
            });
          }
          if !is_safe_preview_webp_path(&layout.preview_path) {
            errors.push(ValidationError {
              code: "INVALID_PREVIEW_PATH".to_string(),
              message: format!(
                "layout[{idx}] previewPath '{}' must be a safe previews/*.webp path",
                layout.preview_path
              ),
              field: Some("presentation.layouts".to_string()),
              path: Some(format!("/manifest/presentation/layouts/{idx}/previewPath")),
              severity: ValidationSeverity::Error,
            });
          }
        }
      }
    }
    (_, Some(_)) => {
      errors.push(ValidationError {
        code: "INVALID_PRESENTATION_METADATA".to_string(),
        message: "presentation metadata is only allowed when kind is 'presentation'".to_string(),
        field: Some("presentation".to_string()),
        path: Some(manifest_path("presentation")),
        severity: ValidationSeverity::Error,
      });
    }
    (_, None) => {}
  }

  match (manifest.kind.as_deref(), manifest.diagram.as_ref()) {
    (Some("diagram"), None) => {
      errors.push(ValidationError {
        code: "MISSING_FIELD".to_string(),
        message: "diagram metadata is required when kind is 'diagram'".to_string(),
        field: Some("diagram".to_string()),
        path: Some(manifest_path("diagram")),
        severity: ValidationSeverity::Error,
      });
    }
    (Some("diagram"), Some(diagram)) => {
      if let Some(cover_path) = manifest.preview_path.as_deref()
        && !is_safe_diagram_preview_svg_path(cover_path)
      {
        errors.push(ValidationError {
          code: "INVALID_PREVIEW_PATH".to_string(),
          message: format!("invalid diagram cover preview_path '{cover_path}'"),
          field: Some("preview_path".to_string()),
          path: Some(manifest_path("preview_path")),
          severity: ValidationSeverity::Error,
        });
      }
      if diagram.templates.is_empty() || diagram.templates.len() > MAX_DIAGRAM_TEMPLATES_PER_BUNDLE {
        errors.push(ValidationError {
          code: "INVALID_DIAGRAM_TEMPLATES".to_string(),
          message: format!("diagram.templates must contain between 1 and {MAX_DIAGRAM_TEMPLATES_PER_BUNDLE} entries"),
          field: Some("diagram.templates".to_string()),
          path: Some(manifest_path("diagram/templates")),
          severity: ValidationSeverity::Error,
        });
      } else {
        let mut seen_ids = std::collections::HashSet::new();
        let mut seen_paths = std::collections::HashSet::new();
        for (idx, entry) in diagram.templates.iter().enumerate() {
          if !is_valid_diagram_template_id(&entry.id) || !seen_ids.insert(entry.id.as_str()) {
            errors.push(ValidationError {
              code: "INVALID_DIAGRAM_TEMPLATE_ID".to_string(),
              message: format!(
                "diagram.templates[{idx}] id '{}' must be a unique valid slug (<= {MAX_DIAGRAM_TEMPLATE_ID_LEN} chars)",
                entry.id
              ),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}/id")),
              severity: ValidationSeverity::Error,
            });
          }
          let valid_type = match diagram.format {
            DiagramTemplateFormat::Mermaid => is_valid_mermaid_diagram_type(&entry.diagram_type),
            DiagramTemplateFormat::Bpmn => entry.diagram_type == "bpmn",
          };
          if !valid_type {
            errors.push(ValidationError {
              code: "INVALID_DIAGRAM_TYPE".to_string(),
              message: format!(
                "diagram.templates[{idx}] diagramType '{}' is invalid for format '{}'",
                entry.diagram_type,
                diagram.format.as_str()
              ),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}/diagramType")),
              severity: ValidationSeverity::Error,
            });
          }
          if entry.title.trim().is_empty() || entry.description.trim().is_empty() {
            errors.push(ValidationError {
              code: "INVALID_DIAGRAM_METADATA".to_string(),
              message: format!("diagram.templates[{idx}] requires non-empty title and description"),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}")),
              severity: ValidationSeverity::Error,
            });
          }
          if entry.tags.len() > MAX_DIAGRAM_TAGS || entry.tags.iter().any(|tag| tag.trim().is_empty()) {
            errors.push(ValidationError {
              code: "INVALID_DIAGRAM_METADATA".to_string(),
              message: format!("diagram.templates[{idx}] tags must be non-empty strings (at most {MAX_DIAGRAM_TAGS})"),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}/tags")),
              severity: ValidationSeverity::Error,
            });
          }
          if !is_safe_diagram_source_path(&entry.source_path, diagram.format)
            || !seen_paths.insert(entry.source_path.as_str())
          {
            errors.push(ValidationError {
              code: "INVALID_SOURCE_PATH".to_string(),
              message: format!(
                "diagram.templates[{idx}] sourcePath '{}' must be a unique safe templates/*{} path",
                entry.source_path,
                diagram.format.file_extension()
              ),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}/sourcePath")),
              severity: ValidationSeverity::Error,
            });
          }
          if !is_lower_sha256_hex(&entry.source_sha256) {
            errors.push(ValidationError {
              code: "INVALID_CHECKSUM".to_string(),
              message: format!(
                "diagram.templates[{idx}] sourceSha256 must be a 64-character lowercase SHA-256 hex digest"
              ),
              field: Some("diagram.templates".to_string()),
              path: Some(format!("/manifest/diagram/templates/{idx}/sourceSha256")),
              severity: ValidationSeverity::Error,
            });
          }
          match (entry.preview_path.as_deref(), entry.preview_sha256.as_deref()) {
            (Some(path), Some(sha)) => {
              let is_cover_collision = is_reserved_diagram_cover_preview_path(manifest, path);
              if !is_safe_diagram_preview_svg_path(path) || is_cover_collision {
                errors.push(ValidationError {
                  code: "INVALID_PREVIEW_PATH".to_string(),
                  message: if is_cover_collision {
                    format!("diagram.templates[{idx}] previewPath '{path}' is reserved for the bundle cover preview")
                  } else {
                    format!("diagram.templates[{idx}] previewPath '{path}' must be a safe previews/*.svg path")
                  },
                  field: Some("diagram.templates".to_string()),
                  path: Some(format!("/manifest/diagram/templates/{idx}/previewPath")),
                  severity: ValidationSeverity::Error,
                });
              }
              if !is_lower_sha256_hex(sha) {
                errors.push(ValidationError {
                  code: "INVALID_CHECKSUM".to_string(),
                  message: format!(
                    "diagram.templates[{idx}] previewSha256 must be a 64-character lowercase SHA-256 hex digest"
                  ),
                  field: Some("diagram.templates".to_string()),
                  path: Some(format!("/manifest/diagram/templates/{idx}/previewSha256")),
                  severity: ValidationSeverity::Error,
                });
              }
            }
            (Some(_), None) | (None, Some(_)) => {
              errors.push(ValidationError {
                code: "INVALID_PREVIEW_METADATA".to_string(),
                message: format!("diagram.templates[{idx}] must declare previewPath and previewSha256 together"),
                field: Some("diagram.templates".to_string()),
                path: Some(format!("/manifest/diagram/templates/{idx}/previewPath")),
                severity: ValidationSeverity::Error,
              });
            }
            (None, None) => {}
          }
        }
      }
    }
    (_, Some(_)) => {
      errors.push(ValidationError {
        code: "INVALID_DIAGRAM_METADATA".to_string(),
        message: "diagram metadata is only allowed when kind is 'diagram'".to_string(),
        field: Some("diagram".to_string()),
        path: Some(manifest_path("diagram")),
        severity: ValidationSeverity::Error,
      });
    }
    (_, None) => {}
  }

  if let Some(minimum) = manifest.min_server_version.as_deref() {
    match (
      semver::Version::parse(minimum),
      semver::Version::parse(env!("CARGO_PKG_VERSION")),
    ) {
      (Ok(minimum), Ok(current)) if minimum > current => errors.push(ValidationError {
        code: "UNSUPPORTED_SERVER_VERSION".to_string(),
        message: format!("template requires server version {minimum} or newer; current version is {current}"),
        field: Some("min_server_version".to_string()),
        path: Some(manifest_path("min_server_version")),
        severity: ValidationSeverity::Error,
      }),
      (Err(_), _) => errors.push(ValidationError {
        code: "INVALID_SERVER_VERSION".to_string(),
        message: format!("min_server_version '{minimum}' is not valid semver"),
        field: Some("min_server_version".to_string()),
        path: Some(manifest_path("min_server_version")),
        severity: ValidationSeverity::Error,
      }),
      _ => {}
    }
  }

  errors
}

/// Validate the content checksum against the manifest's declared checksum.
///
/// Returns `Ok(())` if the manifest has no checksum field (validation skipped)
/// or the checksums match.
pub fn validate_content_checksum(manifest: &Manifest, computed_checksum: &str) -> Result<(), ValidationError> {
  if let Some(ref declared) = manifest.checksum
    && declared != computed_checksum
  {
    return Err(ValidationError {
      code: "CHECKSUM_MISMATCH".to_string(),
      message: format!(
        "content checksum mismatch: manifest declares '{}', computed '{}'",
        declared, computed_checksum
      ),
      field: Some("checksum".to_string()),
      path: Some("/manifest/checksum".to_string()),
      severity: ValidationSeverity::Error,
    });
  }
  Ok(())
}

/// Check whether a string is a valid slug (lowercase alphanumeric + hyphens,
/// no leading/trailing hyphen, no consecutive hyphens).
fn is_valid_slug(s: &str) -> bool {
  if s.is_empty() || s.starts_with('-') || s.ends_with('-') || s.contains("--") {
    return false;
  }
  s.chars()
    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
}

// ─── Bundle Export ──────────────────────────────────────────────────────────

/// Create a ZIP bundle from stored revision data.
///
/// This is the inverse of [`parse_bundle`]: given a manifest, content bytes,
/// optional preview bytes and all captured locale payloads, it produces a ZIP
/// without authoring document content or changing declared checksums.
pub fn create_export_bundle(
  manifest: &Manifest,
  content_bytes: &[u8],
  preview_bytes: Option<&[u8]>,
  localized_contents: &BTreeMap<String, Vec<u8>>,
) -> Result<Vec<u8>, AuthError> {
  let mut buf = Vec::new();
  {
    let cursor = Cursor::new(&mut buf);
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::FileOptions::<()>::default()
      .compression_method(zip::CompressionMethod::Deflated)
      .last_modified_time(zip::DateTime::default());

    // Write manifest.json
    let manifest_json = serde_json::to_vec_pretty(manifest)
      .map_err(|e| AuthError::InvalidInput(format!("failed to serialize manifest: {e}")))?;
    writer
      .start_file("manifest.json", options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;
    std::io::Write::write_all(&mut writer, &manifest_json)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;

    // Write content.template.zip
    writer
      .start_file(CANONICAL_CONTENT_ENTRY, options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {CANONICAL_CONTENT_ENTRY}: {e}")))?;
    std::io::Write::write_all(&mut writer, content_bytes)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {CANONICAL_CONTENT_ENTRY}: {e}")))?;

    if localized_contents.len() != manifest.localized_contents.len() {
      return Err(template_input_error(
        "LOCALIZED_CONTENT_MISSING",
        "export requires every declared locale payload",
      ));
    }
    for (locale, variant) in &manifest.localized_contents {
      let bytes = localized_contents.get(locale).ok_or_else(|| {
        template_input_error(
          "LOCALIZED_CONTENT_MISSING",
          "export requires every declared locale payload",
        )
      })?;
      if hex::encode(Sha256::digest(bytes)) != variant.sha256 {
        return Err(template_input_error(
          "CHECKSUM_MISMATCH",
          "export locale checksum does not match manifest",
        ));
      }
      writer
        .start_file(variant.path.as_str(), options)
        .map_err(|_| template_input_error("BUNDLE_WRITE_FAILED", "cannot write localized payload"))?;
      std::io::Write::write_all(&mut writer, bytes)
        .map_err(|_| template_input_error("BUNDLE_WRITE_FAILED", "cannot write localized payload"))?;
    }

    // Write preview.svg (if present)
    if let Some(preview) = preview_bytes {
      writer
        .start_file(PREVIEW_ENTRY, options)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write preview.svg: {e}")))?;
      std::io::Write::write_all(&mut writer, preview)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write preview.svg: {e}")))?;
    }

    writer
      .finish()
      .map_err(|e| AuthError::InvalidInput(format!("failed to finalize export bundle: {e}")))?;
  }

  debug!(
      template_id = %manifest.template_id,
      version = %manifest.version,
      bundle_size = buf.len(),
      "export bundle created"
  );

  Ok(buf)
}

/// Creates a canonical presentation template ZIP bundle preserving `manifest.json`,
/// `layouts.template.zip`, `previews/cover.webp`, every declared `previews/<layout-id>.webp`,
/// and optional `master.potx`.
pub fn create_presentation_export_bundle(
  manifest: &Manifest,
  layouts_bytes: &[u8],
  cover_preview_bytes: &[u8],
  layout_previews: &BTreeMap<String, Vec<u8>>,
  master_potx_bytes: Option<&[u8]>,
) -> Result<Vec<u8>, AuthError> {
  if manifest.kind.as_deref() != Some("presentation") {
    return Err(template_input_error(
      "INVALID_PRESENTATION_KIND",
      "presentation export requires manifest kind 'presentation'",
    ));
  }
  let pres = manifest.presentation.as_ref().ok_or_else(|| {
    template_input_error(
      "MISSING_PRESENTATION_METADATA",
      "presentation export requires presentation manifest metadata",
    )
  })?;
  let cover_path = pres.cover_preview_path();
  if !is_safe_preview_webp_path(cover_path) || !is_valid_webp(cover_preview_bytes) {
    return Err(template_input_error(
      "INVALID_PREVIEW_MIME",
      "presentation export requires a valid WebP cover preview",
    ));
  }
  if let Some(expected_sha) = pres.master_potx_sha256.as_deref() {
    let Some(master) = master_potx_bytes else {
      return Err(template_input_error(
        "MISSING_MASTER_POTX",
        "presentation export requires master.potx when masterPotxSha256 is declared",
      ));
    };
    if hex::encode(Sha256::digest(master)) != expected_sha {
      return Err(template_input_error(
        "CHECKSUM_MISMATCH",
        "presentation export master.potx checksum does not match manifest",
      ));
    }
  }

  let mut buf = Vec::new();
  {
    let cursor = Cursor::new(&mut buf);
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::FileOptions::<()>::default()
      .compression_method(zip::CompressionMethod::Deflated)
      .last_modified_time(zip::DateTime::default());

    let manifest_json = serde_json::to_vec_pretty(manifest)
      .map_err(|e| AuthError::InvalidInput(format!("failed to serialize manifest: {e}")))?;
    writer
      .start_file(MANIFEST_ENTRY, options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;
    std::io::Write::write_all(&mut writer, &manifest_json)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;

    writer
      .start_file(PRESENTATION_LAYOUTS_ENTRY, options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {PRESENTATION_LAYOUTS_ENTRY}: {e}")))?;
    std::io::Write::write_all(&mut writer, layouts_bytes)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {PRESENTATION_LAYOUTS_ENTRY}: {e}")))?;

    if let Some(master) = master_potx_bytes {
      if !deckcraft_pptx::sniff(master) {
        return Err(template_input_error(
          "INVALID_MASTER_POTX",
          "master.potx is not a valid PowerPoint package",
        ));
      }
      writer
        .start_file(PRESENTATION_MASTER_POTX_ENTRY, options)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write {PRESENTATION_MASTER_POTX_ENTRY}: {e}")))?;
      std::io::Write::write_all(&mut writer, master)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write {PRESENTATION_MASTER_POTX_ENTRY}: {e}")))?;
    }

    writer
      .start_file(cover_path, options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {cover_path}: {e}")))?;
    std::io::Write::write_all(&mut writer, cover_preview_bytes)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write {cover_path}: {e}")))?;

    let mut written_paths = std::collections::HashSet::from([cover_path.to_string()]);
    for layout in &pres.layouts {
      if !is_safe_preview_webp_path(&layout.preview_path) {
        return Err(template_input_error(
          "INVALID_PREVIEW_PATH",
          format!("invalid layout preview path '{}'", layout.preview_path),
        ));
      }
      let preview = layout_previews.get(&layout.id).ok_or_else(|| {
        template_input_error(
          "MISSING_LAYOUT_PREVIEW",
          format!("presentation export missing layout preview '{}'", layout.id),
        )
      })?;
      if !is_valid_webp(preview) {
        return Err(template_input_error(
          "INVALID_PREVIEW_MIME",
          format!("layout preview '{}' is not a valid WebP image", layout.id),
        ));
      }
      if written_paths.insert(layout.preview_path.clone()) {
        writer
          .start_file(layout.preview_path.as_str(), options)
          .map_err(|e| AuthError::InvalidInput(format!("failed to write {}: {e}", layout.preview_path)))?;
        std::io::Write::write_all(&mut writer, preview)
          .map_err(|e| AuthError::InvalidInput(format!("failed to write {}: {e}", layout.preview_path)))?;
      }
    }

    writer
      .finish()
      .map_err(|e| AuthError::InvalidInput(format!("failed to finalize presentation export bundle: {e}")))?;
  }

  Ok(buf)
}

/// Creates a lossless, deterministic canonical diagram template ZIP bundle preserving `manifest.json`,
/// all declared `templates/*.mmd` or `templates/*.bpmn` sources, optional per-template `previews/*.svg`,
/// and optional bundle cover preview (`manifest.preview_path` or `previews/cover.svg`).
pub fn create_diagram_export_bundle(
  manifest: &Manifest,
  diagram_sources: &BTreeMap<String, Vec<u8>>,
  diagram_previews: &BTreeMap<String, Vec<u8>>,
  cover_preview_bytes: Option<&[u8]>,
) -> Result<Vec<u8>, AuthError> {
  if manifest.kind.as_deref() != Some("diagram") {
    return Err(template_input_error(
      "INVALID_DIAGRAM_KIND",
      "diagram export requires manifest kind 'diagram'",
    ));
  }
  let diagram = manifest.diagram.as_ref().ok_or_else(|| {
    template_input_error(
      "MISSING_DIAGRAM_METADATA",
      "diagram export requires diagram manifest metadata",
    )
  })?;

  let mut entries_to_write: BTreeMap<String, Vec<u8>> = BTreeMap::new();
  if let Some(cover) = cover_preview_bytes {
    let cover_path = manifest.preview_path.as_deref().unwrap_or(DIAGRAM_COVER_PREVIEW_ENTRY);
    if !is_safe_diagram_preview_svg_path(cover_path) {
      return Err(template_input_error(
        "INVALID_PREVIEW_PATH",
        format!("invalid diagram cover preview path '{cover_path}'"),
      ));
    }
    validate_static_svg_preview(cover)?;
    entries_to_write.insert(cover_path.to_string(), cover.to_vec());
  } else if manifest.preview_path.is_some() {
    return Err(template_input_error(
      "MISSING_COVER_PREVIEW",
      "diagram export requires cover preview bytes when manifest declares preview_path",
    ));
  }

  for entry in &diagram.templates {
    if !is_valid_diagram_template_id(&entry.id) {
      return Err(template_input_error(
        "INVALID_DIAGRAM_TEMPLATE_ID",
        format!("invalid diagram template id '{}'", entry.id),
      ));
    }
    if !is_safe_diagram_source_path(&entry.source_path, diagram.format) {
      return Err(template_input_error(
        "INVALID_SOURCE_PATH",
        format!("invalid diagram source path '{}'", entry.source_path),
      ));
    }
    let source = diagram_sources.get(&entry.id).ok_or_else(|| {
      template_input_error(
        "MISSING_DIAGRAM_SOURCE",
        format!("diagram export missing source bytes for '{}'", entry.id),
      )
    })?;
    if hex::encode(Sha256::digest(source)) != entry.source_sha256 {
      return Err(template_input_error(
        "CHECKSUM_MISMATCH",
        format!("diagram export source '{}' checksum mismatch", entry.id),
      ));
    }
    entries_to_write.insert(entry.source_path.clone(), source.clone());

    if let Some(preview_path) = entry.preview_path.as_deref() {
      let is_cover_collision = is_reserved_diagram_cover_preview_path(manifest, preview_path);
      if !is_safe_diagram_preview_svg_path(preview_path) || is_cover_collision {
        return Err(template_input_error(
          "INVALID_PREVIEW_PATH",
          if is_cover_collision {
            format!(
              "diagram entry '{}' previewPath '{preview_path}' is reserved for the bundle cover preview",
              entry.id
            )
          } else {
            format!("invalid diagram preview path '{preview_path}'")
          },
        ));
      }
      let preview = diagram_previews.get(&entry.id).ok_or_else(|| {
        template_input_error(
          "MISSING_DIAGRAM_PREVIEW",
          format!("diagram export missing preview bytes for '{}'", entry.id),
        )
      })?;
      if entry.preview_sha256.as_deref() != Some(hex::encode(Sha256::digest(preview)).as_str()) {
        return Err(template_input_error(
          "CHECKSUM_MISMATCH",
          format!("diagram export preview '{}' checksum mismatch", entry.id),
        ));
      }
      validate_static_svg_preview(preview)?;
      entries_to_write.insert(preview_path.to_string(), preview.clone());
    }
  }

  let mut buf = Vec::new();
  {
    let cursor = Cursor::new(&mut buf);
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::FileOptions::<()>::default()
      .compression_method(zip::CompressionMethod::Deflated)
      .last_modified_time(zip::DateTime::default());

    let manifest_json = serde_json::to_vec_pretty(manifest)
      .map_err(|e| AuthError::InvalidInput(format!("failed to serialize manifest: {e}")))?;
    writer
      .start_file(MANIFEST_ENTRY, options)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;
    std::io::Write::write_all(&mut writer, &manifest_json)
      .map_err(|e| AuthError::InvalidInput(format!("failed to write manifest.json: {e}")))?;

    for (path, bytes) in entries_to_write {
      writer
        .start_file(path.as_str(), options)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write {path}: {e}")))?;
      std::io::Write::write_all(&mut writer, &bytes)
        .map_err(|e| AuthError::InvalidInput(format!("failed to write {path}: {e}")))?;
    }

    writer
      .finish()
      .map_err(|e| AuthError::InvalidInput(format!("failed to finalize diagram export bundle: {e}")))?;
  }

  Ok(buf)
}

/// Serializes any parsed template bundle (document, presentation, or diagram) back to its canonical ZIP archive.
pub fn create_export_bundle_from_parsed(parsed: &ParsedBundle) -> Result<Vec<u8>, AuthError> {
  if parsed.format == TemplateInputFormat::PresentationTemplateBundle
    || parsed.manifest.kind.as_deref() == Some("presentation")
  {
    let cover = parsed.preview_bytes.as_deref().ok_or_else(|| {
      template_input_error(
        "MISSING_COVER_PREVIEW",
        "presentation bundle is missing its WebP cover preview",
      )
    })?;
    create_presentation_export_bundle(
      &parsed.manifest,
      &parsed.content_bytes,
      cover,
      &parsed.layout_previews,
      parsed.master_potx_bytes.as_deref(),
    )
  } else if parsed.format == TemplateInputFormat::DiagramTemplateBundle
    || parsed.manifest.kind.as_deref() == Some("diagram")
  {
    create_diagram_export_bundle(
      &parsed.manifest,
      &parsed.diagram_sources,
      &parsed.diagram_previews,
      parsed.preview_bytes.as_deref(),
    )
  } else {
    create_export_bundle(
      &parsed.manifest,
      &parsed.content_bytes,
      parsed.preview_bytes.as_deref(),
      &parsed.localized_contents,
    )
  }
}

// ─── Tests ───────────────────────────────────────────────────────────────────

#[cfg(test)]
mod tests {
  use super::*;
  use sha2::{Digest, Sha256};

  const VALID_SNAPSHOT_JSON: &[u8] = br#"{"meta":{"id":"page:home"},"blocks":[]}"#;

  fn make_valid_manifest() -> Manifest {
    Manifest {
      template_id: "weekly-standup".to_string(),
      version: "1.0.0".to_string(),
      title: "Weekly Standup".to_string(),
      description: Some("A template for weekly standups".to_string()),
      category: Some("meeting-notes".to_string()),
      tags: vec!["meetings".to_string(), "agile".to_string()],
      locale: Some("en".to_string()),
      kind: Some("page".to_string()),
      schema_version: None,
      min_server_version: None,
      checksum: None,
      preview_path: None,
      localized_contents: BTreeMap::new(),
      title_policy: None,
      purpose: None,
      localized_titles: BTreeMap::new(),
      localized_descriptions: BTreeMap::new(),
      locales: BTreeMap::new(),
      presentation: None,
      diagram: None,
    }
  }

  fn create_test_bundle(manifest: &Manifest, content: &[u8], preview: Option<&[u8]>) -> Vec<u8> {
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();

      let manifest_json = serde_json::to_vec(manifest).unwrap();
      writer.start_file("manifest.json", options).unwrap();
      std::io::Write::write_all(&mut writer, &manifest_json).unwrap();

      writer.start_file(CANONICAL_CONTENT_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, content).unwrap();

      if let Some(preview) = preview {
        writer.start_file("preview.svg", options).unwrap();
        std::io::Write::write_all(&mut writer, preview).unwrap();
      }

      writer.finish().unwrap();
    }
    buf
  }

  fn create_zip_with_entries(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();
      for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut writer, content).unwrap();
      }
      writer.finish().unwrap();
    }
    buf
  }

  fn create_zip_with_entries_and_options(entries: &[(&str, &[u8])], options: zip::write::SimpleFileOptions) -> Vec<u8> {
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      for (name, content) in entries {
        writer.start_file(*name, options).unwrap();
        std::io::Write::write_all(&mut writer, content).unwrap();
      }
      writer.finish().unwrap();
    }
    buf
  }

  fn sha256_hex(data: &[u8]) -> String {
    let mut hasher = Sha256::new();
    hasher.update(data);
    hex::encode(hasher.finalize())
  }

  fn zip_entry_names(bytes: &[u8]) -> Vec<String> {
    let reader = Cursor::new(bytes);
    let mut archive = ZipArchive::new(reader).unwrap();
    (0..archive.len())
      .map(|index| archive.by_index(index).unwrap().name().unwrap().into_owned())
      .collect()
  }

  fn zip_entry_payloads(bytes: &[u8]) -> Vec<(String, Vec<u8>)> {
    let reader = Cursor::new(bytes);
    let mut archive = ZipArchive::new(reader).unwrap();
    let mut entries = Vec::with_capacity(archive.len());

    for index in 0..archive.len() {
      let mut file = archive.by_index(index).unwrap();
      let name = file.name().unwrap().into_owned();
      let mut content = Vec::new();
      std::io::Read::read_to_end(&mut file, &mut content).unwrap();
      entries.push((name, content));
    }

    entries
  }

  #[test]
  fn parse_bundle_valid() {
    let manifest = make_valid_manifest();
    let content = b"fake-content-zip-data";
    let preview = b"<svg></svg>";
    let bundle = create_test_bundle(&manifest, content, Some(preview));

    let parsed = parse_bundle(&bundle).unwrap();
    assert_eq!(parsed.manifest.template_id, "weekly-standup");
    assert_eq!(parsed.manifest.version, "1.0.0");
    assert_eq!(parsed.content_bytes, content);
    assert_eq!(parsed.preview_bytes.as_deref(), Some(preview.as_slice()));
    assert_eq!(parsed.format, BundleFormat::TemplateBundle);
    assert!(!parsed.bundle_checksum.is_empty());
    assert!(!parsed.content_checksum.is_empty());
    let total = parsed.parse_timings.detect + parsed.parse_timings.unpack + parsed.parse_timings.normalize;
    assert!(total < Duration::from_secs(5), "unexpected parse duration: {total:?}");
  }

  #[test]
  fn parse_bundle_without_preview() {
    let manifest = make_valid_manifest();
    let content = b"fake-content";
    let bundle = create_test_bundle(&manifest, content, None);

    let parsed = parse_bundle(&bundle).unwrap();
    assert!(parsed.preview_bytes.is_none());
  }

  #[test]
  fn supplied_malformed_manifest_never_uses_generated_fallback() {
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, br#"{"template_id":"broken""#),
      (CANONICAL_CONTENT_ENTRY, b"content"),
    ]);
    let error = parse_bundle_with_filename(&bundle, "fallback-name.zip").expect_err("malformed manifest must fail");
    assert!(error.to_string().contains("MANIFEST_INVALID"));
  }

  #[test]
  fn manifest_rejects_unsupported_server_and_document_kind() {
    let mut manifest = make_valid_manifest();
    manifest.min_server_version = Some("9999.0.0".to_string());
    manifest.kind = Some("database".to_string());
    let errors = validate_manifest(&manifest);
    assert!(errors.iter().any(|error| error.code == "UNSUPPORTED_SERVER_VERSION"));
    assert!(errors.iter().any(|error| error.code == "UNSUPPORTED_DOCUMENT_KIND"));
  }

  #[test]
  fn parse_bundle_rejects_malformed_inputs_without_panicking() {
    let zip_slip = create_zip_with_entries(&[
      (
        "manifest.json",
        serde_json::to_vec(&make_valid_manifest()).unwrap().as_slice(),
      ),
      (CANONICAL_CONTENT_ENTRY, b"content"),
      ("../evil.txt", b"boom"),
    ]);
    let too_many_entries = create_zip_with_entries(&[
      (
        "manifest.json",
        serde_json::to_vec(&make_valid_manifest()).unwrap().as_slice(),
      ),
      (CANONICAL_CONTENT_ENTRY, b"content"),
      ("a.txt", b"1"),
      ("b.txt", b"2"),
    ]);

    let malformed_cases: Vec<(&str, Vec<u8>, &str, Vec<&'static str>)> = vec![
      ("empty", Vec::new(), "empty.zip", vec!["invalid ZIP archive"]),
      (
        "plain-text",
        b"not a zip".to_vec(),
        "plain-text.zip",
        vec!["invalid ZIP archive"],
      ),
      (
        "template-json",
        br#"{"name":"weekly-standup","type":"template","content":{"blocks":[]}}"#.to_vec(),
        "template.json",
        vec!["UNSUPPORTED_TEMPLATE_JSON"],
      ),
      ("zip-slip", zip_slip, "zip-slip.zip", vec!["ZIP_SLIP_PATH"]),
    ];

    for (name, bytes, filename, expected_fragments) in malformed_cases {
      let outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        parse_bundle_with_filename(&bytes, filename)
      }));
      assert!(outcome.is_ok(), "parse_bundle_with_filename panicked for case {name}");

      let err = outcome.unwrap().unwrap_err();
      assert!(
        matches!(err, AuthError::InvalidInput(_)),
        "case {name} returned unexpected error variant: {err:?}"
      );
      let msg = err.to_string();
      for fragment in expected_fragments {
        assert!(
          msg.contains(fragment),
          "case {name} expected error fragment {fragment:?}, got: {msg}"
        );
      }
    }

    let too_many_outcome = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
      parse_bundle_with_limits(
        &too_many_entries,
        TemplateBundleZipLimits {
          max_entries: 2,
          max_single_file_size: DEFAULT_MAX_ZIP_SINGLE_FILE_SIZE,
          max_total_uncompressed_size: DEFAULT_MAX_ZIP_TOTAL_UNCOMPRESSED_SIZE,
          max_compression_ratio: DEFAULT_MAX_ZIP_COMPRESSION_RATIO,
          max_path_length: DEFAULT_MAX_ZIP_PATH_LENGTH,
        },
      )
    }));
    assert!(
      too_many_outcome.is_ok(),
      "parse_bundle_with_limits panicked for too-many-entries case"
    );
    let err = too_many_outcome.unwrap().unwrap_err();
    assert!(
      matches!(err, AuthError::InvalidInput(_)),
      "too-many-entries case returned unexpected error variant: {err:?}"
    );
    let msg = err.to_string();
    assert!(msg.contains("ZIP_LIMIT_ENTRIES"), "unexpected error: {msg}");
  }

  #[test]
  fn parse_bundle_missing_content() {
    // Bundle with manifest only, no content.template.zip
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();
      let manifest = make_valid_manifest();
      let manifest_json = serde_json::to_vec(&manifest).unwrap();
      writer.start_file("manifest.json", options).unwrap();
      std::io::Write::write_all(&mut writer, &manifest_json).unwrap();
      writer.finish().unwrap();
    }

    let result = parse_bundle(&buf);
    assert!(result.is_err());
  }

  #[test]
  fn parse_bundle_not_a_zip() {
    let result = parse_bundle(b"this is not a zip file");
    assert!(result.is_err());
  }

  #[test]
  fn parse_bundle_rejects_template_json_input() {
    let result = parse_bundle(br#"{"name":"weekly-standup","type":"template","content":{"blocks":[]}}"#);
    let err_msg = result.unwrap_err().to_string();
    assert!(err_msg.contains("UNSUPPORTED_TEMPLATE_JSON"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_zip_slip_paths() {
    let manifest = make_valid_manifest();
    let content = b"fake-content";
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      ("../evil.txt", b"pwned"),
    ]);

    let err = parse_bundle(&bundle).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_SLIP_PATH"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_oversized_single_entry() {
    let manifest = make_valid_manifest();
    let content = vec![b'x'; 16];
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content.as_slice()),
    ]);

    let limits = TemplateBundleZipLimits {
      max_entries: 10,
      max_single_file_size: 8,
      max_total_uncompressed_size: 1024,
      max_compression_ratio: 200.0,
      max_path_length: 512,
    };

    let err = parse_bundle_with_limits(&bundle, limits).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_LIMIT_FILE_SIZE"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_too_many_entries() {
    let manifest = make_valid_manifest();
    let content = b"fake-content";
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      ("extra.txt", b"1"),
      ("extra-2.txt", b"2"),
    ]);

    let limits = TemplateBundleZipLimits {
      max_entries: 3,
      max_single_file_size: 1024,
      max_total_uncompressed_size: 1024,
      max_compression_ratio: 200.0,
      max_path_length: 512,
    };

    let err = parse_bundle_with_limits(&bundle, limits).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_LIMIT_ENTRIES"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_path_length_limit() {
    let manifest = make_valid_manifest();
    let content = b"fake-content";
    let long_name = format!("{}/preview.svg", "a".repeat(600));
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      (long_name.as_str(), b"preview"),
    ]);

    let limits = TemplateBundleZipLimits {
      max_entries: 10,
      max_single_file_size: 1024,
      max_total_uncompressed_size: 1024 * 1024,
      max_compression_ratio: 200.0,
      max_path_length: 128,
    };

    let err = parse_bundle_with_limits(&bundle, limits).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_LIMIT_PATH_LENGTH"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_compression_ratio_limit() {
    let manifest = make_valid_manifest();
    let content = vec![b'a'; 32 * 1024];
    let options = zip::write::FileOptions::<()>::default().compression_method(zip::CompressionMethod::Deflated);
    let bundle = create_zip_with_entries_and_options(
      &[
        (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
        (CANONICAL_CONTENT_ENTRY, content.as_slice()),
      ],
      options,
    );

    let limits = TemplateBundleZipLimits {
      max_entries: 10,
      max_single_file_size: 1024 * 1024,
      max_total_uncompressed_size: 1024 * 1024,
      max_compression_ratio: 1.5,
      max_path_length: 512,
    };

    let err = parse_bundle_with_limits(&bundle, limits).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_LIMIT_COMPRESSION_RATIO"), "{err_msg}");
  }

  #[test]
  fn parse_bundle_rejects_total_uncompressed_size_limit() {
    let manifest = make_valid_manifest();
    let content = vec![b'x'; 64];
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content.as_slice()),
      ("preview.svg", vec![b'y'; 64].as_slice()),
    ]);

    let limits = TemplateBundleZipLimits {
      max_entries: 10,
      max_single_file_size: 1024,
      max_total_uncompressed_size: 100,
      max_compression_ratio: 200.0,
      max_path_length: 512,
    };

    let err = parse_bundle_with_limits(&bundle, limits).unwrap_err();
    let err_msg = err.to_string();
    assert!(err_msg.contains("ZIP_LIMIT_TOTAL_SIZE"), "{err_msg}");
  }

  #[test]
  fn validate_manifest_valid() {
    let manifest = make_valid_manifest();
    let errors = validate_manifest(&manifest);
    // Only warnings expected (no errors)
    assert!(errors.iter().all(|e| e.severity == ValidationSeverity::Warning));
  }

  #[test]
  fn validate_manifest_missing_template_id() {
    let mut manifest = make_valid_manifest();
    manifest.template_id = String::new();
    let errors = validate_manifest(&manifest);
    assert!(errors.iter().any(|e| {
      e.code == "MISSING_FIELD"
        && e.field.as_deref() == Some("template_id")
        && e.path.as_deref() == Some("/manifest/template_id")
    }));
  }

  #[test]
  fn validate_manifest_invalid_slug() {
    let mut manifest = make_valid_manifest();
    manifest.template_id = "Invalid_SLUG!".to_string();
    let errors = validate_manifest(&manifest);
    assert!(errors.iter().any(|e| e.code == "INVALID_SLUG"));
  }

  #[test]
  fn validate_manifest_invalid_version() {
    let mut manifest = make_valid_manifest();
    manifest.version = "not-semver".to_string();
    let errors = validate_manifest(&manifest);
    assert!(
      errors
        .iter()
        .any(|e| e.code == "INVALID_VERSION" && e.path.as_deref() == Some("/manifest/version"))
    );
  }

  #[test]
  fn validate_manifest_missing_title() {
    let mut manifest = make_valid_manifest();
    manifest.title = String::new();
    let errors = validate_manifest(&manifest);
    assert!(errors.iter().any(|e| {
      e.code == "MISSING_FIELD" && e.field.as_deref() == Some("title") && e.path.as_deref() == Some("/manifest/title")
    }));
  }

  #[test]
  fn validate_content_checksum_match() {
    let mut manifest = make_valid_manifest();
    manifest.checksum = Some("abc123".to_string());
    assert!(validate_content_checksum(&manifest, "abc123").is_ok());
  }

  #[test]
  fn validate_content_checksum_mismatch() {
    let mut manifest = make_valid_manifest();
    manifest.checksum = Some("abc123".to_string());
    assert!(validate_content_checksum(&manifest, "def456").is_err());
  }

  #[test]
  fn validate_content_checksum_none_skips() {
    let manifest = make_valid_manifest();
    assert!(validate_content_checksum(&manifest, "anything").is_ok());
  }

  #[test]
  fn slug_validation() {
    assert!(is_valid_slug("weekly-standup"));
    assert!(is_valid_slug("a"));
    assert!(is_valid_slug("hello-world-123"));
    assert!(!is_valid_slug(""));
    assert!(!is_valid_slug("-leading"));
    assert!(!is_valid_slug("trailing-"));
    assert!(!is_valid_slug("double--hyphen"));
    assert!(!is_valid_slug("UPPERCASE"));
    assert!(!is_valid_slug("has space"));
    assert!(!is_valid_slug("has_underscore"));
  }

  #[test]
  fn parse_bundle_without_manifest_auto_generates() {
    // ZIP with only content.template.zip, no manifest.json → auto-manifest
    let content = b"fake-myoxus-content";
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();
      writer.start_file(CANONICAL_CONTENT_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, content).unwrap();
      writer.finish().unwrap();
    }

    let parsed = parse_bundle_with_filename(&buf, "my-cool-template.zip").unwrap();
    assert_eq!(parsed.manifest.template_id, "my-cool-template");
    assert_eq!(parsed.manifest.version, "1.0.0");
    assert_eq!(parsed.manifest.title, "my-cool-template");
    assert_eq!(parsed.manifest.description.as_deref(), Some("Auto-imported template"));
    assert_eq!(parsed.content_bytes, content);
    assert_eq!(parsed.format, BundleFormat::TemplateBundle);
  }

  #[test]
  fn parse_bundle_accepts_legacy_content_entry_as_fallback() {
    let manifest = make_valid_manifest();
    let content = b"legacy-content";
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();

      let manifest_json = serde_json::to_vec(&manifest).unwrap();
      writer.start_file(MANIFEST_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, &manifest_json).unwrap();
      writer.start_file(LEGACY_CONTENT_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, content).unwrap();
      writer.finish().unwrap();
    }

    let parsed = parse_bundle(&buf).unwrap();
    assert_eq!(parsed.content_bytes, content);
    assert_eq!(parsed.format, BundleFormat::LegacyTemplateBundle);
  }

  #[test]
  fn parse_bundle_raw_workspace_zip() {
    // ZIP that IS an .affine.zip (contains workspace-like content)
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();
      writer.start_file("doc-data/abc.snapshot", options).unwrap();
      std::io::Write::write_all(&mut writer, b"snapshot-data").unwrap();
      writer.finish().unwrap();
    }

    let parsed = parse_bundle_with_filename(&buf, "Meeting Notes.affine.zip").unwrap();
    assert_eq!(parsed.manifest.template_id, "meeting-notes");
    assert_eq!(parsed.manifest.title, "Meeting Notes.affine");
    assert_eq!(parsed.format, BundleFormat::RawWorkspaceZip);
    // Content should be the raw ZIP bytes themselves
    assert_eq!(parsed.content_bytes, buf);
  }

  #[test]
  fn parse_bundle_detects_upstream_snapshot_zip_from_snapshot_json() {
    let buf = create_zip_with_entries(&[("workspace/page.snapshot.json", VALID_SNAPSHOT_JSON)]);

    let parsed = parse_bundle_with_filename(&buf, "snapshot-import.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
    assert_eq!(parsed.content_bytes, buf);
  }

  #[test]
  fn parse_bundle_snapshot_pattern_accepts_colon_filename() {
    let buf = create_zip_with_entries(&[("workspace/page:home.snapshot.json", VALID_SNAPSHOT_JSON)]);

    let parsed = parse_bundle_with_filename(&buf, "upstream.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
  }

  #[test]
  fn parse_bundle_upstream_snapshot_requires_valid_snapshot_json() {
    let buf = create_zip_with_entries(&[("workspace/page.snapshot.json", br#"{"meta":{"id":"page:home"}"#)]);
    let err = parse_bundle_with_filename(&buf, "broken-upstream.zip").unwrap_err();
    let message = err.to_string();
    assert!(message.contains("SNAPSHOT_JSON_INVALID"), "unexpected error: {message}");
    assert!(message.contains("/snapshots/0"), "unexpected error: {message}");
  }

  #[test]
  fn parse_bundle_upstream_snapshot_requires_meta_id() {
    let buf = create_zip_with_entries(&[("workspace/page.snapshot.json", br#"{"meta":{},"blocks":[]}"#)]);
    let err = parse_bundle_with_filename(&buf, "missing-meta-id.zip").unwrap_err();
    let message = err.to_string();
    assert!(
      message.contains("SNAPSHOT_META_ID_MISSING"),
      "unexpected error: {message}"
    );
    assert!(message.contains("/snapshots/0/meta/id"), "unexpected error: {message}");
  }

  #[test]
  fn parse_bundle_upstream_snapshot_requires_blocks() {
    let buf = create_zip_with_entries(&[("workspace/page.snapshot.json", br#"{"meta":{"id":"page:home"}}"#)]);
    let err = parse_bundle_with_filename(&buf, "missing-blocks.zip").unwrap_err();
    let message = err.to_string();
    assert!(
      message.contains("SNAPSHOT_BLOCKS_MISSING"),
      "unexpected error: {message}"
    );
    assert!(message.contains("/snapshots/0/blocks"), "unexpected error: {message}");
  }

  #[test]
  fn parse_bundle_upstream_snapshot_accepts_optional_info_json_object() {
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", VALID_SNAPSHOT_JSON),
      ("info.json", br#"{"name":"fixture"}"#),
    ]);
    let parsed = parse_bundle_with_filename(&buf, "upstream-with-info.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
  }

  #[test]
  fn parse_bundle_upstream_snapshot_rejects_invalid_info_json() {
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", VALID_SNAPSHOT_JSON),
      ("info.json", br#"{"name":"fixture""#),
    ]);
    let err = parse_bundle_with_filename(&buf, "upstream-invalid-info.zip").unwrap_err();
    let message = err.to_string();
    assert!(message.contains("INFO_JSON_INVALID"), "unexpected error: {message}");
  }

  #[test]
  fn parse_bundle_snapshot_like_archive_without_snapshot_entries_fails() {
    let buf = create_zip_with_entries(&[
      ("workspace/info.json", br#"{"name":"fixture"}"#),
      ("assets/asset-1.bin", b"asset-data"),
    ]);
    let err = parse_bundle_with_filename(&buf, "snapshot-like-missing-snapshot.zip").unwrap_err();
    let message = err.to_string();
    assert!(
      message.contains("SNAPSHOT_ENTRY_MISSING"),
      "unexpected error: {message}"
    );
  }

  #[test]
  fn parse_bundle_upstream_snapshot_validates_asset_references() {
    let snapshot = br#"{"meta":{"id":"page:home"},"blocks":[{"props":{"sourceId":"asset-1.bin"}}]}"#;
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", snapshot),
      ("assets/asset-1.bin", b"asset-data"),
    ]);
    let parsed = parse_bundle_with_filename(&buf, "upstream-assets.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
  }

  #[test]
  fn parse_bundle_upstream_snapshot_accepts_extensionless_source_id() {
    let snapshot = br#"{"meta":{"id":"page:home"},"blocks":[{"props":{"sourceId":"asset-1"}}]}"#;
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", snapshot),
      ("assets/asset-1.png", b"asset-data"),
    ]);
    let parsed = parse_bundle_with_filename(&buf, "upstream-assets-extensionless.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
  }

  #[test]
  fn snapshot_asset_index_uses_hash_based_stable_target_keys() {
    let snapshot = br#"{"meta":{"id":"page:home"},"blocks":[{"props":{"sourceId":"asset-1"}}]}"#;
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", snapshot),
      ("assets/asset-1.png", b"asset-data"),
      ("workspace/assets/asset-1.png", b"asset-data"),
    ]);

    let snapshot = validate_snapshot_archive(&buf, ArchiveLimits::from(TemplateBundleZipLimits::default())).unwrap();

    assert_eq!(snapshot.assets.len(), 1);
    assert_eq!(snapshot.assets[0].source_key, "assets/asset-1.png");
    assert_eq!(snapshot.assets[0].content_hash, sha256_hex(b"asset-data"));
  }

  #[test]
  fn parse_bundle_upstream_snapshot_rejects_asset_alias_conflicts() {
    let snapshot = br#"{"meta":{"id":"page:home"},"blocks":[{"props":{"sourceId":"asset-1.png"}}]}"#;
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", snapshot),
      ("assets/asset-1.png", b"asset-data-a"),
      ("workspace/assets/asset-1.png", b"asset-data-b"),
    ]);

    let err = parse_bundle_with_filename(&buf, "upstream-assets-conflict.zip").unwrap_err();
    let message = err.to_string();
    assert!(
      message.contains("SNAPSHOT_ASSET_ALIAS_CONFLICT"),
      "unexpected error: {message}"
    );
  }

  #[test]
  fn parse_bundle_upstream_snapshot_accepts_virgultum_token_fields() {
    let snapshot = br#"{
      "meta":{"id":"page:home","flavour":"affine:page"},
      "blocks":[
        {
          "id":"block:paragraph-1",
          "flavour":"affine:paragraph",
          "props":{
            "sourceId":"asset-1.bin",
            "sys:children":["block:paragraph-2"],
            "prop:locked":false
          }
        }
      ]
    }"#;
    let buf = create_zip_with_entries(&[
      ("workspace/page.snapshot.json", snapshot),
      ("assets/asset-1.bin", b"asset-data"),
    ]);
    let parsed = parse_bundle_with_filename(&buf, "upstream-token-fields.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::UpstreamSnapshotZip);
    assert_eq!(
      parsed.content_bytes, buf,
      "upstream payload with virgultum-like tokens must pass through unchanged"
    );
  }

  #[test]
  fn parse_bundle_upstream_snapshot_rejects_missing_asset_reference() {
    let snapshot = br#"{"meta":{"id":"page:home"},"blocks":[{"props":{"sourceId":"asset-missing.bin"}}]}"#;
    let buf = create_zip_with_entries(&[("workspace/page.snapshot.json", snapshot)]);
    let err = parse_bundle_with_filename(&buf, "upstream-missing-asset.zip").unwrap_err();
    let message = err.to_string();
    assert!(
      message.contains("SNAPSHOT_ASSET_REFERENCE_MISSING"),
      "unexpected error: {message}"
    );
    assert!(message.contains("/snapshots/0"), "unexpected error: {message}");
  }

  #[test]
  fn parse_bundle_noise_only_archive_fails() {
    let buf = create_zip_with_entries(&[
      ("__MACOSX/._foo", b"noise"),
      (".DS_Store", b"noise"),
      ("assets/._bar", b"noise"),
    ]);
    let err = parse_bundle_with_filename(&buf, "noise.zip").unwrap_err();
    assert!(
      err
        .to_string()
        .contains("Expected either manifest.json + content.template.zip")
    );
  }

  #[test]
  fn parse_bundle_snapshot_pattern_rejects_non_matching_suffixes() {
    let only_snapshot_without_json = create_zip_with_entries(&[("workspace/foo.snapshot", br#"{}"#)]);
    let parsed = parse_bundle_with_filename(&only_snapshot_without_json, "workspace.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::RawWorkspaceZip);

    let plain_json = create_zip_with_entries(&[("foo.json", br#"{}"#)]);
    let err = parse_bundle_with_filename(&plain_json, "workspace.zip").unwrap_err();
    assert!(
      err
        .to_string()
        .contains("Expected either manifest.json + content.template.zip")
    );
  }

  #[test]
  fn parse_bundle_detection_does_not_depend_on_container_extension() {
    let payload = create_zip_with_entries(&[("workspace/page.snapshot.json", VALID_SNAPSHOT_JSON)]);
    let parsed_zip = parse_bundle_with_filename(&payload, "template.zip").unwrap();
    let parsed_affine = parse_bundle_with_filename(&payload, "template.affine.zip").unwrap();
    let parsed_bs = parse_bundle_with_filename(&payload, "template.bs.zip").unwrap();

    assert_eq!(parsed_zip.format, BundleFormat::UpstreamSnapshotZip);
    assert_eq!(parsed_affine.format, BundleFormat::UpstreamSnapshotZip);
    assert_eq!(parsed_bs.format, BundleFormat::UpstreamSnapshotZip);
  }

  #[test]
  fn parse_bundle_prioritizes_internal_bundle_over_snapshot_markers() {
    let manifest = make_valid_manifest();
    let manifest_json = serde_json::to_vec(&manifest).unwrap();
    let content = b"canonical-content";
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, manifest_json.as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      ("workspace/page.snapshot.json", VALID_SNAPSHOT_JSON),
    ]);

    let parsed = parse_bundle_with_filename(&bundle, "hybrid-input.zip").unwrap();
    assert_eq!(parsed.format, BundleFormat::TemplateBundle);
    assert_eq!(parsed.content_bytes, content);
  }

  #[test]
  fn detect_template_input_format_prioritizes_internal_bundle_over_snapshot_markers() {
    let entry_names = vec![
      MANIFEST_ENTRY.to_string(),
      CANONICAL_CONTENT_ENTRY.to_string(),
      "workspace/page.snapshot.json".to_string(),
    ];

    let format = detect_template_input_format(&entry_names).unwrap();
    assert_eq!(format, TemplateInputFormat::TemplateBundle);
  }

  #[test]
  fn normalize_template_input_extracts_internal_bundle_payload() {
    let manifest = make_valid_manifest();
    let content = b"canonical-content";
    let preview = b"<svg>preview</svg>";
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      (PREVIEW_ENTRY, preview),
      ("__MACOSX/._content.template.zip", b"noise"),
    ]);

    let archive_index =
      myoxus_workspace_import::inspect_zip_bytes(&bundle, ArchiveLimits::from(TemplateBundleZipLimits::default()))
        .unwrap();
    let entry_names = archive_index.entry_names();
    let ignored_entries = archive_index.ignored_entry_names();

    let normalized = normalize_template_input(
      &bundle,
      "input.zip",
      &entry_names,
      TemplateInputFormat::TemplateBundle,
      ignored_entries,
    )
    .unwrap();

    assert_eq!(normalized.format, TemplateInputFormat::TemplateBundle);
    assert_eq!(normalized.manifest.template_id, manifest.template_id);
    assert_eq!(normalized.content_bytes, content);
    assert_eq!(normalized.preview_bytes.as_deref(), Some(preview.as_slice()));
    assert!(
      normalized
        .ignored_entries
        .iter()
        .any(|entry| entry == "__MACOSX/._content.template.zip")
    );
  }

  #[test]
  fn detect_and_normalize_pipeline_stages_are_independently_callable() {
    let manifest = make_valid_manifest();
    let content = b"canonical-content";
    let bundle = create_zip_with_entries(&[
      (MANIFEST_ENTRY, serde_json::to_vec(&manifest).unwrap().as_slice()),
      (CANONICAL_CONTENT_ENTRY, content),
      ("__MACOSX/._content.template.zip", b"noise"),
    ]);

    let detection = detect_template_format_with_limits(&bundle, TemplateBundleZipLimits::default())
      .expect("format detection should succeed for canonical bundle");
    assert_eq!(detection.format, TemplateInputFormat::TemplateBundle);
    assert!(
      detection
        .ignored_entries
        .iter()
        .any(|entry| entry == "__MACOSX/._content.template.zip")
    );

    let normalized = normalize_template_input(
      &bundle,
      "input.zip",
      &detection.entry_names,
      detection.format,
      detection.ignored_entries.clone(),
    )
    .expect("normalization should succeed from detached detection result");
    assert_eq!(normalized.manifest.template_id, manifest.template_id);
    assert_eq!(normalized.content_bytes, content);
  }

  #[test]
  fn parse_bundle_counts_ignored_noise_entries() {
    let manifest = make_valid_manifest();
    let content = b"canonical-content";
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();

      let manifest_json = serde_json::to_vec(&manifest).unwrap();
      writer.start_file(MANIFEST_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, &manifest_json).unwrap();
      writer.start_file(CANONICAL_CONTENT_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, content).unwrap();
      writer.start_file("__MACOSX/._content.template.zip", options).unwrap();
      std::io::Write::write_all(&mut writer, b"noise").unwrap();
      writer.start_file(".DS_Store", options).unwrap();
      std::io::Write::write_all(&mut writer, b"noise").unwrap();
      writer.start_file("assets/._preview.svg", options).unwrap();
      std::io::Write::write_all(&mut writer, b"noise").unwrap();
      writer.finish().unwrap();
    }

    let parsed = parse_bundle(&buf).unwrap();
    assert_eq!(parsed.ignored_entries.len(), 3);
    assert!(
      parsed
        .ignored_entries
        .iter()
        .any(|entry| entry == "__MACOSX/._content.template.zip")
    );
    assert!(parsed.ignored_entries.iter().any(|entry| entry == ".DS_Store"));
    assert!(
      parsed
        .ignored_entries
        .iter()
        .any(|entry| entry == "assets/._preview.svg")
    );
  }

  #[test]
  fn parse_bundle_no_content_returns_helpful_error() {
    // ZIP with neither manifest nor AFFiNE content
    let mut buf = Vec::new();
    {
      let cursor = Cursor::new(&mut buf);
      let mut writer = zip::ZipWriter::new(cursor);
      let options = zip::write::FileOptions::<()>::default();
      writer.start_file("random.txt", options).unwrap();
      std::io::Write::write_all(&mut writer, b"hello").unwrap();
      writer.finish().unwrap();
    }

    let result = parse_bundle(&buf);
    assert!(result.is_err());
    let err_msg = format!("{}", result.unwrap_err());
    assert!(
      err_msg.contains("template manifest") || err_msg.contains("AFFiNE content"),
      "Error should mention missing manifest/content, got: {err_msg}"
    );
  }

  #[test]
  fn parse_bundle_with_manifest_still_works() {
    // Canonical format: manifest.json + content.template.zip
    let manifest = make_valid_manifest();
    let content = b"canonical-content";
    let bundle = create_test_bundle(&manifest, content, None);
    let parsed = parse_bundle(&bundle).unwrap();
    assert_eq!(parsed.manifest.template_id, "weekly-standup");
    assert_eq!(parsed.content_bytes, content);
  }

  #[test]
  fn sanitize_slug_works() {
    assert_eq!(sanitize_slug("Hello World.zip"), "hello-world");
    assert_eq!(sanitize_slug("My Template"), "my-template");
    assert_eq!(sanitize_slug("test.affine.zip"), "test");
    assert_eq!(sanitize_slug("test.template.zip"), "test");
    assert_eq!(sanitize_slug("---"), "imported-template");
    assert_eq!(sanitize_slug("UPPER_case"), "upper-case");
  }

  #[test]
  fn export_then_parse_roundtrip() {
    let manifest = make_valid_manifest();
    let content = b"some template content data";
    let preview = b"<svg>preview</svg>";

    let exported = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();
    let parsed = parse_bundle(&exported).unwrap();

    assert_eq!(parsed.manifest.template_id, manifest.template_id);
    assert_eq!(parsed.manifest.version, manifest.version);
    assert_eq!(parsed.manifest.title, manifest.title);
    assert_eq!(parsed.content_bytes, content);
    assert_eq!(parsed.preview_bytes.as_deref(), Some(preview.as_slice()));
    assert_eq!(parsed.format, BundleFormat::TemplateBundle);
  }

  #[test]
  fn export_bundle_preserves_manifest_fields_exactly() {
    let mut manifest = make_valid_manifest();
    manifest.description = Some("Detailed description".to_string());
    manifest.category = Some("planning".to_string());
    manifest.tags = vec!["alpha".to_string(), "beta".to_string(), "gamma".to_string()];
    manifest.locale = Some("de".to_string());
    manifest.kind = Some("edgeless".to_string());
    manifest.min_server_version = Some("2.3.4".to_string());
    manifest.checksum = Some("0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef".to_string());

    let content = b"manifest-stability-content";
    let exported = create_export_bundle(&manifest, content, None, &BTreeMap::new()).unwrap();
    let parsed = parse_bundle(&exported).unwrap();

    assert_eq!(parsed.manifest.template_id, manifest.template_id);
    assert_eq!(parsed.manifest.version, manifest.version);
    assert_eq!(parsed.manifest.title, manifest.title);
    assert_eq!(parsed.manifest.description, manifest.description);
    assert_eq!(parsed.manifest.category, manifest.category);
    assert_eq!(parsed.manifest.tags, manifest.tags);
    assert_eq!(parsed.manifest.locale, manifest.locale);
    assert_eq!(parsed.manifest.kind, manifest.kind);
    assert_eq!(parsed.manifest.min_server_version, manifest.min_server_version);
    assert_eq!(parsed.manifest.checksum, manifest.checksum);
    assert_eq!(parsed.content_bytes, content);
  }

  #[test]
  fn export_bundle_preview_policy_contract() {
    let manifest = make_valid_manifest();
    let content = b"preview-policy-content";
    let preview = b"<svg>expected-preview</svg>";

    let without_preview = create_export_bundle(&manifest, content, None, &BTreeMap::new()).unwrap();
    let parsed_without_preview = parse_bundle(&without_preview).unwrap();
    assert!(parsed_without_preview.preview_bytes.is_none());
    assert_eq!(
      zip_entry_names(&without_preview),
      vec![MANIFEST_ENTRY.to_string(), CANONICAL_CONTENT_ENTRY.to_string()]
    );

    let with_preview = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();
    let parsed_with_preview = parse_bundle(&with_preview).unwrap();
    assert_eq!(parsed_with_preview.preview_bytes.as_deref(), Some(preview.as_slice()));
    assert_eq!(
      zip_entry_names(&with_preview),
      vec![
        MANIFEST_ENTRY.to_string(),
        CANONICAL_CONTENT_ENTRY.to_string(),
        PREVIEW_ENTRY.to_string(),
      ]
    );

    let preview_payload = zip_entry_payloads(&with_preview)
      .into_iter()
      .find(|(name, _)| name == PREVIEW_ENTRY)
      .map(|(_, payload)| payload)
      .expect("preview.svg entry should exist");
    assert_eq!(preview_payload, preview);
  }

  #[test]
  fn export_bundle_entry_order_is_deterministic() {
    let manifest = make_valid_manifest();
    let content = b"entry-order-content";
    let preview = b"<svg>entry-order-preview</svg>";

    let without_preview = create_export_bundle(&manifest, content, None, &BTreeMap::new()).unwrap();
    assert_eq!(
      zip_entry_names(&without_preview),
      vec![MANIFEST_ENTRY.to_string(), CANONICAL_CONTENT_ENTRY.to_string()]
    );

    let with_preview = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();
    assert_eq!(
      zip_entry_names(&with_preview),
      vec![
        MANIFEST_ENTRY.to_string(),
        CANONICAL_CONTENT_ENTRY.to_string(),
        PREVIEW_ENTRY.to_string(),
      ]
    );
  }

  #[test]
  fn export_bundle_contains_only_internal_entries() {
    let manifest = make_valid_manifest();
    let content = b"some template content data";
    let exported = create_export_bundle(&manifest, content, None, &BTreeMap::new()).unwrap();
    assert_eq!(
      zip_entry_names(&exported),
      vec![MANIFEST_ENTRY.to_string(), CANONICAL_CONTENT_ENTRY.to_string()]
    );
  }

  #[test]
  fn export_bundle_with_preview_contains_only_internal_entries() {
    let manifest = make_valid_manifest();
    let content = b"some template content data";
    let preview = b"<svg>preview</svg>";
    let exported = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();
    assert_eq!(
      zip_entry_names(&exported),
      vec![
        MANIFEST_ENTRY.to_string(),
        CANONICAL_CONTENT_ENTRY.to_string(),
        PREVIEW_ENTRY.to_string(),
      ]
    );
  }

  #[test]
  fn export_bundle_content_checksum_matches_payload_checksum() {
    let mut manifest = make_valid_manifest();
    let content = b"checksum-sensitive content payload";
    let expected_checksum = sha256_hex(content);
    manifest.checksum = Some(expected_checksum.clone());

    let exported = create_export_bundle(&manifest, content, None, &BTreeMap::new()).unwrap();
    let parsed = parse_bundle(&exported).unwrap();

    assert_eq!(parsed.content_checksum, expected_checksum);
    assert_eq!(parsed.manifest.checksum.as_deref(), Some(expected_checksum.as_str()));
    assert!(validate_content_checksum(&parsed.manifest, &parsed.content_checksum).is_ok());
  }

  #[test]
  fn export_bundle_is_semantically_stable_for_identical_inputs() {
    let manifest = make_valid_manifest();
    let content = b"some template content data";
    let preview = b"<svg>preview</svg>";

    let first = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();
    let second = create_export_bundle(&manifest, content, Some(preview), &BTreeMap::new()).unwrap();

    // Strict byte-for-byte stability is not asserted: ZIP file metadata uses current-time defaults.
    assert_eq!(zip_entry_names(&first), zip_entry_names(&second));
    assert_eq!(zip_entry_payloads(&first), zip_entry_payloads(&second));

    let parsed_first = parse_bundle(&first).unwrap();
    let parsed_second = parse_bundle(&second).unwrap();
    assert_eq!(parsed_first.manifest.template_id, parsed_second.manifest.template_id);
    assert_eq!(parsed_first.manifest.version, parsed_second.manifest.version);
    assert_eq!(parsed_first.manifest.title, parsed_second.manifest.title);
    assert_eq!(parsed_first.content_bytes, parsed_second.content_bytes);
    assert_eq!(parsed_first.preview_bytes, parsed_second.preview_bytes);
    assert_eq!(parsed_first.content_checksum, parsed_second.content_checksum);
    assert_eq!(parsed_first.format, parsed_second.format);
  }

  #[test]
  fn bundle_format_string_contract_is_stable() {
    assert_eq!(BundleFormat::TemplateBundle.as_str(), "myoxus_bundle");
    assert_eq!(
      BundleFormat::PresentationTemplateBundle.as_str(),
      "presentation_template_bundle"
    );
    assert_eq!(BundleFormat::LegacyTemplateBundle.as_str(), "legacy_myoxus_bundle");
    assert_eq!(BundleFormat::UpstreamSnapshotZip.as_str(), "upstream_snapshot_zip");
    assert_eq!(BundleFormat::RawWorkspaceZip.as_str(), "raw_workspace_zip");
  }

  fn sample_webp() -> Vec<u8> {
    // Valid 28-byte RIFF/WEBP lossless VP8L container (riff_size=20, VP8L payload=8, 1x1 pixels).
    b"RIFF\x14\x00\x00\x00WEBPVP8L\x08\x00\x00\x00\x2f\x00\x00\x00\x00\x00\x00\x00".to_vec()
  }

  fn make_valid_presentation_manifest(layouts_bytes: &[u8], master_sha: Option<String>) -> Manifest {
    Manifest {
      template_id: "myoxus-clean-16x9".to_string(),
      version: "1.0.0".to_string(),
      title: "Myoxus Clean 16:9".to_string(),
      description: Some("Clean corporate presentation template".to_string()),
      category: Some("presentations".to_string()),
      tags: vec!["presentation".to_string(), "clean".to_string()],
      locale: Some("en".to_string()),
      kind: Some("presentation".to_string()),
      schema_version: None,
      min_server_version: None,
      checksum: Some(sha256_hex(layouts_bytes)),
      preview_path: None,
      localized_contents: BTreeMap::new(),
      title_policy: None,
      purpose: None,
      localized_titles: BTreeMap::new(),
      localized_descriptions: BTreeMap::new(),
      locales: BTreeMap::new(),
      presentation: Some(PresentationTemplateManifest {
        aspect_ratio: "16:9".to_string(),
        slide_size: PresentationSlideSize {
          width: 960.0,
          height: 540.0,
        },
        theme: PresentationThemeDescriptor {
          primary_font: "Inter".to_string(),
          heading_font: Some("Inter".to_string()),
          background: "#ffffff".to_string(),
          foreground: "#111827".to_string(),
          accent: "#2563eb".to_string(),
          palette: vec!["#2563eb".to_string()],
        },
        layouts: vec![
          PresentationLayoutDescriptor {
            id: "title".to_string(),
            role: "title".to_string(),
            title: "Title Slide".to_string(),
            preview_path: "previews/title.webp".to_string(),
          },
          PresentationLayoutDescriptor {
            id: "content".to_string(),
            role: "content".to_string(),
            title: "Title & Content".to_string(),
            preview_path: "previews/content.webp".to_string(),
          },
        ],
        cover_preview: Some(PRESENTATION_COVER_PREVIEW_ENTRY.to_string()),
        default_transition: None,
        master_potx_sha256: master_sha,
      }),
      diagram: None,
    }
  }

  #[test]
  fn presentation_bundle_parses_validates_and_roundtrips_with_webp_previews_and_master_potx() {
    let layouts_bytes = b"layouts-archive-placeholder";
    let master =
      deckcraft_pptx::export_as(&deckcraft_model::Presentation::default(), "potx").expect("encode sample master");
    let manifest = make_valid_presentation_manifest(layouts_bytes, Some(sha256_hex(&master)));
    let webp = sample_webp();
    let layout_previews = BTreeMap::from([
      ("title".to_string(), webp.clone()),
      ("content".to_string(), webp.clone()),
    ]);

    let zip_bytes = create_presentation_export_bundle(&manifest, layouts_bytes, &webp, &layout_previews, Some(&master))
      .expect("build presentation bundle");

    let parsed = parse_bundle(&zip_bytes).expect("parse presentation bundle");
    assert_eq!(parsed.format, TemplateInputFormat::PresentationTemplateBundle);
    assert_eq!(parsed.manifest.kind.as_deref(), Some("presentation"));
    assert_eq!(parsed.preview_bytes.as_deref(), Some(webp.as_slice()));
    assert_eq!(parsed.layout_previews.len(), 2);
    assert_eq!(parsed.master_potx_bytes.as_deref(), Some(master.as_slice()));
    assert!(
      validate_manifest(&parsed.manifest)
        .iter()
        .all(|finding| finding.severity != ValidationSeverity::Error)
    );
    assert!(validate_content_checksum(&parsed.manifest, &parsed.content_checksum).is_ok());

    let reexported = create_export_bundle_from_parsed(&parsed).expect("re-export preserves presentation bundle");
    let reparsed = parse_bundle(&reexported).expect("re-parse re-exported presentation bundle");
    assert_eq!(reparsed.master_potx_bytes.as_deref(), Some(master.as_slice()));
    assert_eq!(reparsed.layout_previews, parsed.layout_previews);
    assert_eq!(
      presentation_layout_preview_blob_key("template-registry/previews/slug/1.0.0/abc/cover.webp", "two-column")
        .as_deref(),
      Some("template-registry/previews/slug/1.0.0/abc/layouts/two-column.webp")
    );
    assert!(
      presentation_layout_preview_blob_key("template-registry/previews/slug/1.0.0/abc/cover.webp", "../etc").is_none()
    );
  }

  #[test]
  fn presentation_bundle_rejects_path_traversal_and_non_webp_mime_spoofing() {
    let layouts_bytes = b"layouts-archive-placeholder";
    let mut bad_path_manifest = make_valid_presentation_manifest(layouts_bytes, None);
    bad_path_manifest.presentation.as_mut().unwrap().layouts[0].preview_path = "../evil.webp".to_string();
    assert!(
      validate_manifest(&bad_path_manifest)
        .iter()
        .any(|f| f.code == "INVALID_PREVIEW_PATH" && f.severity == ValidationSeverity::Error)
    );

    // Manually build a ZIP with an SVG disguised as previews/cover.webp to verify magic-byte rejection.
    let manifest = make_valid_presentation_manifest(layouts_bytes, None);
    let mut bad_zip = Vec::new();
    {
      let mut writer = zip::ZipWriter::new(Cursor::new(&mut bad_zip));
      let options = zip::write::FileOptions::<()>::default();
      writer.start_file(MANIFEST_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, &serde_json::to_vec(&manifest).unwrap()).unwrap();
      writer.start_file(PRESENTATION_LAYOUTS_ENTRY, options).unwrap();
      std::io::Write::write_all(&mut writer, layouts_bytes).unwrap();
      writer.start_file("previews/cover.webp", options).unwrap();
      std::io::Write::write_all(&mut writer, b"<svg>not webp</svg>").unwrap();
      writer.start_file("previews/title.webp", options).unwrap();
      std::io::Write::write_all(&mut writer, &sample_webp()).unwrap();
      writer.start_file("previews/content.webp", options).unwrap();
      std::io::Write::write_all(&mut writer, &sample_webp()).unwrap();
      writer.finish().unwrap();
    }
    let err = parse_bundle(&bad_zip).expect_err("non-WebP cover preview must be rejected");
    assert!(
      err.to_string().contains("INVALID_PREVIEW_MIME"),
      "unexpected error: {err}"
    );
  }

  #[test]
  fn webp_validation_rejects_oversized_pixel_bombs_and_selective_extractors_work() {
    // VP8X chunk claiming 8192x8192 canvas dimensions (> 4096 cap) must be rejected.
    let mut bomb = Vec::new();
    bomb.extend_from_slice(b"RIFF");
    bomb.extend_from_slice(&22u32.to_le_bytes());
    bomb.extend_from_slice(b"WEBPVP8X");
    bomb.extend_from_slice(&10u32.to_le_bytes());
    bomb.extend_from_slice(&[0u8; 4]); // flags
    let dim_minus_1 = 8191u32;
    bomb.extend_from_slice(&[
      (dim_minus_1 & 0xFF) as u8,
      ((dim_minus_1 >> 8) & 0xFF) as u8,
      ((dim_minus_1 >> 16) & 0xFF) as u8,
    ]);
    bomb.extend_from_slice(&[
      (dim_minus_1 & 0xFF) as u8,
      ((dim_minus_1 >> 8) & 0xFF) as u8,
      ((dim_minus_1 >> 16) & 0xFF) as u8,
    ]);
    assert_eq!(
      webp_dimensions(&bomb),
      None,
      "VP8X without image chunk or > 4096px must be rejected"
    );
    assert!(!is_valid_webp(&bomb), "WebP > 4096px must fail closed");

    // VP8X claiming 16x16 canvas while wrapping a 16384x16384 VP8L bitstream must fail closed.
    let mut mismatch_bomb = Vec::new();
    let vp8l_payload_size: u32 = 8;
    let riff_size: u32 = 4 + (8 + 10) + (8 + vp8l_payload_size);
    mismatch_bomb.extend_from_slice(b"RIFF");
    mismatch_bomb.extend_from_slice(&riff_size.to_le_bytes());
    mismatch_bomb.extend_from_slice(b"WEBPVP8X");
    mismatch_bomb.extend_from_slice(&10u32.to_le_bytes());
    mismatch_bomb.extend_from_slice(&[0u8; 4]); // flags
    mismatch_bomb.extend_from_slice(&[15, 0, 0, 15, 0, 0]); // 16x16 canvas
    mismatch_bomb.extend_from_slice(b"VP8L");
    mismatch_bomb.extend_from_slice(&vp8l_payload_size.to_le_bytes());
    let huge_bits: u32 = 0x3FFF | (0x3FFF << 14); // 16384x16384
    mismatch_bomb.push(0x2F);
    mismatch_bomb.extend_from_slice(&huge_bits.to_le_bytes());
    mismatch_bomb.extend_from_slice(&[0u8; 3]);
    assert!(
      !is_valid_webp(&mismatch_bomb),
      "VP8X wrapping oversized VP8L sub-chunk must fail closed"
    );

    // Selective extractors read only requested entries from presentation bundles.
    let layouts_bytes = b"layouts-archive-placeholder";
    let master =
      deckcraft_pptx::export_as(&deckcraft_model::Presentation::default(), "potx").expect("encode sample master");
    let manifest = make_valid_presentation_manifest(layouts_bytes, Some(sha256_hex(&master)));
    let webp = sample_webp();
    let layout_previews = BTreeMap::from([
      ("title".to_string(), webp.clone()),
      ("content".to_string(), webp.clone()),
    ]);
    let zip_bytes = create_presentation_export_bundle(&manifest, layouts_bytes, &webp, &layout_previews, Some(&master))
      .expect("build presentation bundle");
    let limits = TemplateBundleZipLimits::default();
    let (m, l) = extract_presentation_layouts_payload_from_bundle(&zip_bytes, limits).expect("selective layouts");
    assert_eq!(m.template_id, manifest.template_id);
    assert_eq!(l, layouts_bytes);
    assert_eq!(
      extract_bundle_preview_entry(&zip_bytes, None, limits).expect("selective cover"),
      Some(webp.clone())
    );
    assert_eq!(
      extract_bundle_preview_entry(&zip_bytes, Some("title"), limits).expect("selective layout"),
      Some(webp)
    );
    assert_eq!(
      extract_bundle_preview_entry(&zip_bytes, Some("cover"), limits).expect("undeclared layout returns None"),
      None
    );
    assert_eq!(
      extract_presentation_master_potx_entry(&zip_bytes, limits).expect("selective master"),
      Some(master)
    );
  }

  fn sample_static_svg() -> Vec<u8> {
    br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 80" width="120" height="80"><rect x="4" y="4" width="112" height="72" rx="8" fill="#e2e8f0" stroke="#334155" stroke-width="2"/><circle cx="32" cy="40" r="10" fill="#2563eb"/><rect x="64" y="28" width="36" height="24" rx="4" fill="#10b981"/></svg>"##.to_vec()
  }

  fn sample_mermaid_source() -> Vec<u8> {
    b"flowchart LR\n  Start([Submit]) --> Review{Budget Check}\n  Review -->|Approved| Store[(Audit DB)]\n  Review -->|Revise| Start\n".to_vec()
  }

  fn sample_bpmn_source() -> Vec<u8> {
    br#"<?xml version="1.0" encoding="UTF-8"?>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL" xmlns:bpmndi="http://www.omg.org/spec/BPMN/20100524/DI" id="Defs_1" targetNamespace="http://myoxus.local/bpmn">
  <bpmn:process id="Process_1" isExecutable="false">
    <bpmn:startEvent id="StartEvent_1" name="Start"/>
    <bpmn:task id="Task_1" name="Review"/>
    <bpmn:endEvent id="EndEvent_1" name="Done"/>
    <bpmn:sequenceFlow id="Flow_1" sourceRef="StartEvent_1" targetRef="Task_1"/>
    <bpmn:sequenceFlow id="Flow_2" sourceRef="Task_1" targetRef="EndEvent_1"/>
  </bpmn:process>
</bpmn:definitions>"#
      .to_vec()
  }

  fn make_valid_diagram_manifest(
    slug: &str,
    format: DiagramTemplateFormat,
    entries: Vec<DiagramTemplateEntry>,
    cover_bytes: Option<&[u8]>,
  ) -> Manifest {
    let mut manifest = Manifest {
      template_id: slug.to_string(),
      version: "1.0.0".to_string(),
      title: format!("Starter {} Templates", format.as_str()),
      description: Some("Managed starter diagram bundle".to_string()),
      category: Some("diagrams".to_string()),
      tags: vec!["diagram".to_string(), format.as_str().to_string()],
      locale: Some("en".to_string()),
      kind: Some("diagram".to_string()),
      schema_version: Some(1),
      min_server_version: None,
      checksum: None,
      preview_path: cover_bytes.map(|_| DIAGRAM_COVER_PREVIEW_ENTRY.to_string()),
      localized_contents: BTreeMap::new(),
      title_policy: None,
      purpose: None,
      localized_titles: BTreeMap::from([("de".to_string(), "Diagramm-Vorlagen".to_string())]),
      localized_descriptions: BTreeMap::from([("de".to_string(), "Verwaltetes Vorlagenpaket".to_string())]),
      locales: BTreeMap::new(),
      presentation: None,
      diagram: Some(DiagramTemplateManifest {
        format,
        templates: entries,
      }),
    };
    manifest.checksum = compute_diagram_bundle_checksum(&manifest, cover_bytes);
    manifest
  }

  #[test]
  fn diagram_bundle_mermaid_and_bpmn_roundtrip_and_compression_independent_checksum() {
    let mmd = sample_mermaid_source();
    let svg = sample_static_svg();
    let mmd_entry = DiagramTemplateEntry {
      id: "approval-flow".to_string(),
      diagram_type: "flowchart".to_string(),
      category: DiagramTemplateCategory::Processes,
      complexity: DiagramTemplateComplexity::Starter,
      title: "Approval Flow".to_string(),
      description: "Clean single-decision approval workflow.".to_string(),
      locales: BTreeMap::from([(
        "de".to_string(),
        DiagramTemplateLocaleOverride {
          title: "Freigabeprozess".to_string(),
          description: Some("Klarer Freigabeablauf.".to_string()),
        },
      )]),
      tags: vec!["approval".to_string(), "workflow".to_string()],
      source_path: "templates/approval-flow.mmd".to_string(),
      source_sha256: sha256_hex(&mmd),
      preview_path: Some("previews/approval-flow.svg".to_string()),
      preview_sha256: Some(sha256_hex(&svg)),
    };
    let manifest = make_valid_diagram_manifest(
      "myoxus-mermaid-test",
      DiagramTemplateFormat::Mermaid,
      vec![mmd_entry],
      Some(&svg),
    );
    let sources = BTreeMap::from([("approval-flow".to_string(), mmd.clone())]);
    let previews = BTreeMap::from([("approval-flow".to_string(), svg.clone())]);

    let deflated_zip =
      create_diagram_export_bundle(&manifest, &sources, &previews, Some(&svg)).expect("export mermaid diagram bundle");
    let parsed_deflated = parse_bundle(&deflated_zip).expect("parse deflated diagram bundle");
    assert_eq!(parsed_deflated.format, TemplateInputFormat::DiagramTemplateBundle);
    assert_eq!(parsed_deflated.format.as_str(), "diagram_template_bundle");
    assert_eq!(parsed_deflated.diagram_sources.get("approval-flow"), Some(&mmd));
    assert_eq!(parsed_deflated.diagram_previews.get("approval-flow"), Some(&svg));
    assert_eq!(parsed_deflated.preview_bytes.as_deref(), Some(svg.as_slice()));
    assert!(
      validate_manifest(&parsed_deflated.manifest)
        .iter()
        .all(|f| f.severity != ValidationSeverity::Error)
    );
    assert!(validate_content_checksum(&parsed_deflated.manifest, &parsed_deflated.content_checksum).is_ok());

    // Re-pack with Stored compression (different raw ZIP bytes) and verify content_checksum stays identical.
    let manifest_bytes = serde_json::to_vec(&manifest).unwrap();
    let stored_zip = create_zip_with_entries_and_options(
      &[
        (MANIFEST_ENTRY, manifest_bytes.as_slice()),
        ("templates/approval-flow.mmd", mmd.as_slice()),
        ("previews/approval-flow.svg", svg.as_slice()),
        (DIAGRAM_COVER_PREVIEW_ENTRY, svg.as_slice()),
      ],
      zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored),
    );
    assert_ne!(deflated_zip, stored_zip);
    let parsed_stored = parse_bundle(&stored_zip).expect("parse stored diagram bundle");
    assert_eq!(parsed_stored.content_checksum, parsed_deflated.content_checksum);
    assert!(validate_content_checksum(&parsed_stored.manifest, &parsed_stored.content_checksum).is_ok());

    // Selective extraction reads source and preview directly from the canonical ZIP.
    let limits = TemplateBundleZipLimits::default();
    let extracted_src = extract_diagram_entry_from_bundle(&deflated_zip, "approval-flow", false, limits)
      .expect("extract source")
      .expect("source present");
    assert_eq!(extracted_src.format, DiagramTemplateFormat::Mermaid);
    assert_eq!(extracted_src.bytes, mmd);
    let extracted_prev = extract_diagram_entry_from_bundle(&deflated_zip, "approval-flow", true, limits)
      .expect("extract preview")
      .expect("preview present");
    assert_eq!(extracted_prev.bytes, svg);
    assert_eq!(
      extract_bundle_preview_entry(&deflated_zip, None, limits).expect("extract cover"),
      Some(svg)
    );

    // BPMN bundle without optional previews parses and roundtrips cleanly.
    let bpmn = sample_bpmn_source();
    let bpmn_entry = DiagramTemplateEntry {
      id: "bpmn-approval".to_string(),
      diagram_type: "bpmn".to_string(),
      category: DiagramTemplateCategory::Processes,
      complexity: DiagramTemplateComplexity::Starter,
      title: "Approval Process".to_string(),
      description: "Simple BPMN 2.0 approval flow.".to_string(),
      locales: BTreeMap::new(),
      tags: vec!["bpmn".to_string()],
      source_path: "templates/bpmn-approval.bpmn".to_string(),
      source_sha256: sha256_hex(&bpmn),
      preview_path: None,
      preview_sha256: None,
    };
    let bpmn_manifest =
      make_valid_diagram_manifest("myoxus-bpmn-test", DiagramTemplateFormat::Bpmn, vec![bpmn_entry], None);
    let bpmn_zip = create_diagram_export_bundle(
      &bpmn_manifest,
      &BTreeMap::from([("bpmn-approval".to_string(), bpmn.clone())]),
      &BTreeMap::new(),
      None,
    )
    .expect("export bpmn bundle");
    let parsed_bpmn = parse_bundle(&bpmn_zip).expect("parse bpmn bundle");
    assert_eq!(parsed_bpmn.format, TemplateInputFormat::DiagramTemplateBundle);
    assert!(parsed_bpmn.preview_bytes.is_none());
    let reexported_bpmn = create_export_bundle_from_parsed(&parsed_bpmn).expect("reexport bpmn bundle");
    assert_eq!(
      parse_bundle(&reexported_bpmn)
        .unwrap()
        .diagram_sources
        .get("bpmn-approval"),
      Some(&bpmn)
    );
    assert!(
      extract_diagram_entry_from_bundle(&bpmn_zip, "bpmn-approval", true, limits)
        .expect("missing optional preview is Ok(None)")
        .is_none()
    );
    assert_eq!(normalize_diagram_type("flowchart-elk"), "flowchart");
    assert_eq!(normalize_diagram_type("stateDiagram"), "stateDiagram-v2");
    assert_eq!(normalize_diagram_type("classDiagram-v2"), "classDiagram");
  }

  #[test]
  fn diagram_bundle_rejects_xxe_unsafe_svg_path_traversal_and_checksum_mismatch() {
    // 1. BPMN XXE rejection
    let xxe_bpmn = br#"<?xml version="1.0"?>
<!DOCTYPE foo [<!ENTITY xxe SYSTEM "file:///etc/passwd">]>
<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"/></bpmn:definitions>"#;
    let err = validate_bpmn_source(xxe_bpmn).expect_err("XXE BPMN must fail");
    assert!(err.to_string().contains("INVALID_BPMN_XXE"), "{err}");

    // 2. Active SVG preview rejections
    for (case, payload) in [
      ("script", br#"<svg xmlns="http://www.w3.org/2000/svg"><script>alert(1)</script></svg>"#.as_slice()),
      ("onload", br#"<svg xmlns="http://www.w3.org/2000/svg" onload="alert(1)"><rect width="10" height="10"/></svg>"#.as_slice()),
      ("javascript-href", br#"<svg xmlns="http://www.w3.org/2000/svg"><a href="javascript:alert(1)"><rect width="10" height="10"/></a></svg>"#.as_slice()),
      ("external-href", br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="https://evil.example/a.png" width="10" height="10"/></svg>"#.as_slice()),
    ] {
      let err = validate_static_svg_preview(payload).expect_err(&format!("unsafe SVG case {case} must fail"));
      assert!(err.to_string().contains("UNSAFE_PREVIEW_SVG"), "case {case}: {err}");
    }

    // 3. Path traversal & mismatched checksum rejection in diagram bundle ZIP
    let mmd = sample_mermaid_source();
    let mut bad_path_manifest = make_valid_diagram_manifest(
      "bad-diagram-path",
      DiagramTemplateFormat::Mermaid,
      vec![DiagramTemplateEntry {
        id: "escape".to_string(),
        diagram_type: "flowchart".to_string(),
        category: DiagramTemplateCategory::Processes,
        complexity: DiagramTemplateComplexity::Starter,
        title: "Escape".to_string(),
        description: "Traversal test".to_string(),
        locales: BTreeMap::new(),
        tags: vec![],
        source_path: "../escape.mmd".to_string(),
        source_sha256: sha256_hex(&mmd),
        preview_path: None,
        preview_sha256: None,
      }],
      None,
    );
    assert!(
      validate_manifest(&bad_path_manifest)
        .iter()
        .any(|f| f.code == "INVALID_SOURCE_PATH" && f.severity == ValidationSeverity::Error)
    );

    bad_path_manifest.diagram.as_mut().unwrap().templates[0].source_path = "templates/escape.mmd".to_string();
    bad_path_manifest.diagram.as_mut().unwrap().templates[0].source_sha256 = "0".repeat(64);
    let mismatch_zip = create_zip_with_entries(&[
      (
        MANIFEST_ENTRY,
        serde_json::to_vec(&bad_path_manifest).unwrap().as_slice(),
      ),
      ("templates/escape.mmd", mmd.as_slice()),
    ]);
    let err = parse_bundle(&mismatch_zip).expect_err("checksum mismatch must fail");
    assert!(err.to_string().contains("CHECKSUM_MISMATCH"), "{err}");
  }

  #[test]
  fn static_svg_preview_rejects_css_entity_pi_animation_and_url_bypasses_while_allowing_dark_media_style() {
    let valid_dual_theme = br##"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 120 80" width="120" height="80"><defs><linearGradient id="grad"><stop offset="0%" stop-color="#fff"/><stop offset="100%" stop-color="#e2e8f0"/></linearGradient><circle id="dot" cx="16" cy="16" r="4"/></defs><style>@media (prefers-color-scheme: dark) { .s { stroke: #60a5fa; } } .box { fill: url(#grad); }</style><rect class="s box" x="4" y="4" width="112" height="72" stroke="#334155"/><use href="#dot"/></svg>"##;
    validate_static_svg_preview(valid_dual_theme)
      .expect("dual-theme SVG with @media prefers-color-scheme and local #fragment URLs must pass");

    for (case, payload) in [
      (
        "style-import-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@import url(https://evil.example/a.css);</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-import-string",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@import "https://evil.example/a.css";</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-external-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect{fill:url(https://evil.example/x.svg#p)}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-protocol-relative-spaced-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect{fill:url(  //evil.example/x )}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-cdata-external-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style><![CDATA[rect{fill:url(https://evil.example/cdata)}]]></style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-entity-import",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>@imp&#x6f;rt "https://evil.example/a.css";</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-expression",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>rect{width:expression(alert(1))}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "entity-encoded-javascript-href",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><use href="&#106;avascript:alert(1)"/></svg>"#.as_slice(),
      ),
      (
        "entity-encoded-https-xlink-href",
        br#"<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" width="10" height="10"><image xlink:href="&#104;ttps://evil.example/a.png" width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "xml-stylesheet-pi",
        br#"<?xml-stylesheet type="text/css" href="https://evil.example/a.css"?><svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "anchor-element",
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><a href="#local"><rect width="10" height="10"/></a></svg>"##.as_slice(),
      ),
      (
        "animate-element",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"><animate attributeName="x" from="0" to="10" dur="1s"/></rect></svg>"#.as_slice(),
      ),
      (
        "animatemotion-element",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"><animateMotion path="M0,0 L10,10" dur="1s"/></rect></svg>"#.as_slice(),
      ),
      (
        "animatetransform-element",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"><animateTransform attributeName="transform" type="rotate" from="0" to="360" dur="1s"/></rect></svg>"#.as_slice(),
      ),
      (
        "set-element",
        br##"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect width="10" height="10"><set attributeName="fill" to="#000"/></rect></svg>"##.as_slice(),
      ),
      (
        "handler-element",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><handler/></svg>"#.as_slice(),
      ),
      (
        "fill-external-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect fill="url(https://evil.example/p.svg#g)" width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "fill-spaced-protocol-relative-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect fill="url(  //evil.example/p )" width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-attr-spaced-https-url",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><rect style="fill: url(  https://evil.example/p );" width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-comment-string-differential",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>.a{--x:"/*"}svg{background-image:url("https://evil.example/x.png")}.b{--y:"*/"}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-css-comment",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>/* note */ rect{fill:#000}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-image-set",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>svg{background-image:image-set("https://evil.example/x.png" 1x)}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-webkit-image-set",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>svg{background-image:-webkit-image-set("https://evil.example/x.png" 1x)}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-css-image-fn",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>svg{background-image:image("https://evil.example/x.png")}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
      (
        "style-cross-fade",
        br#"<svg xmlns="http://www.w3.org/2000/svg" width="10" height="10"><style>svg{background-image:cross-fade("https://evil.example/x.png", #fff)}</style><rect width="10" height="10"/></svg>"#.as_slice(),
      ),
    ] {
      let err = validate_static_svg_preview(payload)
        .expect_err(&format!("unsafe SVG bypass case '{case}' must be rejected"));
      assert!(err.to_string().contains("UNSAFE_PREVIEW_SVG"), "case '{case}': {err}");
    }
  }

  #[test]
  fn bpmn_validator_rejects_truncated_multi_root_fake_namespace_and_malformed_child_attrs() {
    for (case, payload) in [
      (
        "truncated-xml",
        br#"<?xml version="1.0"?><bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1">"#.as_slice(),
      ),
      (
        "trailing-empty-second-root",
        br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"/></bpmn:definitions><extra/>"#.as_slice(),
      ),
      (
        "trailing-start-second-root",
        br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"/></bpmn:definitions><extra></extra>"#.as_slice(),
      ),
      (
        "fake-target-namespace-only",
        br#"<definitions targetNamespace="http://www.omg.org/spec/BPMN/20100524/MODEL"><process id="P1"/></definitions>"#.as_slice(),
      ),
      (
        "duplicate-child-attr",
        br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1" id="P2"/></bpmn:definitions>"#.as_slice(),
      ),
      (
        "malformed-child-attr",
        br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"><bpmn:task broken/></bpmn:process></bpmn:definitions>"#.as_slice(),
      ),
      (
        "trailing-root-text",
        br#"<bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"/></bpmn:definitions>garbage"#.as_slice(),
      ),
      (
        "leading-root-cdata",
        br#"<![CDATA[x]]><bpmn:definitions xmlns:bpmn="http://www.omg.org/spec/BPMN/20100524/MODEL"><bpmn:process id="P1"/></bpmn:definitions>"#.as_slice(),
      ),
    ] {
      let err = validate_bpmn_source(payload).expect_err(&format!("BPMN case '{case}' must fail"));
      assert!(err.to_string().contains("INVALID_BPMN_XML"), "case '{case}': {err}");
    }
  }

  #[test]
  fn diagram_bundle_reserves_cover_preview_caps_template_id_and_defaults_to_512_zip_entries() {
    assert_eq!(TemplateBundleZipLimits::default().max_entries, 512);

    let max_id = "a".repeat(MAX_DIAGRAM_TEMPLATE_ID_LEN);
    let over_id = "a".repeat(MAX_DIAGRAM_TEMPLATE_ID_LEN + 1);
    assert!(is_valid_diagram_template_id(&max_id));
    assert!(!is_valid_diagram_template_id(&over_id));

    let mmd = sample_mermaid_source();
    let svg = sample_static_svg();

    // Template entry claiming reserved `previews/cover.svg` must be rejected in manifest, parse, and export.
    let cover_claim_entry = DiagramTemplateEntry {
      id: "approval-flow".to_string(),
      diagram_type: "flowchart".to_string(),
      category: DiagramTemplateCategory::Processes,
      complexity: DiagramTemplateComplexity::Starter,
      title: "Approval Flow".to_string(),
      description: "Attempts to claim cover path".to_string(),
      locales: BTreeMap::new(),
      tags: vec![],
      source_path: "templates/approval-flow.mmd".to_string(),
      source_sha256: sha256_hex(&mmd),
      preview_path: Some(DIAGRAM_COVER_PREVIEW_ENTRY.to_string()),
      preview_sha256: Some(sha256_hex(&svg)),
    };
    let manifest_claim_cover = make_valid_diagram_manifest(
      "myoxus-cover-claim",
      DiagramTemplateFormat::Mermaid,
      vec![cover_claim_entry],
      None,
    );
    assert!(
      validate_manifest(&manifest_claim_cover)
        .iter()
        .any(|f| f.code == "INVALID_PREVIEW_PATH" && f.severity == ValidationSeverity::Error),
      "validate_manifest must reject template previewPath == previews/cover.svg"
    );
    let claim_zip = create_zip_with_entries(&[
      (
        MANIFEST_ENTRY,
        serde_json::to_vec(&manifest_claim_cover).unwrap().as_slice(),
      ),
      ("templates/approval-flow.mmd", mmd.as_slice()),
      (DIAGRAM_COVER_PREVIEW_ENTRY, svg.as_slice()),
    ]);
    let parse_err =
      parse_bundle(&claim_zip).expect_err("parse_bundle must reject reserved previews/cover.svg on entry");
    assert!(parse_err.to_string().contains("INVALID_PREVIEW_PATH"), "{parse_err}");
    let export_err = create_diagram_export_bundle(
      &manifest_claim_cover,
      &BTreeMap::from([("approval-flow".to_string(), mmd.clone())]),
      &BTreeMap::from([("approval-flow".to_string(), svg.clone())]),
      None,
    )
    .expect_err("create_diagram_export_bundle must reject reserved previews/cover.svg on entry");
    assert!(export_err.to_string().contains("INVALID_PREVIEW_PATH"), "{export_err}");

    // Custom manifest.preview_path collision must also be rejected across manifest, parse, extract, and export.
    let custom_cover_entry = DiagramTemplateEntry {
      id: "approval-flow".to_string(),
      diagram_type: "flowchart".to_string(),
      category: DiagramTemplateCategory::Processes,
      complexity: DiagramTemplateComplexity::Starter,
      title: "Approval Flow".to_string(),
      description: "Collides with custom bundle cover".to_string(),
      locales: BTreeMap::new(),
      tags: vec![],
      source_path: "templates/approval-flow.mmd".to_string(),
      source_sha256: sha256_hex(&mmd),
      preview_path: Some("previews/custom-cover.svg".to_string()),
      preview_sha256: Some(sha256_hex(&svg)),
    };
    let mut custom_cover_manifest = make_valid_diagram_manifest(
      "myoxus-custom-cover-claim",
      DiagramTemplateFormat::Mermaid,
      vec![custom_cover_entry.clone()],
      Some(svg.as_slice()),
    );
    custom_cover_manifest.preview_path = Some("previews/custom-cover.svg".to_string());
    assert!(
      validate_manifest(&custom_cover_manifest)
        .iter()
        .any(|f| f.code == "INVALID_PREVIEW_PATH" && f.severity == ValidationSeverity::Error),
      "validate_manifest must reject entry previewPath colliding with manifest.preview_path"
    );
    let custom_claim_zip = create_zip_with_entries(&[
      (
        MANIFEST_ENTRY,
        serde_json::to_vec(&custom_cover_manifest).unwrap().as_slice(),
      ),
      ("templates/approval-flow.mmd", mmd.as_slice()),
      ("previews/custom-cover.svg", svg.as_slice()),
    ]);
    let custom_parse_err =
      parse_bundle(&custom_claim_zip).expect_err("parse_bundle must reject custom cover preview collision");
    assert!(
      custom_parse_err.to_string().contains("INVALID_PREVIEW_PATH"),
      "{custom_parse_err}"
    );
    let custom_extract_err = extract_diagram_entry_from_bundle(
      &custom_claim_zip,
      "approval-flow",
      true,
      TemplateBundleZipLimits::default(),
    )
    .expect_err("extract_diagram_entry_from_bundle must reject custom cover preview collision");
    assert!(
      custom_extract_err.to_string().contains("INVALID_PREVIEW_PATH"),
      "{custom_extract_err}"
    );
    let custom_export_err = create_diagram_export_bundle(
      &custom_cover_manifest,
      &BTreeMap::from([(custom_cover_entry.id.clone(), mmd.clone())]),
      &BTreeMap::from([(custom_cover_entry.id, svg.clone())]),
      Some(svg.as_slice()),
    )
    .expect_err("create_diagram_export_bundle must reject custom cover preview collision");
    assert!(
      custom_export_err.to_string().contains("INVALID_PREVIEW_PATH"),
      "{custom_export_err}"
    );

    // Entry ID > 128 bytes must fail validate_manifest, parse_bundle, and selective extraction.
    let long_id_entry = DiagramTemplateEntry {
      id: over_id.clone(),
      diagram_type: "flowchart".to_string(),
      category: DiagramTemplateCategory::Processes,
      complexity: DiagramTemplateComplexity::Starter,
      title: "Overlong ID".to_string(),
      description: "ID exceeds 128 chars".to_string(),
      locales: BTreeMap::new(),
      tags: vec![],
      source_path: "templates/short-name.mmd".to_string(),
      source_sha256: sha256_hex(&mmd),
      preview_path: None,
      preview_sha256: None,
    };
    let long_id_manifest = make_valid_diagram_manifest(
      "myoxus-long-id",
      DiagramTemplateFormat::Mermaid,
      vec![long_id_entry],
      None,
    );
    assert!(
      validate_manifest(&long_id_manifest)
        .iter()
        .any(|f| f.code == "INVALID_DIAGRAM_TEMPLATE_ID" && f.severity == ValidationSeverity::Error),
      "validate_manifest must reject diagram template id > 128 bytes"
    );
    let long_id_zip = create_zip_with_entries(&[
      (
        MANIFEST_ENTRY,
        serde_json::to_vec(&long_id_manifest).unwrap().as_slice(),
      ),
      ("templates/short-name.mmd", mmd.as_slice()),
    ]);
    let err = parse_bundle(&long_id_zip).expect_err("parse_bundle must reject diagram template id > 128 bytes");
    assert!(err.to_string().contains("INVALID_DIAGRAM_TEMPLATE_ID"), "{err}");
    let extract_err =
      extract_diagram_entry_from_bundle(&long_id_zip, &over_id, false, TemplateBundleZipLimits::default())
        .expect_err("extract_diagram_entry_from_bundle must reject id > 128 bytes");
    assert!(extract_err.to_string().contains("INVALID_TEMPLATE_ID"), "{extract_err}");
  }
}
