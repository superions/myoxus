// SPDX-License-Identifier: AGPL-3.0-or-later
//! Programmatic [`YjsDocumentBuilder`] and typed text/mention segments.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use uuid::Uuid;
use yrs::types::Attrs;
use yrs::{Any, Array, Doc, Map, ReadTxn, StateVector, Text, Transact};

use super::markdown::MarkdownDocumentReference;
use super::portable_snapshot::json_to_yjs_any;
use super::{footnote, markdown};

/// Editor-native person atom. New authored objects intentionally omit notification links.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NativeMemberMention {
  pub member: String,
}

/// One attributed text run accepted by [`YjsDocumentBuilder`].
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct YjsTextSegment {
  pub text: String,
  pub bold: bool,
  pub italic: bool,
  pub strike: bool,
  pub code: bool,
  pub underline: bool,
  pub superscript: bool,
  pub subscript: bool,
  pub color: Option<String>,
  pub label_tone: Option<String>,
  pub background: Option<String>,
  pub font_size: Option<u16>,
  pub font_family: Option<String>,
  pub link: Option<String>,
  pub reference: Option<markdown::MarkdownDocumentReference>,
  pub annotation: Option<String>,
  pub mention: Option<NativeMemberMention>,
  /// Virgultum atomic inline math: one space carries the authored formula.
  pub latex: Option<String>,
  pub(crate) native_latex_attributes: Option<serde_json::Value>,
  /// Native local block target or an existing citation; never a rich inline body.
  pub footnote: Option<serde_json::Value>,
  pub(crate) image_source: Option<String>,
  pub(crate) image_caption: Option<String>,
}

impl YjsTextSegment {
  pub fn plain(text: impl Into<String>) -> Self {
    Self {
      text: text.into(),
      ..Self::default()
    }
  }

  fn to_attrs(&self) -> Option<Attrs> {
    if let Some(Any::Map(attributes)) = self
      .native_latex_attributes
      .as_ref()
      .and_then(|value| json_to_yjs_any(value).ok())
    {
      return Some(
        attributes
          .iter()
          .map(|(key, value)| (Arc::from(key.as_str()), value.clone()))
          .collect(),
      );
    }
    let mut attrs = Attrs::new();
    if let Some(id) = &self.annotation {
      attrs.insert(
        Arc::from("annotation"),
        Any::Map(Arc::new(HashMap::from([(
          "id".to_string(),
          Any::String(id.clone().into()),
        )]))),
      );
      // Annotation bodies are literal, but explicitly authored rich marks are
      // real content. Do not attach mention/reference/math atom semantics.
      self.visual_attrs(&mut attrs);
      return Some(attrs);
    }
    if let Some(mention) = &self.mention {
      attrs.insert(
        Arc::from("mention"),
        Any::Map(Arc::new(HashMap::from([(
          "member".into(),
          Any::String(mention.member.clone().into()),
        )]))),
      );
    }
    if let Some(footnote) = &self.footnote
      && let Ok(value) = json_to_yjs_any(footnote)
    {
      attrs.insert(Arc::from("footnote"), value);
    }
    if let Some(latex) = &self.latex {
      attrs.insert(Arc::from("latex"), Any::String(latex.clone().into()));
    }
    self.visual_attrs(&mut attrs);
    if let Some(reference) = &self.reference {
      let mut payload = HashMap::new();
      payload.insert("type".to_string(), Any::String(Arc::from("LinkedPage")));
      payload.insert("pageId".to_string(), Any::String(reference.page_id.clone().into()));
      if let Some(title) = &reference.title {
        payload.insert("title".to_string(), Any::String(title.clone().into()));
      }
      if let Some(description) = &reference.description {
        payload.insert("description".to_string(), Any::String(description.clone().into()));
      }
      if let Some(params) = &reference.params
        && let Ok(params) = json_to_yjs_any(params)
      {
        payload.insert("params".to_string(), params);
      }
      attrs.insert(Arc::from("reference"), Any::Map(Arc::new(payload)));
    }
    if self.image_source.is_some() {
      // The text remains ordinary Markdown for client compatibility. This
      // marker only prevents the server exporter from escaping that owned
      // syntax as though it were user-authored literal punctuation.
      attrs.insert(Arc::from("markdown-image"), Any::Bool(true));
      attrs.insert(
        Arc::from("markdown-image-source"),
        Any::String(self.image_source.clone().expect("checked image source").into()),
      );
      attrs.insert(
        Arc::from("markdown-image-caption"),
        Any::String(self.image_caption.clone().unwrap_or_default().into()),
      );
    }
    (!attrs.is_empty()).then_some(attrs)
  }

  fn visual_attrs(&self, attrs: &mut Attrs) {
    for (name, enabled) in [
      ("bold", self.bold),
      ("italic", self.italic),
      ("strike", self.strike),
      ("underline", self.underline),
      ("superscript", self.superscript),
      ("subscript", self.subscript),
      ("code", self.code),
    ] {
      if enabled {
        attrs.insert(Arc::from(name), Any::Bool(true));
      }
    }
    for (name, value) in [
      ("color", &self.color),
      ("labelTone", &self.label_tone),
      ("background", &self.background),
      ("fontFamily", &self.font_family),
      ("link", &self.link),
    ] {
      if let Some(value) = value {
        attrs.insert(Arc::from(name), Any::String(value.clone().into()));
      }
    }
    if let Some(font_size) = self.font_size {
      attrs.insert(Arc::from("fontSize"), Any::from(f64::from(font_size.clamp(6, 200))));
    }
  }
}

/// Saved nesting; restore it on the same builder after finishing the container.
pub struct YjsContentContext {
  parent: Option<String>,
  list_parents: Vec<String>,
}

/// Low-level writer for the canonical Virgultum page/surface/note/block Yjs
/// shape. The empty surface is required even for page-first imports because
/// native diagram blocks materialize their editable projection through it.
///
/// Import adapters own parsing and normalization; this builder only owns block
/// identity, parent/child wiring, attributed text and binary update encoding.
/// It deliberately carries no Markdown, HTML or Notion types.
/// Explicit parent IDs in child writers must come from this builder, never the
/// source file. Omitted parents use the active native content container.
pub struct YjsDocumentBuilder {
  pub(crate) doc: Doc,
  pub(crate) blocks: yrs::MapRef,
  pub(crate) note_children: yrs::ArrayRef,
  pub(crate) import_id: String,
  counter: u64,
  pub(crate) block_count: usize,
  list_parent_ids: Vec<String>,
  pub(crate) content_parent: Option<String>,
}

impl YjsDocumentBuilder {
  pub fn new(title: &str) -> Self {
    let doc = Doc::new();
    let blocks = doc.get_or_insert_map("blocks");
    let import_id = Uuid::new_v4().simple().to_string();
    let page_id = format!("mcp-block-{import_id}-{:016x}", 1);
    let surface_id = format!("mcp-block-{import_id}-{:016x}", 2);
    let note_id = format!("mcp-block-{import_id}-{:016x}", 3);
    let note_children = {
      let mut txn = doc.transact_mut();
      let (page, page_children) = create_yjs_block(&blocks, &mut txn, &page_id, "myoxus:page");
      page_children.push_back(&mut txn, surface_id.as_str());
      page_children.push_back(&mut txn, note_id.as_str());
      page.insert(&mut txn, "prop:title", yrs::TextPrelim::new(title));
      let (surface, _) = create_yjs_block(&blocks, &mut txn, &surface_id, "myoxus:surface");
      let boxed_elements = surface.insert(&mut txn, "prop:elements", yrs::MapPrelim::default());
      boxed_elements.insert(&mut txn, "type", "$virgultum:internal:native$");
      boxed_elements.insert(&mut txn, "value", yrs::MapPrelim::default());
      let (_, note_children) = create_yjs_block(&blocks, &mut txn, &note_id, "myoxus:note");
      note_children
    };
    Self {
      doc,
      blocks,
      note_children,
      import_id,
      counter: 3,
      block_count: 0,
      list_parent_ids: Vec::new(),
      content_parent: None,
    }
  }

  /// Reserve a detached native definition before resolving forward inline targets.
  /// Format adapters fill/attach it through `begin_footnote_body` after the main body.
  pub fn reserve_footnote_definition(&mut self, label: &str) -> String {
    let id = self.next_id();
    let mut txn = self.doc.transact_mut();
    let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:footnote-definition");
    block.insert(&mut txn, "prop:label", label);
    block.insert(&mut txn, "prop:placement", "footnote");
    drop(txn);
    self.block_count += 1;
    id
  }

  /// Route the ordinary native block writers into one reserved note definition.
  /// Definitions are root content, never nested in a preceding list or note.
  pub fn begin_footnote_body(&mut self, id: &str, placement: footnote::FootnotePlacement) -> Result<(), &'static str> {
    if self.content_parent.is_some() {
      return Err("Nested native note definitions are unsupported");
    }
    let mut txn = self.doc.transact_mut();
    let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, id) else {
      return Err("Native note definition is missing");
    };
    if !matches!(block.get(&txn, "sys:flavour"), Some(yrs::Out::Any(Any::String(kind))) if kind.as_ref() == "myoxus:footnote-definition")
      || self
        .note_children
        .iter(&txn)
        .any(|child| matches!(child, yrs::Out::Any(Any::String(value)) if value.as_ref() == id))
    {
      return Err("Invalid or already attached native note definition");
    }
    block.insert(
      &mut txn,
      "prop:placement",
      match placement {
        footnote::FootnotePlacement::Footnote => "footnote",
        footnote::FootnotePlacement::Endnote => "endnote",
      },
    );
    self.note_children.push_back(&mut txn, id);
    self.content_parent = Some(id.to_string());
    self.list_parent_ids.clear();
    Ok(())
  }

  /// Set the numbering style of an endnote definition (`lower-roman` → `[i]`; decimal omits the prop).
  pub fn set_footnote_number_style(&mut self, id: &str, style: footnote::EndnoteNumberStyle) {
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, id) {
      match style {
        footnote::EndnoteNumberStyle::LowerRoman => {
          block.insert(&mut txn, "prop:numberStyle", "lower-roman");
        }
        footnote::EndnoteNumberStyle::Decimal => {
          block.remove(&mut txn, "prop:numberStyle");
        }
      }
    }
  }

  /// Finish a note body before writing another root block; empty notes still own
  /// an editable paragraph, just like the existing Markdown note importer.
  pub fn end_footnote_body(&mut self) {
    if let Some(id) = self.content_parent.take() {
      let empty = {
        let txn = self.doc.transact();
        matches!(self.blocks.get(&txn, &id), Some(yrs::Out::YMap(block)) if matches!(block.get(&txn, "sys:children"), Some(yrs::Out::YArray(children)) if children.len(&txn) == 0))
      };
      if empty {
        self.push_paragraph_under(&[], Some(&id));
      }
    }
    self.list_parent_ids.clear();
  }

  /// Enter children of a container created by this builder, retaining the outer
  /// list context for restoration. Never pass an untrusted source-format ID.
  pub fn enter_content_parent(&mut self, parent: String) -> YjsContentContext {
    YjsContentContext {
      parent: self.content_parent.replace(parent),
      list_parents: std::mem::take(&mut self.list_parent_ids),
    }
  }

  pub fn restore_content_parent(&mut self, context: YjsContentContext) {
    self.content_parent = context.parent;
    self.list_parent_ids = context.list_parents;
  }

  /// An ordinary indented continuation belongs to the already-created list
  /// item at that depth; absent ancestors stay in the current content parent.
  pub fn parent_at_list_depth(&self, depth: usize) -> Option<&str> {
    depth
      .checked_sub(1)
      .and_then(|index| self.list_parent_ids.get(index))
      .map(String::as_str)
      .or(self.content_parent.as_deref())
  }

  pub(crate) fn next_id(&mut self) -> String {
    self.counter += 1;
    format!("mcp-block-{}-{:016x}", self.import_id, self.counter)
  }

  fn finish_root_block(&mut self) {
    self.block_count += 1;
    self.list_parent_ids.clear();
  }

  fn attach_block(
    blocks: &yrs::MapRef,
    note_children: &yrs::ArrayRef,
    txn: &mut yrs::TransactionMut<'_>,
    id: &str,
    parent_id: Option<&str>,
  ) {
    if let Some(parent_id) = parent_id
      && let Some(yrs::Out::YMap(parent)) = blocks.get(txn, parent_id)
      && let Some(yrs::Out::YArray(children)) = parent.get(txn, "sys:children")
    {
      children.push_back(txn, id);
    } else {
      note_children.push_back(txn, id);
    }
  }

  pub fn push_paragraph_under(&mut self, segments: &[YjsTextSegment], parent_id: Option<&str>) -> String {
    self.push_paragraph_typed_under(segments, None, parent_id)
  }

  pub fn push_quote_under(&mut self, segments: &[YjsTextSegment], parent_id: Option<&str>) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:paragraph", segments);
      block.insert(&mut txn, "prop:type", "quote");
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  pub fn push_callout_under(
    &mut self,
    kind: &str,
    title: &str,
    foldable: bool,
    default_open: bool,
    parent_id: Option<&str>,
  ) -> String {
    let id = self.next_id();
    let mut txn = self.doc.transact_mut();
    let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:callout", &[]);
    block.insert(&mut txn, "prop:type", kind);
    block.insert(&mut txn, "prop:foldable", foldable);
    block.insert(&mut txn, "prop:defaultOpen", default_open);
    block.insert(&mut txn, "prop:title", yrs::TextPrelim::new(title));
    let (icon, background) = match kind.to_ascii_lowercase().as_str() {
      "warning" | "caution" | "attention" => ("⚠️", "yellow"),
      "danger" | "error" | "failure" | "fail" | "missing" | "bug" => ("⛔", "red"),
      "tip" | "hint" | "important" => ("💡", "green"),
      "success" | "check" | "done" => ("✅", "green"),
      "question" | "help" | "faq" => ("❓", "yellow"),
      "info" | "todo" | "abstract" | "summary" | "tldr" => ("ℹ️", "blue"),
      "example" => ("💡", "purple"),
      "quote" | "cite" => ("💬", "grey"),
      _ => ("💡", "grey"),
    };
    block.insert(&mut txn, "prop:backgroundColorName", background);
    block.insert(
      &mut txn,
      "prop:icon",
      Any::Map(std::sync::Arc::new(std::collections::HashMap::from([
        ("type".to_string(), Any::String("emoji".into())),
        ("unicode".to_string(), Any::String(icon.into())),
      ]))),
    );
    Self::attach_block(
      &self.blocks,
      &self.note_children,
      &mut txn,
      &id,
      parent_id.or(self.content_parent.as_deref()),
    );
    self.block_count += 1;
    id
  }

  /// Fill a newly imported text container before any child owns its body order.
  pub fn set_container_body(&mut self, id: &str, segments: &[YjsTextSegment]) {
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, id) {
      let text = block.insert(&mut txn, "prop:text", yrs::TextPrelim::new(""));
      insert_yjs_segments(&text, &mut txn, 0, segments);
    }
  }

  /// Apply an authored horizontal text alignment on a paragraph, heading or quote block.
  pub fn set_block_text_align(&mut self, id: &str, align: &str) {
    if !matches!(align, "left" | "center" | "right" | "justify") {
      return;
    }
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, id) {
      block.insert(&mut txn, "prop:textAlign", align);
    }
  }

  /// Override the visual background role and surface appearance of an imported callout block.
  pub fn set_callout_presentation(&mut self, id: &str, background_color_name: Option<&str>, appearance: Option<&str>) {
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, id) {
      if let Some(name) = background_color_name.filter(|v| !v.is_empty()) {
        block.insert(&mut txn, "prop:backgroundColorName", name);
      }
      if let Some(mode @ ("soft" | "accent" | "outline")) = appearance {
        block.insert(&mut txn, "prop:appearance", mode);
      }
    }
  }

  /// Persist per-cell background paints (`--myoxus-*` token or `#RRGGBB`) on an imported table block.
  pub fn set_table_cell_backgrounds(&mut self, table_id: &str, backgrounds: &[(usize, usize, String)]) {
    if backgrounds.is_empty() {
      return;
    }
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, table_id) {
      for (row_index, column_index, color) in backgrounds {
        let key = format!("prop:cells.row-{row_index:04}:col-{column_index:04}.backgroundColor");
        block.insert(&mut txn, key.as_str(), color.as_str());
      }
    }
  }

  /// Persist normalized `colspan`/`rowspan` attributes on a builder-created table.
  pub fn set_table_cell_spans(&mut self, table_id: &str, spans: &[crate::table_spans::TableCellSpan]) {
    if spans.is_empty() {
      return;
    }
    let mut txn = self.doc.transact_mut();
    if let Some(yrs::Out::YMap(block)) = self.blocks.get(&txn, table_id) {
      let mut row_count = 0usize;
      let mut col_count = 0usize;
      for key in block.keys(&txn) {
        if let Some(rest) = key.strip_prefix("prop:rows.row-")
          && let Some((idx, field)) = rest.split_once('.')
          && field == "rowId"
          && let Ok(parsed) = idx.parse::<usize>()
        {
          row_count = row_count.max(parsed + 1);
        } else if let Some(rest) = key.strip_prefix("prop:columns.col-")
          && let Some((idx, field)) = rest.split_once('.')
          && field == "columnId"
          && let Ok(parsed) = idx.parse::<usize>()
        {
          col_count = col_count.max(parsed + 1);
        }
      }
      crate::table_spans::write_yjs_table_spans_by_index(&block, &mut txn, row_count, col_count, spans);
    }
  }

  pub(crate) fn push_synced_doc_under(
    &mut self,
    reference: &MarkdownDocumentReference,
    parent_id: Option<&str>,
  ) -> String {
    let id = self.next_id();
    let mut txn = self.doc.transact_mut();
    let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:embed-synced-doc");
    block.insert(&mut txn, "prop:pageId", reference.page_id.as_str());
    block.insert(&mut txn, "prop:style", "syncedDoc");
    block.insert(&mut txn, "prop:index", "a0");
    block.insert(&mut txn, "prop:xywh", "[0,0,800,100]");
    if let Some(description) = &reference.description {
      block.insert(&mut txn, "prop:description", description.as_str());
    }
    if let Some(title) = &reference.title {
      block.insert(&mut txn, "prop:title", title.as_str());
    }
    if let Some(params) = &reference.params {
      block.insert(
        &mut txn,
        "prop:params",
        json_to_yjs_any(params).expect("JSON reference parameters"),
      );
    }
    Self::attach_block(
      &self.blocks,
      &self.note_children,
      &mut txn,
      &id,
      parent_id.or(self.content_parent.as_deref()),
    );
    self.block_count += 1;
    id
  }

  pub fn push_paragraph(&mut self, segments: &[YjsTextSegment]) {
    self.push_paragraph_typed(segments, None);
  }

  pub(crate) fn push_annotation_under(&mut self, body: &str, parent_id: Option<&str>) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      create_yjs_text_block(
        &self.blocks,
        &mut txn,
        &id,
        "myoxus:annotation",
        &[YjsTextSegment::plain(body)],
      );
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  pub fn push_heading(&mut self, level: u8, segments: &[YjsTextSegment]) {
    self.push_paragraph_typed(segments, Some(level.clamp(1, 6)));
  }

  pub fn push_quote(&mut self, segments: &[YjsTextSegment]) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:paragraph", segments);
      block.insert(&mut txn, "prop:type", "quote");
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        self.content_parent.as_deref(),
      );
    }
    self.finish_root_block();
  }

  fn push_paragraph_typed(&mut self, segments: &[YjsTextSegment], heading: Option<u8>) {
    self.push_paragraph_typed_under(segments, heading, None);
    self.list_parent_ids.clear();
  }

  pub fn push_paragraph_typed_under(
    &mut self,
    segments: &[YjsTextSegment],
    heading: Option<u8>,
    parent_id: Option<&str>,
  ) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:paragraph", segments);
      if let Some(level) = heading {
        block.insert(&mut txn, "prop:type", format!("h{level}"));
        block.insert(&mut txn, "prop:collapsed", false);
      }
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  pub(crate) fn push_list_item_under(
    &mut self,
    segments: &[YjsTextSegment],
    ordered: bool,
    order: Option<u64>,
    checked: Option<bool>,
    parent_id: Option<&str>,
  ) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:list", segments);
      if let Some(checked) = checked {
        block.insert(&mut txn, "prop:type", "todo");
        block.insert(&mut txn, "prop:checked", checked);
      } else {
        block.insert(&mut txn, "prop:type", if ordered { "numbered" } else { "bulleted" });
        block.insert(&mut txn, "prop:checked", false);
      }
      if ordered {
        // The native ListProps contract uses a JavaScript number, not bigint.
        block.insert(&mut txn, "prop:order", Any::from(order.unwrap_or(1) as f64));
      }
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  pub fn push_code_under(&mut self, language: &str, text: &str, parent_id: Option<&str>) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:code");
      block.insert(&mut txn, "prop:text", yrs::TextPrelim::new(text));
      block.insert(&mut txn, "prop:language", language);
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  /// Store a complete display-formula source. Parsing and any format-specific
  /// limits belong to the caller; inline math uses `YjsTextSegment::latex`.
  pub fn push_latex_under(&mut self, latex: &str, parent_id: Option<&str>) -> String {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:latex");
      block.insert(&mut txn, "sys:version", 1.0);
      block.insert(&mut txn, "prop:latex", latex);
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
    id
  }

  /// Insert a reference-only `myoxus:database` block pointing to an authoritative
  /// server-backed Database and optional default view without embedding legacy
  /// editor-local schema, view, cell, or row payloads.
  ///
  /// Returns `None` if `database_id` is empty after trimming. Enforces Virgultum's
  /// structural rule that `myoxus:database` is only a direct child of `myoxus:note`:
  /// non-note `parent_id` values hoist cleanly to `self.note_children`.
  pub fn push_database_reference_under(
    &mut self,
    database_id: &str,
    view_id: Option<&str>,
    parent_id: Option<&str>,
  ) -> Option<String> {
    let database_id = database_id.trim();
    if database_id.is_empty() {
      return None;
    }
    let view_id = view_id.map(str::trim).filter(|value| !value.is_empty());
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:database");
      block.insert(&mut txn, "prop:serverDatabaseId", database_id);
      if let Some(view_id) = view_id {
        block.insert(&mut txn, "prop:serverViewId", view_id);
      }
      // `myoxus:database` is only valid as a direct child of `myoxus:note`.
      let note_parent = parent_id.or(self.content_parent.as_deref()).filter(|candidate| {
        matches!(
          self.blocks.get(&txn, candidate),
          Some(yrs::Out::YMap(parent))
            if parent
              .get(&txn, "sys:flavour")
              .and_then(|value| match value {
                yrs::Out::Any(Any::String(flavour)) => Some(crate::resolve_flavour(&flavour) == "myoxus:note"),
                _ => None,
              })
              .unwrap_or(false)
        )
      });
      Self::attach_block(&self.blocks, &self.note_children, &mut txn, &id, note_parent);
    }
    if parent_id.is_none() {
      self.list_parent_ids.clear();
    }
    self.block_count += 1;
    Some(id)
  }

  /// Insert a native `myoxus:table-of-contents` block whose heading-level bounds
  /// are clamped and normalized via [`crate::table_of_contents::normalize_level_range`].
  pub fn push_table_of_contents(
    &mut self,
    min_level: Option<u8>,
    max_level: Option<u8>,
    parent_id: Option<&str>,
  ) -> String {
    let (min_level, max_level) = crate::table_of_contents::normalize_level_range(min_level, max_level);
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:table-of-contents");
      block.insert(&mut txn, "sys:version", 1.0);
      block.insert(&mut txn, "prop:title", "");
      block.insert(&mut txn, "prop:minLevel", f64::from(min_level));
      block.insert(&mut txn, "prop:maxLevel", f64::from(max_level));
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    if parent_id.is_none() {
      self.list_parent_ids.clear();
    }
    self.block_count += 1;
    id
  }

  pub fn push_table_under(
    &mut self,
    rows: &[Vec<Vec<YjsTextSegment>>],
    alignments: &[Option<String>],
    parent_id: Option<&str>,
    header_rows: Option<usize>,
  ) -> Option<String> {
    let id = self.next_id();
    let inserted = {
      let mut txn = self.doc.transact_mut();
      let inserted = create_yjs_table_block(&self.blocks, &mut txn, &id, rows, alignments, header_rows).is_some();
      if inserted {
        Self::attach_block(
          &self.blocks,
          &self.note_children,
          &mut txn,
          &id,
          parent_id.or(self.content_parent.as_deref()),
        );
      }
      inserted
    };
    if inserted {
      if parent_id.is_none() {
        self.list_parent_ids.clear();
      }
      self.block_count += 1;
      Some(id)
    } else {
      None
    }
  }

  pub fn push_list_item(&mut self, segments: &[YjsTextSegment], ordered: bool, depth: usize, checked: Option<bool>) {
    self.push_list_item_with_order(segments, ordered, depth, checked, None);
  }

  /// Add an imported list item with an explicit Word numbering value. The
  /// editor's `order` is a JavaScript number and cannot represent larger u64s.
  pub fn push_list_item_with_order(
    &mut self,
    segments: &[YjsTextSegment],
    ordered: bool,
    depth: usize,
    checked: Option<bool>,
    order: Option<u64>,
  ) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let block = create_yjs_text_block(&self.blocks, &mut txn, &id, "myoxus:list", segments);
      if let Some(checked) = checked {
        block.insert(&mut txn, "prop:type", "todo");
        block.insert(&mut txn, "prop:checked", checked);
      } else {
        block.insert(&mut txn, "prop:type", if ordered { "numbered" } else { "bulleted" });
        block.insert(&mut txn, "prop:checked", false);
      }
      if ordered && let Some(order) = order {
        block.insert(
          &mut txn,
          "prop:order",
          Any::from(order.min(9_007_199_254_740_991) as f64),
        );
      }
      let attached = if depth == 0 {
        false
      } else if let Some(parent_id) = self.list_parent_ids.get(depth - 1) {
        if let Some(yrs::Out::YMap(parent)) = self.blocks.get(&txn, parent_id.as_str())
          && let Some(yrs::Out::YArray(children)) = parent.get(&txn, "sys:children")
        {
          children.push_back(&mut txn, id.as_str());
          true
        } else {
          false
        }
      } else {
        false
      };
      if !attached {
        Self::attach_block(
          &self.blocks,
          &self.note_children,
          &mut txn,
          &id,
          self.content_parent.as_deref(),
        );
      }
    }
    self.list_parent_ids.truncate(depth);
    self.list_parent_ids.push(id);
    self.block_count += 1;
  }

  pub fn push_code(&mut self, language: &str, text: &str) {
    self.push_code_under(language, text, None);
    self.list_parent_ids.clear();
  }

  /// Adds the editor's native Mermaid block without interpreting its source.
  pub fn push_mermaid(&mut self, source: &str, title: &str, caption: &str) {
    self.push_mermaid_under(source, title, caption, None);
    self.list_parent_ids.clear();
  }

  /// Adds a native Mermaid block below the supplied container while keeping
  /// source bytes authoritative and native-only metadata separate.
  pub fn push_mermaid_under(&mut self, source: &str, title: &str, caption: &str, parent_id: Option<&str>) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:mermaid");
      block.insert(&mut txn, "prop:source", yrs::TextPrelim::new(source));
      block.insert(&mut txn, "prop:title", yrs::TextPrelim::new(title));
      if !caption.is_empty() {
        block.insert(&mut txn, "prop:caption", caption);
      }
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        parent_id.or(self.content_parent.as_deref()),
      );
    }
    self.block_count += 1;
  }

  pub fn push_divider(&mut self) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:divider");
      block.insert(&mut txn, "prop:text", yrs::TextPrelim::new(""));
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        self.content_parent.as_deref(),
      );
    }
    self.finish_root_block();
  }

  pub fn push_table(&mut self, rows: &[Vec<Vec<YjsTextSegment>>]) {
    self.push_table_with_alignments(rows, &[]);
  }

  /// Adds a flat table while preserving optional GFM alignment by column index.
  pub fn push_table_with_alignments(&mut self, rows: &[Vec<Vec<YjsTextSegment>>], alignments: &[Option<String>]) {
    if self.push_table_under(rows, alignments, None, None).is_some() {
      self.list_parent_ids.clear();
    }
  }

  /// Preserve the source's consecutive header rows in a native editable table.
  pub fn push_table_with_header_rows(&mut self, rows: &[Vec<Vec<YjsTextSegment>>], header_rows: usize) {
    if self.push_table_under(rows, &[], None, Some(header_rows)).is_some() {
      self.list_parent_ids.clear();
    }
  }

  pub fn push_image(&mut self, source_id: &str, caption: &str) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:image");
      block.insert(&mut txn, "prop:sourceId", source_id);
      block.insert(&mut txn, "prop:caption", caption);
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        self.content_parent.as_deref(),
      );
    }
    self.finish_root_block();
  }

  pub fn push_file(&mut self, source_id: &str, name: &str, mime: &str, size: i64) {
    self.push_file_with_embed(source_id, name, mime, size, false, None);
  }

  /// Insert a `myoxus:attachment` block with explicit inline-embed and viewer
  /// style properties matching Virgultum & `attachment-viewer`.
  ///
  /// Invariant: `prop:size` MUST be encoded as `Any::from(size as f64)` (JS
  /// `number`) rather than `Any::BigInt` to match the Virgultum client schema.
  pub fn push_file_with_embed(
    &mut self,
    source_id: &str,
    name: &str,
    mime: &str,
    size: i64,
    embed: bool,
    style: Option<&str>,
  ) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:attachment");
      block.insert(&mut txn, "prop:sourceId", source_id);
      block.insert(&mut txn, "prop:name", name);
      block.insert(&mut txn, "prop:type", mime);
      block.insert(&mut txn, "prop:size", Any::from(size as f64));
      block.insert(&mut txn, "prop:embed", embed);
      if let Some(style) = style {
        block.insert(&mut txn, "prop:style", style);
      }
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        self.content_parent.as_deref(),
      );
    }
    self.finish_root_block();
  }

  pub fn push_bookmark(&mut self, url: &str, title: &str) {
    let id = self.next_id();
    {
      let mut txn = self.doc.transact_mut();
      let (block, _) = create_yjs_block(&self.blocks, &mut txn, &id, "myoxus:bookmark");
      block.insert(&mut txn, "prop:url", url);
      block.insert(&mut txn, "prop:title", title);
      block.insert(&mut txn, "prop:caption", title);
      block.insert(&mut txn, "prop:style", "horizontal");
      Self::attach_block(
        &self.blocks,
        &self.note_children,
        &mut txn,
        &id,
        self.content_parent.as_deref(),
      );
    }
    self.finish_root_block();
  }

  pub fn block_count(&self) -> usize {
    self.block_count
  }

  /// Latest allocation only when it already materialized a block. Importers
  /// use this after writing content, never to predict or manufacture identities.
  pub fn last_created_block_id(&self) -> Option<String> {
    let id = format!("mcp-block-{}-{:016x}", self.import_id, self.counter);
    self.blocks.get(&self.doc.transact(), &id).map(|_| id)
  }

  /// Bind source fragments only after all native targets exist. A relative
  /// query selects an actual generated block on the newly published Page.
  /// Unresolved names lose only their link, not the authored visible alias.
  pub fn bind_local_bookmark_links(&mut self, targets: &BTreeMap<String, String>) -> usize {
    let mut txn = self.doc.transact_mut();
    let mut missing = 0;
    let blocks = self
      .blocks
      .iter(&txn)
      .filter_map(|(_, value)| match value {
        yrs::Out::YMap(block) => Some(block),
        _ => None,
      })
      .collect::<Vec<_>>();
    for block in blocks {
      let texts = block
        .iter(&txn)
        .filter_map(|(_, value)| match value {
          yrs::Out::YText(text) => Some(text),
          _ => None,
        })
        .collect::<Vec<_>>();
      for text in texts {
        let mut offset = 0;
        for run in text.diff(&txn, |_| ()) {
          let length = match &run.insert {
            yrs::Out::Any(Any::String(text)) => text.len() as u32,
            _ => 1,
          };
          if let Some(Any::String(link)) = run.attributes.as_deref().and_then(|attrs| attrs.get("link"))
            && let Some(name) = link.strip_prefix('#')
          {
            // Targets come from this builder's URI-safe generated identities.
            let value = if let Some(target) = targets.get(name) {
              Any::String(format!("?blockIds={target}").into())
            } else {
              missing += 1;
              Any::Null
            };
            text.format(&mut txn, offset, length, Attrs::from([(Arc::from("link"), value)]));
          }
          offset += length;
        }
      }
    }
    missing
  }

  pub fn state_vector(&self) -> StateVector {
    self.doc.transact().state_vector()
  }

  pub fn encode_state(&self) -> Vec<u8> {
    self.doc.transact().encode_state_as_update_v1(&StateVector::default())
  }

  pub fn encode_diff(&self, state_vector: &StateVector) -> Vec<u8> {
    self.doc.transact().encode_diff_v1(state_vector)
  }

  pub fn encode(self) -> Vec<u8> {
    self.encode_state()
  }
}

pub(crate) fn create_yjs_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  flavour: &str,
) -> (yrs::MapRef, yrs::ArrayRef) {
  let block = blocks.insert(txn, id, yrs::MapPrelim::default());
  block.insert(txn, "sys:id", id);
  block.insert(txn, "sys:flavour", flavour);
  let children = block.insert(txn, "sys:children", yrs::ArrayPrelim::default());
  (block, children)
}

pub(crate) fn insert_yjs_segments(
  text: &yrs::TextRef,
  txn: &mut yrs::TransactionMut<'_>,
  mut offset: u32,
  segments: &[YjsTextSegment],
) {
  for segment in segments {
    let len = segment.text.len() as u32;
    if len > 0 {
      // Explicit attributes (including an empty set) prevent adjacent formatting
      // or semantic atoms from leaking into an admitted rich replacement.
      text.insert_with_attributes(txn, offset, &segment.text, segment.to_attrs().unwrap_or_default());
    }
    offset += len;
  }
}

pub(crate) fn create_yjs_text_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  flavour: &str,
  segments: &[YjsTextSegment],
) -> yrs::MapRef {
  let (block, _) = create_yjs_block(blocks, txn, id, flavour);
  let text = block.insert(txn, "prop:text", yrs::TextPrelim::new(""));
  insert_yjs_segments(&text, txn, 0, segments);
  block
}

pub(crate) fn create_yjs_table_block(
  blocks: &yrs::MapRef,
  txn: &mut yrs::TransactionMut<'_>,
  id: &str,
  rows: &[Vec<Vec<YjsTextSegment>>],
  alignments: &[Option<String>],
  header_rows: Option<usize>,
) -> Option<yrs::MapRef> {
  const MAX_YJS_TABLE_COLS: usize = 100;
  const MAX_YJS_TABLE_CELLS: usize = 100_000;
  let column_count = rows.iter().map(Vec::len).max().unwrap_or(0);
  if rows.is_empty()
    || column_count == 0
    || column_count > MAX_YJS_TABLE_COLS
    || rows.len().saturating_mul(column_count) > MAX_YJS_TABLE_CELLS
    || header_rows.is_some_and(|count| count > rows.len())
  {
    return None;
  }
  let (block, _) = create_yjs_block(blocks, txn, id, "myoxus:table");
  if let Some(count) = header_rows {
    block.insert(txn, "prop:headerRows", count as f64);
  }
  // These keys are also consumed by the editor's fractional-index generator.
  // The nonzero suffix keeps ordinal zeroes from becoming an invalid fraction.
  for row_index in 0..rows.len() {
    let row_id = format!("row-{row_index:04}");
    block.insert(txn, format!("prop:rows.{row_id}.rowId").as_str(), row_id.as_str());
    block.insert(
      txn,
      format!("prop:rows.{row_id}.order").as_str(),
      format!("a0{row_index:08}1").as_str(),
    );
  }
  for column_index in 0..column_count {
    let column_id = format!("col-{column_index:04}");
    block.insert(
      txn,
      format!("prop:columns.{column_id}.columnId").as_str(),
      column_id.as_str(),
    );
    block.insert(
      txn,
      format!("prop:columns.{column_id}.order").as_str(),
      format!("a0{column_index:08}1").as_str(),
    );
    if let Some(alignment @ ("left" | "center" | "right")) = alignments.get(column_index).and_then(Option::as_deref) {
      block.insert(txn, format!("prop:columns.{column_id}.textAlign").as_str(), alignment);
    }
  }
  for (row_index, row) in rows.iter().enumerate() {
    let row_id = format!("row-{row_index:04}");
    for column_index in 0..column_count {
      let column_id = format!("col-{column_index:04}");
      let text = block.insert(
        txn,
        format!("prop:cells.{row_id}:{column_id}.text").as_str(),
        yrs::TextPrelim::new(""),
      );
      if let Some(segments) = row.get(column_index) {
        insert_yjs_segments(&text, txn, 0, segments);
      }
    }
  }
  Some(block)
}

#[cfg(test)]
mod builder_foundation_tests {
  use super::*;
  use crate::{extract_legacy_database_blocks, table_of_contents};
  use yrs::updates::decoder::Decode;

  fn decode_yjs_doc(bytes: &[u8]) -> Doc {
    let doc = Doc::new();
    let update = yrs::Update::decode_v1(bytes).expect("decode update v1");
    let mut txn = doc.transact_mut();
    txn.apply_update(update).expect("apply update");
    drop(txn);
    doc
  }

  #[test]
  fn push_database_reference_under_produces_reference_only_block_and_validates_parent_and_id() {
    let mut builder = YjsDocumentBuilder::new("Embedded DB");
    assert!(builder.push_database_reference_under("", None, None).is_none());
    assert!(builder.push_database_reference_under("   ", Some("v1"), None).is_none());

    let db_id = Uuid::new_v4().to_string();
    let view_id = Uuid::new_v4().to_string();
    // Requesting a non-note parent (callout) must hoist to `myoxus:note`.
    let callout_id = builder.push_callout_under("info", "", false, true, None);
    let block_id = builder
      .push_database_reference_under(
        &format!("  {db_id}  "),
        Some(&format!("  {view_id}  ")),
        Some(&callout_id),
      )
      .expect("trimmed database reference inserted");
    let bytes = builder.encode();

    let blocks = extract_legacy_database_blocks(&bytes).expect("extract database blocks");
    assert_eq!(blocks.len(), 1);
    assert_eq!(blocks[0].block_id, block_id);
    assert_eq!(blocks[0].server_database_id.as_deref(), Some(db_id.as_str()));
    assert_eq!(blocks[0].server_view_id.as_deref(), Some(view_id.as_str()));
    assert!(
      blocks[0].is_reference_only(),
      "imported database reference must contain zero legacy editor-local payload"
    );

    // Verify `myoxus:database` is NOT attached under the callout block.
    let doc = decode_yjs_doc(&bytes);
    let yblocks = doc.get_or_insert_map("blocks");
    let txn = doc.transact();
    if let Some(yrs::Out::YMap(callout)) = yblocks.get(&txn, callout_id.as_str())
      && let Some(yrs::Out::YArray(children)) = callout.get(&txn, "sys:children")
    {
      assert_eq!(children.len(&txn), 0, "database reference must hoist out of callout");
    }
  }

  #[test]
  fn push_table_of_contents_normalizes_bounds_resets_list_state_and_validates() {
    let mut builder = YjsDocumentBuilder::new("TOC Page");
    builder.push_list_item(&[YjsTextSegment::plain("Item")], false, 0, None);
    let id_default = builder.push_table_of_contents(None, None, None);
    let id_valid = builder.push_table_of_contents(Some(2), Some(5), None);
    let id_inverted = builder.push_table_of_contents(Some(5), Some(2), None);
    let id_clamped = builder.push_table_of_contents(Some(0), Some(9), None);
    // Depth-1 list item after root TOC must not attach to the preceding list.
    builder.push_list_item(&[YjsTextSegment::plain("After TOC")], false, 1, None);
    let bytes = builder.encode();

    table_of_contents::validate_snapshot(&bytes).expect("table-of-contents blocks must validate cleanly");

    let doc = decode_yjs_doc(&bytes);
    let yblocks = doc.get_or_insert_map("blocks");
    let txn = doc.transact();
    for (block_id, expected_min, expected_max) in [
      (&id_default, 1.0_f64, 3.0_f64),
      (&id_valid, 2.0_f64, 5.0_f64),
      (&id_inverted, 5.0_f64, 5.0_f64),
      (&id_clamped, 1.0_f64, 6.0_f64),
    ] {
      let Some(yrs::Out::YMap(map)) = yblocks.get(&txn, block_id.as_str()) else {
        panic!("missing TOC block {block_id}");
      };
      assert_eq!(map.get(&txn, "sys:version"), Some(yrs::Out::Any(Any::from(1.0_f64))));
      assert_eq!(
        map.get(&txn, "prop:title"),
        Some(yrs::Out::Any(Any::String(Arc::from(""))))
      );
      assert_eq!(
        map.get(&txn, "prop:minLevel"),
        Some(yrs::Out::Any(Any::from(expected_min)))
      );
      assert_eq!(
        map.get(&txn, "prop:maxLevel"),
        Some(yrs::Out::Any(Any::from(expected_max)))
      );
    }
  }
}
