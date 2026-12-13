// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-time OKF representation of native facts and retained import declarations.
//! This module never persists frontmatter or infers production/verification from ACLs.

use myoxus_domain::entities::{DocumentMetadataProjection, DocumentMetadataSource, DocumentOkfStatus};
use myoxus_domain::workspace_tags::WorkspaceTag;
use serde::Serialize;
use serde_json::{Map, Value, json};
use uuid::Uuid;

#[derive(Debug, Clone)]
pub struct OkfReadContext {
  pub workspace_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub imported_properties: Map<String, Value>,
  pub metadata: DocumentMetadataProjection,
  pub status_mapping: Option<DocumentOkfStatus>,
  pub tags: Vec<WorkspaceTag>,
  pub markdown_references: Option<crate::markdown::MarkdownReferenceLookup>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub struct OkfProjection {
  pub frontmatter: Map<String, Value>,
  pub retained_frontmatter: Map<String, Value>,
  pub retrieval_reference: String,
  /// Identifies the native metadata projection, independently of Yjs content and catalog revisions.
  pub metadata_revision: i64,
  pub metadata_projection_version: String,
  pub tags: Vec<OkfTag>,
  pub diagnostics: Vec<&'static str>,
  #[serde(skip)]
  declared_keys: std::collections::HashSet<String>,
  #[serde(skip)]
  attachment_sources: std::collections::HashSet<(String, String)>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct OkfTag {
  pub id: Uuid,
  pub label: String,
}

/// Read structured imported OKF frontmatter declarations from `docs.meta`
/// (`docs.meta.okf`, falling back to legacy `docs.meta.obsidian.properties`).
pub fn imported_declarations_from_meta(meta: &Value) -> Map<String, Value> {
  crate::doc::custom_properties::read_imported_okf_declarations(meta)
}

/// Optional server facts supplied when projecting an OKF v0.3 concept document
/// for bundle export (`project_for_bundle`).
#[derive(Debug, Clone, Default)]
pub struct OkfBundleProjectionOptions {
  /// Latest or active named version label projected into `x-myoxus-version`.
  pub current_version_label: Option<String>,
}

impl OkfProjection {
  pub fn diagnostic(&mut self, code: &'static str) {
    if self.diagnostics.len() < 32 && !self.diagnostics.contains(&code) {
      self.diagnostics.push(code);
    }
  }

  pub fn markdown(&self, body: &str) -> Result<String, myoxus_okf::FrontmatterError> {
    myoxus_okf::compose_markdown(&self.frontmatter, body)
  }

  fn canonical(&mut self, key: &str, value: Value) {
    if let Some(declared) = self.frontmatter.insert(key.to_owned(), value.clone())
      && self.declared_keys.contains(key)
      && declared != value
    {
      // Multiple enrichment passes must retain the original import declaration.
      self.retained_frontmatter.entry(key.to_owned()).or_insert(declared);
      self.diagnostic("declaration_superseded");
    }
  }
}

fn nonempty(value: Option<&Value>) -> Option<&str> {
  value.and_then(Value::as_str).filter(|value| !value.trim().is_empty())
}

pub fn projected_type(metadata: &DocumentMetadataProjection, properties: &Map<String, Value>) -> String {
  let native = metadata.fields.iter().find(|field| field.key == "documentType");
  let key = native
    .and_then(|field| field.reference.as_ref())
    .map(|reference| reference.key.as_str())
    .filter(|key| !key.trim().is_empty());
  let declared = nonempty(properties.get("type"));
  if native.is_some_and(|field| field.source == DocumentMetadataSource::Document) {
    key.or(declared).unwrap_or("Document").to_owned()
  } else {
    declared.or(key).unwrap_or("Document").to_owned()
  }
}

/// Pure projection; source authorization and enrichment are performed separately.
pub fn project(context: &OkfReadContext, description: Option<String>, citations: &[(String, Value)]) -> OkfProjection {
  let mut output = OkfProjection {
    frontmatter: context.imported_properties.clone(),
    retained_frontmatter: Map::new(),
    retrieval_reference: format!("myoxus://{}/{}", context.workspace_id, context.external_id),
    metadata_revision: context.metadata.metadata_revision,
    metadata_projection_version: context.metadata.projection_version.clone(),
    tags: context
      .tags
      .iter()
      .map(|tag| OkfTag {
        id: tag.id,
        label: tag.name.clone(),
      })
      .collect(),
    diagnostics: Vec::new(),
    declared_keys: context.imported_properties.keys().cloned().collect(),
    attachment_sources: std::collections::HashSet::new(),
  };
  output.canonical(
    "type",
    json!(projected_type(&context.metadata, &context.imported_properties)),
  );
  output.canonical("title", json!(context.title));
  output.canonical(
    "tags",
    json!(output.tags.iter().map(|tag| &tag.label).collect::<Vec<_>>()),
  );
  let explicit_status = context
    .metadata
    .fields
    .iter()
    .find(|field| field.key == "status")
    .is_some_and(|field| field.source == DocumentMetadataSource::Document);
  let imported_status = nonempty(context.imported_properties.get("status"))
    .filter(|status| matches!(*status, "draft" | "stable" | "deprecated"));
  let mapping = context.status_mapping.map(DocumentOkfStatus::as_str);
  let status = if explicit_status {
    mapping.or(imported_status)
  } else {
    imported_status.or(mapping)
  }
  .unwrap_or("stable");
  output.canonical("status", json!(status));
  let deadline = context
    .metadata
    .fields
    .iter()
    .filter(|field| matches!(field.key.as_str(), "reviewDueAt" | "validUntil"))
    .filter_map(|field| field.timestamp_value)
    .min();
  if let Some(deadline) = deadline {
    output.canonical("stale_after", json!(deadline.to_rfc3339()));
  } else if output.frontmatter.get("stale_after").is_some_and(|value| {
    value
      .as_str()
      .is_none_or(|value| !myoxus_okf::is_valid_okf_date_or_datetime(value))
  }) {
    if let Some(value) = output.frontmatter.remove("stale_after") {
      output.retained_frontmatter.insert("stale_after".into(), value);
    }
    output.diagnostic("invalid_stale_after_declaration");
  }
  if nonempty(output.frontmatter.get("description")).is_none() {
    if let Some(description) = description {
      output.canonical("description", json!(description));
      output.diagnostic("description_derived_from_content");
    }
  }
  if nonempty(output.frontmatter.get("resource")).is_none() {
    output.diagnostic("underlying_resource_unknown");
  }
  if let Some(value) = output.frontmatter.get("generated")
    && nonempty(value.get("by")).is_none()
  {
    let value = output.frontmatter.remove("generated").expect("present declaration");
    output.retained_frontmatter.insert("generated".into(), value);
    output.diagnostic("producer_declaration_missing_by");
  }
  if let Some(value) = output
    .frontmatter
    .get("verified")
    .filter(|value| value.is_object())
    .cloned()
  {
    output.frontmatter.insert("verified".into(), json!([value]));
  }
  if let Some(generated) = output.frontmatter.get("generated")
    && generated.get("at").is_some_and(|at| {
      at.as_str()
        .is_none_or(|at| !myoxus_okf::is_valid_okf_date_or_datetime(at))
    })
  {
    output.diagnostic("noncanonical_generation_timestamp");
  }
  if let Some(verified) = output.frontmatter.get("verified")
    && verified.as_array().is_none_or(|events| {
      events.iter().any(|event| {
        nonempty(event.get("by")).is_none()
          || event
            .get("at")
            .and_then(Value::as_str)
            .is_none_or(|at| !myoxus_okf::is_valid_okf_date_or_datetime(at))
      })
    })
  {
    output.diagnostic("noncanonical_verification_declaration");
  }
  let mut sources = match output.frontmatter.get("sources") {
    Some(Value::Array(values)) => values.clone(),
    Some(_) => {
      output.diagnostic("noncanonical_sources_declaration");
      Vec::new()
    }
    None => Vec::new(),
  };
  let mut declared_ids = std::collections::HashMap::new();
  sources.retain(|source| {
    if nonempty(source.get("resource")).is_none() {
      output.diagnostic("noncanonical_sources_declaration");
    }
    let Some(id) = nonempty(source.get("id")) else {
      return true;
    };
    if let Some(previous) = declared_ids.get(id) {
      if previous != &source["resource"] {
        output.diagnostic("source_declaration_conflict");
      }
      // The first explicit ID wins; canonical() retains the full imported list.
      return false;
    }
    declared_ids.insert(id.to_owned(), source["resource"].clone());
    true
  });
  for (label, reference) in citations {
    let resource = match reference["type"].as_str() {
      Some("doc") => {
        // An explicit scope is authoritative, including when malformed. Falling
        // back would resolve an unrelated document with the same opaque key.
        let workspace = match reference.get("workspaceId") {
          None => Some(context.workspace_id),
          Some(value) => value.as_str().and_then(|id| Uuid::parse_str(id).ok()),
        };
        workspace
          .zip(nonempty(reference.get("docId")))
          .map(|(workspace, id)| format!("myoxus://{workspace}/{id}"))
      }
      Some("url") => nonempty(reference.get("url")).map(|url| {
        context
          .markdown_references
          .as_ref()
          .and_then(|lookup| lookup.resolve_import_url(url))
          .map_or_else(
            || url.to_owned(),
            |reference| format!("myoxus://{}/{}", context.workspace_id, reference.page_id),
          )
      }),
      Some("attachment") => nonempty(reference.get("blobId")).map(|id| {
        let resource = format!("myoxus://{}/blob/{id}", context.workspace_id);
        output.attachment_sources.insert((label.clone(), resource.clone()));
        resource
      }),
      _ => None,
    };
    let Some(resource) = resource else {
      output.diagnostic("citation_target_unavailable");
      continue;
    };
    if let Some(existing) = sources
      .iter()
      .find(|source| source["id"].as_str() == Some(label.as_str()))
    {
      if existing["resource"].as_str() != Some(resource.as_str()) {
        output.diagnostic("source_declaration_conflict");
      }
      continue;
    }
    let mut source = json!({"id": label, "resource": resource});
    if let Some(title) = nonempty(reference.get("title")).or_else(|| nonempty(reference.get("fileName"))) {
      source["title"] = json!(title);
    }
    sources.push(source);
  }
  if !sources.is_empty() {
    output.canonical("sources", json!(sources));
  }
  if ["runtime", "parameters", "computation", "executor", "attester"]
    .iter()
    .any(|key| output.frontmatter.contains_key(*key))
    || output.frontmatter.get("type").and_then(Value::as_str) == Some("Attested Computation")
  {
    output.diagnostic("computation_declarations_not_executed_or_attested");
    if output.frontmatter.get("type").and_then(Value::as_str) == Some("Attested Computation")
      && nonempty(output.frontmatter.get("runtime")).is_none()
    {
      output.diagnostic("computation_runtime_unavailable");
    }
  }
  output
}

/// Project one concept document for OKF v0.3 bundle export.
///
/// Builds on [`project`] and applies OKF v0.3 bundle hygiene:
/// - Omits empty `tags: []` (`W121`).
/// - Sanitizes `superseded_by` so it is emitted only when `status == "deprecated"`
///   and non-empty (`W111`).
/// - Sanitizes `sources` to drop entries lacking a non-empty `resource` (`W106`),
///   omitting `sources` altogether if none remain.
/// - Projects populated Myoxus vendor extension keys (`x-myoxus-*`, OKF v0.3 §4.1).
pub fn project_for_bundle(
  context: &OkfReadContext,
  description: Option<String>,
  citations: &[(String, Value)],
  options: &OkfBundleProjectionOptions,
) -> OkfProjection {
  let mut output = project(context, description, citations);

  // Omit empty `tags: []` (OKF v0.3 W121).
  if output
    .frontmatter
    .get("tags")
    .and_then(Value::as_array)
    .is_some_and(Vec::is_empty)
  {
    output.frontmatter.remove("tags");
  }

  // `superseded_by` is valid only when `status == "deprecated"` and non-empty (OKF v0.3 W111).
  let is_deprecated = output.frontmatter.get("status").and_then(Value::as_str) == Some("deprecated");
  if output.frontmatter.contains_key("superseded_by")
    && (!is_deprecated || nonempty(output.frontmatter.get("superseded_by")).is_none())
  {
    if let Some(removed) = output.frontmatter.remove("superseded_by") {
      output
        .retained_frontmatter
        .entry("superseded_by".to_owned())
        .or_insert(removed);
    }
    output.diagnostic("invalid_superseded_by_declaration");
  }

  // Sanitize `sources`: retain only entries with a non-empty `resource` (OKF v0.3 W106).
  if let Some(raw_sources) = output.frontmatter.get("sources").cloned() {
    let valid_sources: Vec<Value> = raw_sources
      .as_array()
      .map(|items| {
        items
          .iter()
          .filter(|entry| entry.is_object() && nonempty(entry.get("resource")).is_some())
          .cloned()
          .collect()
      })
      .unwrap_or_default();
    if valid_sources.is_empty() {
      output.frontmatter.remove("sources");
    } else {
      output.frontmatter.insert("sources".into(), Value::Array(valid_sources));
    }
  }

  // Strip Myoxus-owned projected `x-myoxus-*` keys from retained imports before
  // overlaying live native metadata so cleared or unversioned fields never leak
  // stale values from an earlier source workspace.
  const PROJECTED_MYOXUS_KEYS: &[&str] = &[
    "x-myoxus-doc-id",
    "x-myoxus-workspace-id",
    "x-myoxus-document-number",
    "x-myoxus-classification",
    "x-myoxus-retention-policy",
    "x-myoxus-language",
    "x-myoxus-audience",
    "x-myoxus-version",
    "x-myoxus-native-status",
    "x-myoxus-journal-date",
  ];
  for key in PROJECTED_MYOXUS_KEYS {
    output.frontmatter.remove(*key);
  }

  // Project populated `x-myoxus-*` vendor keys (OKF v0.3 §4.1).
  if !context.external_id.trim().is_empty() {
    output
      .frontmatter
      .insert("x-myoxus-doc-id".into(), json!(context.external_id));
  }
  output
    .frontmatter
    .insert("x-myoxus-workspace-id".into(), json!(context.workspace_id.to_string()));

  let field_text = |key: &str| -> Option<&str> {
    context
      .metadata
      .fields
      .iter()
      .find(|field| field.key == key)
      .and_then(|field| field.text_value.as_deref())
      .map(str::trim)
      .filter(|value| !value.is_empty())
  };
  let field_ref_key = |key: &str| -> Option<&str> {
    context
      .metadata
      .fields
      .iter()
      .find(|field| field.key == key)
      .and_then(|field| field.reference.as_ref())
      .map(|reference| reference.key.trim())
      .filter(|value| !value.is_empty())
  };

  if let Some(doc_number) = field_text("documentNumber") {
    output
      .frontmatter
      .insert("x-myoxus-document-number".into(), json!(doc_number));
  }
  if let Some(classification) = field_ref_key("classification") {
    output
      .frontmatter
      .insert("x-myoxus-classification".into(), json!(classification));
  }
  if let Some(retention) = field_ref_key("retentionPolicy") {
    output
      .frontmatter
      .insert("x-myoxus-retention-policy".into(), json!(retention));
  }
  if let Some(language) = field_ref_key("language") {
    output.frontmatter.insert("x-myoxus-language".into(), json!(language));
  }
  let audience_keys: Vec<String> = context
    .metadata
    .audience
    .iter()
    .map(|entry| entry.value.key.trim())
    .filter(|value| !value.is_empty())
    .map(str::to_owned)
    .collect();
  if !audience_keys.is_empty() {
    output
      .frontmatter
      .insert("x-myoxus-audience".into(), json!(audience_keys));
  }
  if let Some(version_label) = options
    .current_version_label
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
  {
    output
      .frontmatter
      .insert("x-myoxus-version".into(), json!(version_label));
  }
  if let Some(native_status) = field_ref_key("status") {
    output
      .frontmatter
      .insert("x-myoxus-native-status".into(), json!(native_status));
  }
  if let Some(journal_date) = context.metadata.journal.journal_date {
    output.frontmatter.insert(
      "x-myoxus-journal-date".into(),
      json!(journal_date.format("%Y-%m-%d").to_string()),
    );
  }

  output
}

/// Pre-import helper for OKF v0.3 concept documents whose body contains inline
/// `[^source-id]` references matching frontmatter `sources[].id` entries but
/// lacking Markdown `[^source-id]: ...` definition blocks.
///
/// Without definitions, `yjs::markdown_to_yjs` rejects unresolved footnote
/// markers (surfacing `VAULT_FOOTNOTE_BLOCKING`). This helper appends matching
/// definitions at the end of the body without mutating already-defined
/// footnotes:
/// - `http://`/`https://` sources become canonical Virgultum URL citation
///   definitions (preserving native citation cards).
/// - Relative bundle paths and `myoxus://` URIs become Markdown link footnote
///   definitions so batch reference resolution links them cleanly.
/// - Other URIs become clean single-line text footnote definitions.
pub fn synthesize_okf_footnote_definitions(body: &str, frontmatter: &Map<String, Value>) -> String {
  use pulldown_cmark::{Event, Options, Parser, Tag, TagEnd};
  use std::collections::{HashMap, HashSet};

  let Some(sources) = frontmatter.get("sources").and_then(Value::as_array) else {
    return body.to_owned();
  };
  let mut declared: HashMap<String, (&str, Option<&str>)> = HashMap::new();
  for entry in sources {
    let Some(id) = nonempty(entry.get("id")) else {
      continue;
    };
    let Some(resource) = nonempty(entry.get("resource")) else {
      continue;
    };
    let title = nonempty(entry.get("title"));
    declared.entry(normalize_footnote_key(id)).or_insert((resource, title));
  }
  if declared.is_empty() {
    return body.to_owned();
  }

  let options =
    Options::ENABLE_FOOTNOTES | Options::ENABLE_TABLES | Options::ENABLE_STRIKETHROUGH | Options::ENABLE_TASKLISTS;
  let mut defined_keys = HashSet::new();
  let mut text_spans: Vec<std::ops::Range<usize>> = Vec::new();
  let mut referenced: Vec<(String, String)> = Vec::new();
  let mut seen_refs = HashSet::new();
  let mut upgradeable_defs: Vec<(std::ops::Range<usize>, String, String)> = Vec::new();

  // Track active footnote definition blocks so OKF display-only plain-text
  // footnotes emitted by `MarkdownFootnotePolicy::Okf` (`[^id]: <title>`) are
  // upgraded back into canonical citations/links from frontmatter `sources[]`,
  // preserving native citation cards across repeated OKF round-trips.
  struct ActiveDef {
    key: String,
    raw_label: String,
    start: usize,
    has_link: bool,
    text_buf: String,
  }
  let mut active_def: Option<ActiveDef> = None;

  // First pass (GFM footnotes): collect existing definitions and non-code text
  // spans so inline code / fenced code blocks are never mistaken for markers.
  for (event, range) in Parser::new_ext(body, options).into_offset_iter() {
    match event {
      Event::Start(Tag::FootnoteDefinition(label)) => {
        let key = normalize_footnote_key(&label);
        defined_keys.insert(key.clone());
        active_def = Some(ActiveDef {
          key,
          raw_label: label.into_string(),
          start: range.start,
          has_link: false,
          text_buf: String::new(),
        });
      }
      Event::End(TagEnd::FootnoteDefinition) => {
        if let Some(def) = active_def.take() {
          let trimmed = def.text_buf.trim();
          let is_citation_json = trimmed.starts_with('{')
            && serde_json::from_str::<Value>(trimmed)
              .ok()
              .and_then(|v| {
                v.as_object()
                  .and_then(|o| o.get("type"))
                  .and_then(Value::as_str)
                  .map(|_| ())
              })
              .is_some();
          if !def.has_link && !is_citation_json && declared.contains_key(&def.key) {
            upgradeable_defs.push((def.start..range.end, def.raw_label, def.key));
          }
        }
      }
      Event::Start(Tag::Link { .. }) => {
        if let Some(def) = active_def.as_mut() {
          def.has_link = true;
        }
      }
      Event::FootnoteReference(label) => {
        let key = normalize_footnote_key(&label);
        if seen_refs.insert(key.clone()) {
          referenced.push((key, label.into_string()));
        }
      }
      Event::Text(text) => {
        if let Some(def) = active_def.as_mut() {
          def.text_buf.push_str(&text);
        }
        if let Some(last) = text_spans.last_mut()
          && last.end == range.start
        {
          last.end = range.end;
        } else {
          text_spans.push(range);
        }
      }
      _ => {}
    }
  }

  // Second pass (`ENABLE_OLD_FOOTNOTES`): GFM leaves undefined `[^id]` markers
  // as plain text; match `yjs::markdown::import`'s admission scan so every
  // dangling OKF `[^source-id]` marker gets a matching definition block.
  for (event, range) in Parser::new_ext(body, options | Options::ENABLE_OLD_FOOTNOTES).into_offset_iter() {
    if let Event::FootnoteReference(label) = event {
      let in_plain_text = text_spans
        .iter()
        .any(|span| span.start <= range.start && span.end >= range.end);
      if !in_plain_text {
        continue;
      }
      let key = normalize_footnote_key(&label);
      if !defined_keys.contains(&key) && seen_refs.insert(key.clone()) {
        referenced.push((key, label.into_string()));
      }
    }
  }

  let mut synthesized = Vec::new();
  for (key, raw_label) in referenced {
    if defined_keys.contains(&key) {
      continue;
    }
    let Some(&(resource, title)) = declared.get(&key) else {
      continue;
    };
    let definition_line = format_synthesized_footnote_definition(&raw_label, resource, title);
    synthesized.push(definition_line);
  }

  if upgradeable_defs.is_empty() && synthesized.is_empty() {
    return body.to_owned();
  }

  let mut out = body.to_owned();
  // Replace plain-text OKF display definitions in reverse byte order while
  // preserving trailing newlines (pulldown-cmark absorbs separating blank
  // lines into the footnote definition's byte range).
  for (range, raw_label, key) in upgradeable_defs.into_iter().rev() {
    if let Some(&(resource, title)) = declared.get(&key) {
      if range.start <= range.end && range.end <= out.len() {
        let slice = &out[range.start..range.end];
        let trimmed_len = slice.trim_end_matches([' ', '\t', '\r', '\n']).len();
        let trailing_start = slice[trimmed_len..]
          .find(['\r', '\n'])
          .map_or(slice.len(), |offset| trimmed_len + offset);
        let content_end = range.start + trailing_start;
        let replacement = format_synthesized_footnote_definition(&raw_label, resource, title);
        out.replace_range(range.start..content_end, &replacement);
      }
    }
  }

  if !synthesized.is_empty() {
    out = out.trim_end_matches('\n').to_owned();
    if !out.is_empty() {
      out.push_str("\n\n");
    }
    out.push_str(&synthesized.join("\n\n"));
    out.push('\n');
  }
  out
}

fn normalize_footnote_key(label: &str) -> String {
  label
    .split(['\t', '\n', '\r', ' '])
    .filter(|part| !part.is_empty())
    .collect::<Vec<_>>()
    .join(" ")
    .to_lowercase()
    .to_uppercase()
    .to_lowercase()
}

fn encode_uri_component(input: &str) -> String {
  use std::fmt::Write;
  let mut encoded = String::with_capacity(input.len());
  for byte in input.bytes() {
    if byte.is_ascii_alphanumeric() || b"-_.!~*'()".contains(&byte) {
      encoded.push(char::from(byte));
    } else {
      write!(&mut encoded, "%{byte:02X}").expect("writing to String cannot fail");
    }
  }
  encoded
}

fn format_synthesized_footnote_definition(label: &str, resource: &str, title: Option<&str>) -> String {
  let escaped_label = crate::markdown::escape_markdown_label(label);
  let clean_resource = resource.trim();
  let clean_title = title
    .map(|t| t.split_whitespace().collect::<Vec<_>>().join(" "))
    .filter(|t| !t.is_empty());

  if let Ok(url) = url::Url::parse(clean_resource)
    && matches!(url.scheme(), "http" | "https")
  {
    let mut obj = Map::new();
    obj.insert("type".into(), json!("url"));
    obj.insert("url".into(), json!(encode_uri_component(clean_resource)));
    if let Some(title) = clean_title {
      obj.insert("title".into(), json!(title));
    }
    let payload = serde_json::to_string(&Value::Object(obj)).expect("citation JSON serialization cannot fail");
    return format!("[^{escaped_label}]: {payload}");
  }

  // Relative bundle paths and internal `myoxus://` URIs become Markdown links
  // so batch import resolves document references while staying valid footnotes.
  if !myoxus_okf::is_external_uri(clean_resource) || clean_resource.starts_with("myoxus://") {
    let link_label = clean_title.as_deref().unwrap_or(clean_resource);
    return format!(
      "[^{escaped_label}]: [{}]({})",
      crate::markdown::escape_markdown_label(link_label),
      crate::markdown::escape_markdown_destination(clean_resource)
    );
  }

  let flat_resource = clean_resource.split_whitespace().collect::<Vec<_>>().join(" ");
  match clean_title {
    Some(title) => format!("[^{escaped_label}]: {title} ({flat_resource})"),
    None => format!("[^{escaped_label}]: {flat_resource}"),
  }
}

/// Enrich only distinct currently readable source identities. No source body,
/// actor inference, external request or analytics write is performed here.
#[tracing::instrument(skip_all)]
pub async fn enrich_sources(
  output: &mut OkfProjection,
  actor: Uuid,
  docs: &crate::doc::DocService,
  permissions: &crate::permission::PermissionService,
  metadata: &dyn crate::document_metadata::DocumentMetadataProjectionReader,
  source_lookup: Option<(Uuid, &crate::markdown::MarkdownReferenceLookup)>,
  blobs: Option<&crate::ports::blob_service::BlobService>,
) {
  use crate::doc::DocSpaceKind;
  use crate::permission::{AccessController, WorkspaceResource};
  use myoxus_domain::document_key::DocumentKey;
  use myoxus_domain::permission::WorkspaceAction;
  use std::collections::{HashMap, HashSet};
  let Some(mut sources) = output.frontmatter.get("sources").and_then(Value::as_array).cloned() else {
    return;
  };
  let mut cache = HashMap::<(Uuid, String), Option<Value>>::new();
  let mut identities = HashSet::new();
  let mut asset_cache = HashMap::<(Uuid, String), Option<Value>>::new();
  let mut attempted = HashSet::new();
  let mut workspace_access = HashMap::new();
  let window = docs.analytics_window().await.ok().flatten();
  for source in &mut sources {
    let Some(resource) = source["resource"].as_str() else {
      output.diagnostic("source_resource_unavailable");
      continue;
    };
    let canonical = source_lookup.and_then(|(workspace, lookup)| {
      lookup
        .resolve_import_url(resource)
        .map(|reference| format!("myoxus://{workspace}/{}", reference.page_id))
    });
    let resource = canonical.as_deref().unwrap_or(resource);
    if !resource.starts_with("myoxus://") {
      if url::Url::parse(resource).is_err() {
        output.diagnostic("source_path_unresolved");
      }
      continue;
    }
    let Some((workspace, external)) = internal_source_key(resource) else {
      output.diagnostic("source_path_unresolved");
      continue;
    };
    let external = external.to_owned();
    // Bound unsuccessful targets too, before any permission or source I/O.
    let identity = (workspace, external.clone());
    if !attempted.contains(&identity) {
      if attempted.len() >= 50 {
        output.diagnostic("source_enrichment_limit");
        continue;
      }
      attempted.insert(identity);
    }
    if let std::collections::hash_map::Entry::Vacant(entry) = workspace_access.entry(workspace) {
      entry.insert(
        permissions
          .assert(
            &WorkspaceResource {
              user_id: actor,
              workspace_id: workspace,
            },
            WorkspaceAction::Read,
          )
          .await
          .is_ok(),
      );
    }
    if !workspace_access[&workspace] {
      output.diagnostic("source_facts_unavailable");
      continue;
    }
    // Opaque document keys may start with blob/. Only the same citation's typed
    // attachment evidence selects the asset owner, never the URI prefix alone.
    if let Some(blob_key) = external.strip_prefix("blob/").filter(|_| {
      source["id"].as_str().is_some_and(|id| {
        output
          .attachment_sources
          .contains(&(id.to_owned(), resource.to_owned()))
      })
    }) {
      let identity = (workspace, blob_key.to_owned());
      if !asset_cache.contains_key(&identity) {
        if cache.len() + asset_cache.len() >= 50 {
          output.diagnostic("source_enrichment_limit");
          continue;
        }
        asset_cache.insert(identity.clone(), None);
        if permissions
          .assert(
            &WorkspaceResource {
              user_id: actor,
              workspace_id: workspace,
            },
            WorkspaceAction::BlobsRead,
          )
          .await
          .is_err()
        {
          output.diagnostic("source_asset_enrichment_unavailable");
          continue;
        }
        match blobs {
          Some(blobs) => match blobs.get_blob_metadata(workspace, blob_key).await {
            Ok(Some(blob)) if blob.deleted_at.is_none() && blob.status == crate::ports::blob::BlobStatus::Completed => {
              asset_cache.insert(identity.clone(), Some(json!(blob.updated_at.to_rfc3339())));
            }
            _ => output.diagnostic("source_asset_enrichment_unavailable"),
          },
          None => output.diagnostic("source_asset_enrichment_unavailable"),
        }
      }
      if let Some(Some(modified)) = asset_cache.get(&identity)
        && let Some(source) = source.as_object_mut()
      {
        source.insert("last_modified".into(), modified.clone());
      }
      continue;
    }
    let key = (workspace, external.clone());
    if !cache.contains_key(&key) {
      if cache.len() + asset_cache.len() >= 50 {
        output.diagnostic("source_enrichment_limit");
        continue;
      }
      // Cache failures as well as success. Repeated declarations never amplify reads.
      cache.insert(key.clone(), None);
      let Ok(document_key) = DocumentKey::parse(external) else {
        output.diagnostic("source_path_unresolved");
        continue;
      };
      let Ok(Some(id)) = docs
        .resolve_document_key(workspace, DocSpaceKind::Workspace, &document_key)
        .await
      else {
        output.diagnostic("source_facts_unavailable");
        continue;
      };
      if identities.insert(id) && identities.len() > 50 {
        output.diagnostic("source_enrichment_limit");
        continue;
      }
      let Ok(readable) = permissions.readable_doc_ids(actor, workspace, &[id]).await else {
        output.diagnostic("source_facts_unavailable");
        continue;
      };
      if !readable.contains(&id) {
        output.diagnostic("source_facts_unavailable");
        continue;
      }
      let Ok(current) = docs.get_metadata_batch(&[id]).await else {
        output.diagnostic("source_facts_unavailable");
        continue;
      };
      let Some(doc) = current
        .get(&id)
        .filter(|doc| !doc.blocked && doc.deleted_at.is_none() && doc.workspace_id == Some(workspace))
      else {
        output.diagnostic("source_facts_unavailable");
        continue;
      };
      let mut facts = json!({"title":doc.title,"last_modified":doc.updated_at.to_rfc3339()});
      match metadata.projection(id, workspace).await {
        Ok(projection) => {
          if let Some(modified) = projection.metadata_updated_at.filter(|time| *time > doc.updated_at) {
            facts["last_modified"] = json!(modified.to_rfc3339());
          }
        }
        Err(_) => output.diagnostic("source_metadata_time_unavailable"),
      }
      let days = match &window {
        Some(window) => docs
          .list_doc_view_daily(workspace, &id.to_string(), window.start, window.end)
          .await
          .ok(),
        None => None,
      };
      match source_usage(window.as_ref(), days.as_deref()) {
        Ok((count, window)) => {
          facts["usage_count"] = json!(count);
          facts["usage_window"] = window;
        }
        Err(code) => output.diagnostic(code),
      }
      cache.insert(key.clone(), Some(facts));
    }
    if let Some(Some(facts)) = cache.get(&key)
      && let Some(source) = source.as_object_mut()
    {
      for (field, value) in facts.as_object().expect("fact mapping") {
        source.insert(field.clone(), value.clone());
      }
    }
  }
  output.canonical("sources", json!(sources));
}

/// Match the shipped MCP resource contract: everything after the first slash
/// is the opaque external key, including percent, query and fragment characters.
fn internal_source_key(resource: &str) -> Option<(Uuid, &str)> {
  let (workspace, external) = resource.strip_prefix("myoxus://")?.split_once('/')?;
  Some((Uuid::parse_str(workspace).ok()?, external))
}

/// Counts are meaningful only with exactly the persistence owner's complete buckets.
fn source_usage(
  window: Option<&crate::doc::traits::DocViewAnalyticsWindow>,
  days: Option<&[crate::doc::DocViewDaily]>,
) -> Result<(i64, Value), &'static str> {
  let window = window.ok_or("source_usage_window_unestablished")?;
  let days = days.ok_or("source_usage_unavailable")?;
  if days.len() != 28
    || window.start.checked_add_days(chrono::Days::new(27)) != Some(window.end)
    || window.from >= window.to
    || !days
      .iter()
      .enumerate()
      .all(|(offset, day)| Some(day.date) == window.start.checked_add_days(chrono::Days::new(offset as u64)))
  {
    return Err("source_usage_unavailable");
  }
  let count = days
    .iter()
    .try_fold(0_i64, |sum, day| sum.checked_add(day.total_views))
    .ok_or("source_usage_unavailable")?;
  Ok((
    count,
    json!({"from":window.from.to_rfc3339(),"to":window.to.to_rfc3339()}),
  ))
}

#[cfg(test)]
mod tests {
  use super::*;

  fn context(properties: Value) -> OkfReadContext {
    let now = chrono::Utc::now();
    let metadata = serde_json::from_value(json!({
      "doc_id": Uuid::new_v4(), "workspace_id": Uuid::nil(), "metadata_revision": 7,
      "projection_version": "catalog-epoch", "metadata_updated_at": null, "metadata_updated_by": null,
      "system": {"created_at":now,"updated_at":now,"created_by":null,"updated_by":null,"metadata_updated_at":null,"metadata_updated_by":null},
      "fields":[], "audience":[], "template":null, "journal":{"journal_date":null},
      "presentation":null,"integration":null,"policy":{"locks":[]}
    })).expect("native metadata fixture");
    OkfReadContext {
      workspace_id: Uuid::nil(),
      external_id: "opaque-ä".into(),
      title: "Canonical title".into(),
      imported_properties: properties.as_object().unwrap().clone(),
      metadata,
      status_mapping: Some(DocumentOkfStatus::Draft),
      tags: Vec::new(),
      markdown_references: None,
    }
  }

  #[test]
  fn native_citation_scopes_are_authoritative_without_malformed_fallback() {
    let context = context(json!({}));
    let other = Uuid::new_v4();
    let mut citations = vec![
      ("local".into(), json!({"type":"doc","docId":"same-key"})),
      (
        "other".into(),
        json!({"type":"doc","docId":"same-key","workspaceId":other}),
      ),
    ];
    for (index, scope) in [Value::Null, json!(""), json!("invalid"), json!(17)]
      .into_iter()
      .enumerate()
    {
      citations.push((
        format!("invalid-{index}"),
        json!({"type":"doc","docId":"same-key","workspaceId":scope}),
      ));
    }
    let projected = project(&context, None, &citations);
    let sources = projected.frontmatter["sources"].as_array().unwrap();
    assert_eq!(sources.len(), 2);
    assert_eq!(
      sources[0]["resource"],
      format!("myoxus://{}/same-key", context.workspace_id)
    );
    assert_eq!(sources[1]["resource"], format!("myoxus://{other}/same-key"));
    assert!(projected.diagnostics.contains(&"citation_target_unavailable"));
  }

  #[test]
  fn bundle_projection_omits_empty_tags_sanitizes_fields_supports_date_only_and_emits_vendor_keys() {
    let mut ctx = context(json!({
      "stale_after": "2026-06-30",
      "superseded_by": "old.md",
      "generated": { "by": "system:myoxus", "at": "2026-06-01" },
      "verified": { "by": "human:alice", "at": "2026-06-02" },
      "sources": [
        { "id": "broken" },
        { "id": "s1", "resource": "https://example.com/spec", "title": "Spec" }
      ]
    }));
    ctx.metadata = serde_json::from_value(json!({
      "doc_id": Uuid::new_v4(),
      "workspace_id": ctx.workspace_id,
      "metadata_revision": 3,
      "projection_version": "v1",
      "metadata_updated_at": null,
      "metadata_updated_by": null,
      "system": {
        "created_at": chrono::Utc::now(),
        "updated_at": chrono::Utc::now(),
        "created_by": null,
        "updated_by": null,
        "metadata_updated_at": null,
        "metadata_updated_by": null
      },
      "fields": [
        { "key": "documentNumber", "source": "document", "reference": null, "text_value": "DOC-042", "timestamp_value": null, "date_value": null, "user_id": null },
        { "key": "classification", "source": "document", "reference": { "id": Uuid::new_v4(), "key": "internal", "label": "Internal", "is_active": true }, "text_value": null, "timestamp_value": null, "date_value": null, "user_id": null },
        { "key": "retentionPolicy", "source": "document", "reference": { "id": Uuid::new_v4(), "key": "7-years", "label": "7 Years", "is_active": true }, "text_value": null, "timestamp_value": null, "date_value": null, "user_id": null },
        { "key": "language", "source": "document", "reference": { "id": Uuid::new_v4(), "key": "de", "label": "Deutsch", "is_active": true }, "text_value": null, "timestamp_value": null, "date_value": null, "user_id": null },
        { "key": "status", "source": "document", "reference": { "id": Uuid::new_v4(), "key": "in_review", "label": "In Review", "is_active": true }, "text_value": "draft", "timestamp_value": null, "date_value": null, "user_id": null }
      ],
      "audience": [
        { "value": { "id": Uuid::new_v4(), "key": "engineering", "label": "Engineering", "is_active": true }, "source": "document" }
      ],
      "template": null,
      "journal": { "journal_date": "2026-06-15" },
      "presentation": null,
      "integration": null,
      "policy": { "locks": [] }
    }))
    .expect("metadata fixture");

    let projected = project_for_bundle(
      &ctx,
      Some("Concise summary.".into()),
      &[],
      &OkfBundleProjectionOptions {
        current_version_label: Some("v2.1".into()),
      },
    );
    let fm = &projected.frontmatter;
    assert!(
      !fm.contains_key("tags"),
      "empty tags must be omitted in bundle projection"
    );
    assert!(
      !fm.contains_key("superseded_by"),
      "superseded_by must be stripped unless deprecated"
    );
    assert_eq!(fm["stale_after"], "2026-06-30");
    assert!(!projected.diagnostics.contains(&"invalid_stale_after_declaration"));
    assert!(!projected.diagnostics.contains(&"noncanonical_generation_timestamp"));
    assert!(!projected.diagnostics.contains(&"noncanonical_verification_declaration"));
    assert_eq!(fm["sources"].as_array().unwrap().len(), 1);
    assert_eq!(fm["sources"][0]["id"], "s1");

    assert_eq!(fm["x-myoxus-doc-id"], "opaque-ä");
    assert_eq!(fm["x-myoxus-workspace-id"], ctx.workspace_id.to_string());
    assert_eq!(fm["x-myoxus-document-number"], "DOC-042");
    assert_eq!(fm["x-myoxus-classification"], "internal");
    assert_eq!(fm["x-myoxus-retention-policy"], "7-years");
    assert_eq!(fm["x-myoxus-language"], "de");
    assert_eq!(fm["x-myoxus-audience"], json!(["engineering"]));
    assert_eq!(fm["x-myoxus-version"], "v2.1");
    assert_eq!(fm["x-myoxus-native-status"], "in_review");
    assert_eq!(fm["x-myoxus-journal-date"], "2026-06-15");

    let concept_md = projected.markdown("See spec[^s1].\n\n[^s1]: Spec\n").expect("compose");
    let report = myoxus_okf::validate_bundle(&myoxus_okf::OkfBundleInput {
      markdown_files: vec![
        myoxus_okf::OkfBundleFile {
          path: "index.md".into(),
          content: "---\nokf_version: \"0.3\"\ntitle: Root\n---\n\n- [Canonical title](concept.md)\n".into(),
        },
        myoxus_okf::OkfBundleFile {
          path: "concept.md".into(),
          content: concept_md,
        },
        myoxus_okf::OkfBundleFile {
          path: "log.md".into(),
          content: "# Change Log\n".into(),
        },
      ],
      asset_paths: vec![],
    });
    assert!(
      report.is_clean(),
      "bundle projection must validate cleanly: {:?}",
      report.findings
    );
  }

  #[test]
  fn okf_footnotes_export_and_pre_import_synthesis_round_trip_without_w108_or_blocking() {
    // 1. Document with a native URL citation, a source-backed single-link local footnote,
    //    and a non-source explanatory local footnote.
    let source_md = concat!(
      "Native cite[^c1], link note[^l1], and editorial aside[^e1].\n\n",
      "[^c1]: {\"type\":\"url\",\"url\":\"https%3A%2F%2Fexample.com%2Fspec\",\"title\":\"OKF Spec\"}\n\n",
      "[^l1]: See [Reference](https://example.com/ref)\n\n",
      "[^e1]: Editorial clarification without links.\n"
    );
    let yjs = yjs::markdown_to_yjs("Doc", source_md).expect("initial import");
    let projected = crate::markdown::project_document_with_policy(
      &yjs,
      "Doc",
      crate::markdown::MarkdownProjectionPolicy {
        omit_insecure_external_images: false,
        footnote_policy: yjs::MarkdownFootnotePolicy::Okf,
      },
    )
    .expect("OKF projection");

    assert!(projected.markdown.contains("[^c1]"));
    assert!(projected.markdown.contains("[^c1]: OKF Spec"));
    assert!(
      !projected.markdown.contains("{\"type\":\"url\""),
      "must never emit raw Virgultum JSON"
    );
    assert!(projected.markdown.contains("[^l1]"));
    assert!(
      !projected.markdown.contains("[^e1]"),
      "non-source local footnote must be demoted"
    );
    assert!(projected.markdown.contains("Editorial clarification without links."));

    let ctx = context(json!({}));
    let okf = project_for_bundle(&ctx, Some("Summary".into()), &projected.citations, &Default::default());
    let concept_md = okf.markdown(&projected.markdown).expect("compose OKF");

    let report = myoxus_okf::validate_bundle(&myoxus_okf::OkfBundleInput {
      markdown_files: vec![
        myoxus_okf::OkfBundleFile {
          path: "index.md".into(),
          content: "---\nokf_version: \"0.3\"\ntitle: Root\n---\n\n- [Doc](doc.md)\n".into(),
        },
        myoxus_okf::OkfBundleFile {
          path: "doc.md".into(),
          content: concept_md.clone(),
        },
        myoxus_okf::OkfBundleFile {
          path: "log.md".into(),
          content: "# Change Log\n".into(),
        },
      ],
      asset_paths: vec![],
    });
    assert!(
      report.is_clean(),
      "OKF exported footnotes must have zero W108 findings: {:?}",
      report.findings
    );

    // Re-importing exported OKF body upgrades plain-text OKF display footnotes
    // back to canonical native citations so a second OKF export never degrades
    // `[^c1]` into a `> **Note:**` blockquote.
    let (parsed_fm, parsed_body) = myoxus_okf::parse_markdown_frontmatter(&concept_md).expect("parse");
    let synthesized_exported = synthesize_okf_footnote_definitions(parsed_body, parsed_fm.as_ref().unwrap());
    let roundtrip_yjs = yjs::markdown_to_yjs("Doc", &synthesized_exported).expect("re-import exported OKF succeeds");
    let projected_second = crate::markdown::project_document_with_policy(
      &roundtrip_yjs,
      "Doc",
      crate::markdown::MarkdownProjectionPolicy {
        omit_insecure_external_images: false,
        footnote_policy: yjs::MarkdownFootnotePolicy::Okf,
      },
    )
    .expect("second OKF projection");
    assert!(
      projected_second.markdown.contains("[^c1]") && projected_second.markdown.contains("[^c1]: OKF Spec"),
      "second OKF export must preserve native citation without demotion: {}",
      projected_second.markdown
    );
    assert!(
      !projected_second.markdown.contains("Note (c1)"),
      "native citation must not be demoted to blockquote note on second export"
    );

    // Stale imported `x-myoxus-*` keys must be stripped when unset in live native metadata.
    let stale_ctx = context(json!({
      "x-myoxus-version": "v9.9-stale",
      "x-myoxus-classification": "secret-stale",
      "x-vendor-custom": "keep-me"
    }));
    let stale_okf = project_for_bundle(&stale_ctx, Some("Summary".into()), &[], &Default::default());
    assert!(
      !stale_okf.frontmatter.contains_key("x-myoxus-version"),
      "stale x-myoxus-version must not leak when doc has no versions"
    );
    assert!(
      !stale_okf.frontmatter.contains_key("x-myoxus-classification"),
      "stale x-myoxus-classification must not leak when native classification is unset"
    );
    assert_eq!(stale_okf.frontmatter.get("x-vendor-custom"), Some(&json!("keep-me")));

    // 2. External OKF document with `[^s1]` and `[^s2]` referencing frontmatter `sources[]`
    //    but lacking Markdown definition blocks.
    let external_fm: Map<String, Value> = serde_json::from_value(json!({
      "sources": [
        { "id": "s1", "resource": "https://example.com/rfc", "title": "RFC 123" },
        { "id": "s2", "resource": "guides/deploy.md", "title": "Deploy Guide" }
      ]
    }))
    .unwrap();
    let external_body = "Backed by external spec[^s1] and internal guide[^s2].\n";
    assert!(
      yjs::markdown_to_yjs("External", external_body).is_err(),
      "raw external OKF without definitions would block without synthesis"
    );
    let prepared = synthesize_okf_footnote_definitions(external_body, &external_fm);
    let imported = yjs::markdown_to_yjs("External", &prepared).expect("synthesized OKF body must import cleanly");
    let reextracted = yjs::extract_text_from_yjs(&imported).expect("re-extract");
    assert!(reextracted.citations.iter().any(|(label, _)| label == "s1"));
    assert!(reextracted.citations.iter().any(|(label, _)| label == "s2"));

    // 3. Mid-document OKF display footnote followed by another paragraph
    //    (including whitespace-only blank lines) must preserve the separating
    //    blank line so the following paragraph is never swallowed.
    for mid_doc_body in [
      "See[^s1].\n\n[^s1]: RFC 123\n\nFollowing paragraph stays intact.\n",
      "See[^s1].\n\n[^s1]: RFC 123\n   \nFollowing paragraph stays intact.\n",
    ] {
      let upgraded_mid = synthesize_okf_footnote_definitions(mid_doc_body, &external_fm);
      let mid_yjs = yjs::markdown_to_yjs("MidDoc", &upgraded_mid).expect("mid-doc footnote imports cleanly");
      let mid_text = yjs::extract_text_from_yjs(&mid_yjs).expect("extract mid-doc");
      assert!(
        mid_text.markdown.contains("Following paragraph stays intact."),
        "following paragraph must survive in document body: {}",
        mid_text.markdown
      );
      assert!(mid_text.citations.iter().any(|(label, _)| label == "s1"));
    }
  }
}
