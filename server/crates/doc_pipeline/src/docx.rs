// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Office document parser backed by the shared pure-Rust `craft-libs` codecs.
//!
//! Extracts structured headings, paragraphs, lists, pipe-separated Markdown
//! tables, footnotes/endnotes, and core metadata uniformly from `.docx`,
//! `.doc`, `.odt`/`.fodt`, and `.rtf` through `craft_wordmodel::Document`.

use std::collections::{BTreeSet, HashMap};

use craft_wordmodel::{Block, Document, InlineObject, Paragraph, PartKind, Table};

use crate::error::{PipelineError, Result};
use crate::types::{ChunkType, DocumentFormat, ParsedDocument, TextChunk};

/// Upper input size cap matching the server Office import ceiling.
const MAX_OFFICE_INPUT_BYTES: usize = 100 * 1024 * 1024;
/// Maximum extracted chunks to prevent pathological chunk amplification.
const MAX_EXTRACTED_CHUNKS: usize = 50_000;

/// Parse a DOCX document from raw bytes.
///
/// Convenience wrapper around [`parse_office`] for callers that explicitly
/// target DOCX.
#[tracing::instrument(skip(data), fields(data_len = data.len()))]
pub fn parse_docx(data: &[u8]) -> Result<ParsedDocument> {
  parse_office(data, DocumentFormat::Docx)
}

/// Parse an Office document (`.docx`, `.doc`, `.odt`/`.fodt`, or `.rtf`) via
/// the shared `craft-libs` codecs into structured chunks and metadata.
///
/// # Errors
/// - [`PipelineError::Encrypted`] when the document requires a password.
/// - [`PipelineError::ParseError`] when the input exceeds bounds or is malformed.
/// - [`PipelineError::NoContent`] when no extractable text is present.
#[tracing::instrument(skip(data), fields(format = %format, data_len = data.len()))]
pub fn parse_office(data: &[u8], format: DocumentFormat) -> Result<ParsedDocument> {
  if data.is_empty() {
    return Err(PipelineError::ParseError("empty Office document input".into()));
  }
  if data.len() > MAX_OFFICE_INPUT_BYTES {
    return Err(PipelineError::ParseError(format!(
      "Office document exceeds {} byte limit",
      MAX_OFFICE_INPUT_BYTES
    )));
  }

  let doc = decode_wordmodel(data, &format)?;
  extract_document(&doc, format)
}

fn decode_wordmodel(data: &[u8], format: &DocumentFormat) -> Result<Document> {
  const MAX_DOCX_PART_BYTES: u64 = 64 * 1024 * 1024;
  const MAX_DOCX_TOTAL_BYTES: u64 = 128 * 1024 * 1024;
  const MAX_DOCX_XML_ELEMENTS: usize = 2_000_000;
  const MAX_DOC_PARAGRAPHS: usize = 200_000;

  match format {
    DocumentFormat::Docx => craft_docx::read_with_limits(
      data,
      None,
      MAX_DOCX_PART_BYTES,
      MAX_DOCX_TOTAL_BYTES,
      MAX_DOCX_XML_ELEMENTS,
    )
    .map_err(|err| match err {
      craft_docx::DocxError::PasswordRequired | craft_docx::DocxError::WrongPassword => PipelineError::Encrypted,
      other => PipelineError::ParseError(format!("failed to parse DOCX: {other}")),
    }),
    DocumentFormat::Doc => craft_doc_binary::read_limited(data, None, MAX_DOC_PARAGRAPHS).map_err(|err| match err {
      craft_doc_binary::DocbinError::PasswordRequired | craft_doc_binary::DocbinError::WrongPassword => {
        PipelineError::Encrypted
      }
      other => PipelineError::ParseError(format!("failed to parse DOC: {other}")),
    }),
    DocumentFormat::Odt => {
      if craft_odf::text::is_encrypted(data) {
        return Err(PipelineError::Encrypted);
      }
      let odt_limits = craft_odf::text::TextLimits {
        max_entry: MAX_DOCX_PART_BYTES,
        max_total: MAX_DOCX_TOTAL_BYTES,
        max_xml_elements: MAX_DOCX_XML_ELEMENTS,
        max_blocks: MAX_DOC_PARAGRAPHS,
      };
      if crate::router::is_flat_odt_text_xml(data) {
        craft_odf::text::import_flat_with_limits(data, odt_limits)
          .map_err(|err| PipelineError::ParseError(format!("failed to parse FODT: {err}")))
      } else {
        craft_odf::text::import_with_limits(data, odt_limits)
          .map_err(|err| PipelineError::ParseError(format!("failed to parse ODT: {err}")))
      }
    }
    DocumentFormat::Rtf => craft_rtf::doc::import_with_limits(
      data,
      MAX_DOC_PARAGRAPHS,
      usize::try_from(MAX_DOCX_TOTAL_BYTES).unwrap_or(usize::MAX),
    )
    .map_err(|err| PipelineError::ParseError(format!("failed to parse RTF: {err}"))),
    other => Err(PipelineError::UnsupportedFormat(format!(
      "unsupported Office format: {other}"
    ))),
  }
}

#[derive(Debug, Clone)]
enum ElementKind {
  Heading(u8),
  Paragraph,
  Table,
}

#[derive(Debug, Clone)]
struct DocElement {
  kind: ElementKind,
  text: String,
}

fn extract_document(doc: &Document, format: DocumentFormat) -> Result<ParsedDocument> {
  let mut metadata = HashMap::new();
  for (key, value) in [
    ("title", doc.core.title.trim()),
    ("creator", doc.core.creator.trim()),
    ("subject", doc.core.subject.trim()),
    ("description", doc.core.description.trim()),
    ("keywords", doc.core.keywords.trim()),
    ("category", doc.core.category.trim()),
  ] {
    if !value.is_empty() {
      metadata.insert(key.to_string(), value.to_string());
    }
  }
  let meta_title = metadata.get("title").cloned();

  let mut elements = Vec::new();
  let mut referenced_notes = BTreeSet::new();
  let mut pending_textboxes = Vec::new();
  let mut seen_textboxes = BTreeSet::new();
  collect_blocks(
    &doc.body,
    doc,
    &mut elements,
    Some(&mut referenced_notes),
    Some((&mut pending_textboxes, &mut seen_textboxes)),
  );

  // Traverse visible Shape / Group text boxes (including any nested boxes or
  // footnotes referenced inside them), guarded against cycles by `seen_textboxes`.
  let mut tb_idx = 0usize;
  while tb_idx < pending_textboxes.len() && elements.len() < MAX_EXTRACTED_CHUNKS {
    let id = pending_textboxes[tb_idx];
    tb_idx += 1;
    if let Some(part) = doc.parts.get(&id).filter(|part| matches!(part.kind, PartKind::TextBox)) {
      collect_blocks(
        &part.blocks,
        doc,
        &mut elements,
        Some(&mut referenced_notes),
        Some((&mut pending_textboxes, &mut seen_textboxes)),
      );
    }
  }

  // Include only footnotes/endnotes referenced from visible (non-deleted,
  // non-hidden) body or text-box content in deterministic ID order for search/RAG recall.
  for id in referenced_notes {
    if elements.len() >= MAX_EXTRACTED_CHUNKS {
      break;
    }
    if let Some(part) = doc
      .parts
      .get(&id)
      .filter(|part| matches!(part.kind, PartKind::Footnote | PartKind::Endnote))
    {
      collect_blocks(&part.blocks, doc, &mut elements, None, None);
    }
  }

  let mut full_text = String::new();
  let mut chunks = Vec::new();
  let mut chunk_index: usize = 0;

  for elem in &elements {
    let trimmed = elem.text.trim();
    if trimmed.is_empty() {
      continue;
    }

    let display_text = match elem.kind {
      ElementKind::Heading(level) => {
        let prefix = "#".repeat(level.clamp(1, 6) as usize);
        format!("{prefix} {trimmed}")
      }
      ElementKind::Paragraph | ElementKind::Table => trimmed.to_string(),
    };

    let chunk_type = match elem.kind {
      ElementKind::Heading(_) => ChunkType::Heading,
      ElementKind::Table => ChunkType::Table,
      ElementKind::Paragraph => ChunkType::Text,
    };

    if !full_text.is_empty() {
      full_text.push('\n');
    }
    let start_offset = full_text.len();
    full_text.push_str(&display_text);
    let end_offset = full_text.len();

    chunks.push(TextChunk {
      content: display_text,
      index: chunk_index,
      start_offset: Some(start_offset),
      end_offset: Some(end_offset),
      token_count: None,
      chunk_type,
    });
    chunk_index += 1;
  }

  if chunks.is_empty() {
    tracing::warn!(%format, "Office document contained no extractable text");
    return Err(PipelineError::NoContent);
  }

  let title = meta_title.or_else(|| {
    chunks.iter().find_map(|c| {
      if matches!(c.chunk_type, ChunkType::Heading) {
        Some(c.content.trim_start_matches('#').trim().to_string())
      } else {
        None
      }
    })
  });

  tracing::info!(
    %format,
    chunks = chunks.len(),
    text_bytes = full_text.len(),
    title = ?title,
    "Office document parsed successfully"
  );

  Ok(ParsedDocument {
    title,
    text: full_text,
    chunks,
    metadata,
    language: None,
    format,
    page_count: None,
  })
}

type TextBoxCollector<'a> = (&'a mut Vec<u32>, &'a mut BTreeSet<u32>);

fn collect_blocks(
  blocks: &[std::sync::Arc<Block>],
  doc: &Document,
  out: &mut Vec<DocElement>,
  mut referenced_notes: Option<&mut BTreeSet<u32>>,
  mut textboxes: Option<TextBoxCollector<'_>>,
) {
  for block in blocks {
    if out.len() >= MAX_EXTRACTED_CHUNKS {
      return;
    }
    match block.as_ref() {
      Block::Para(para) => {
        let tb = textboxes.as_mut().map(|(q, s)| (&mut **q, &mut **s));
        let text = clean_paragraph_text(para, doc, referenced_notes.as_deref_mut(), tb);
        if text.is_empty() {
          continue;
        }
        let resolved_para = doc.styles.resolve_para(&para.props);
        if let Some(level) = detect_heading_level(para, &resolved_para, doc) {
          out.push(DocElement {
            kind: ElementKind::Heading(level),
            text,
          });
        } else if resolved_para.numbering.is_some_and(|n| n.num != 0) {
          out.push(DocElement {
            kind: ElementKind::Paragraph,
            text: format!("- {text}"),
          });
        } else {
          out.push(DocElement {
            kind: ElementKind::Paragraph,
            text,
          });
        }
      }
      Block::Table(table) => {
        let tb = textboxes.as_mut().map(|(q, s)| (&mut **q, &mut **s));
        let rendered = render_table_markdown(table, doc, referenced_notes.as_deref_mut(), tb);
        if !rendered.is_empty() {
          out.push(DocElement {
            kind: ElementKind::Table,
            text: rendered,
          });
        }
      }
    }
  }
}

fn push_clean_text(out: &mut String, slice: &str) {
  for ch in slice.chars() {
    match ch {
      '\u{FFFC}' | '\0' | '\r' => {}
      '\t' => out.push(' '),
      other => out.push(other),
    }
  }
}

/// Extract visible paragraph text while excluding tracked deletions (`w:del`)
/// and hidden runs (`w:vanish`), expanding visible inline objects (fields,
/// equations, ruby), and collecting only visible footnote/endnote and text-box
/// story references.
///
/// Walks `para.text.char_indices()` alongside a peekable `para.run_ranges()`
/// iterator (falling back to `&para.mark` for any bytes outside run spans) so
/// `obj_idx` never desynchronizes and trailing characters are never dropped.
fn clean_paragraph_text(
  para: &Paragraph,
  doc: &Document,
  mut referenced_notes: Option<&mut BTreeSet<u32>>,
  mut textboxes: Option<TextBoxCollector<'_>>,
) -> String {
  let mut out = String::with_capacity(para.text.len());
  let mut obj_idx = 0usize;
  let para_style = para.props.style.as_deref();
  let mut runs = para.run_ranges().peekable();
  let mut cached_run_end = 0usize;
  let mut cached_visible = false;
  let mut cached_in_run = false;
  let mark_resolved = doc.styles.resolve_char(para_style, &para.mark);
  let mark_visible = mark_resolved.del.is_none() && !mark_resolved.hidden;

  for (byte_idx, ch) in para.text.char_indices() {
    while runs.peek().is_some_and(|(range, _)| range.end <= byte_idx) {
      runs.next();
      cached_in_run = false;
    }
    let visible = if let Some((range, run_props)) = runs.peek()
      && range.contains(&byte_idx)
    {
      if !cached_in_run || range.end != cached_run_end {
        let resolved = doc.styles.resolve_char(para_style, run_props);
        cached_visible = resolved.del.is_none() && !resolved.hidden;
        cached_run_end = range.end;
        cached_in_run = true;
      }
      cached_visible
    } else {
      mark_visible
    };

    if ch == '\u{FFFC}' {
      if visible && let Some(obj) = para.objects.get(obj_idx) {
        if let InlineObject::NoteRef { id, .. } = obj
          && let Some(notes) = referenced_notes.as_deref_mut()
        {
          notes.insert(*id);
        }
        if let Some((queue, seen)) = textboxes.as_mut() {
          let mut visible_boxes = Vec::new();
          collect_visible_textboxes(obj, &mut visible_boxes, 0);
          for story_id in visible_boxes {
            if seen.insert(story_id) {
              queue.push(story_id);
            }
          }
        }
        push_clean_text(&mut out, obj.plain_text());
      }
      obj_idx += 1;
    } else if visible {
      match ch {
        '\0' | '\r' => {}
        '\t' => out.push(' '),
        other => out.push(other),
      }
    }
  }

  out.trim().to_string()
}

fn collect_visible_textboxes(obj: &InlineObject, out: &mut Vec<u32>, depth: usize) {
  if depth > 16 {
    return;
  }
  match obj {
    InlineObject::Shape { float, story, .. } if !float.hidden => {
      if let Some(id) = story {
        out.push(*id);
      }
    }
    InlineObject::Group { float, children, .. } if !float.hidden => {
      for child in children {
        collect_visible_textboxes(&child.obj, out, depth + 1);
      }
    }
    _ => {}
  }
}

fn detect_heading_level(
  para: &Paragraph,
  resolved: &craft_wordmodel::resolve::ResolvedPara,
  doc: &Document,
) -> Option<u8> {
  // 1. Direct paragraph outline level always wins (`9` = explicit body-text demotion).
  if let Some(level) = para.props.outline_level {
    return (level < 9).then(|| level.saturating_add(1).min(6));
  }
  // 2. Walk the paragraph style chain from most-specific to base so a child
  //    style's `outline_level = 9` (e.g. `TOCHeading`) demotes its parent,
  //    while `Title` / derived heading styles match BEFORE reaching `Normal`'s
  //    or `docDefaults`'s body-text `outline_level = 9`.
  if let Some(style_id) = para.props.style.as_deref() {
    if doc.styles.get(style_id).is_some() {
      for style in doc
        .styles
        .chain(style_id)
        .into_iter()
        .rev()
        .filter(|s| s.kind == craft_wordmodel::StyleKind::Paragraph)
      {
        if let Some(level) = style.para.outline_level {
          return (level < 9).then(|| level.saturating_add(1).min(6));
        }
        if let Some(level) =
          heading_level_from_style_name(&style.id).or_else(|| heading_level_from_style_name(&style.name))
        {
          return Some(level);
        }
      }
    } else if let Some(level) = heading_level_from_style_name(style_id) {
      return Some(level);
    }
  }
  resolved
    .outline_level
    .filter(|&level| level < 9)
    .map(|level| level.saturating_add(1).min(6))
}

fn heading_level_from_style_name(name: &str) -> Option<u8> {
  let lower = name.trim().to_lowercase();
  if lower == "title" {
    return Some(1);
  }
  for prefix in ["heading ", "heading", "überschrift ", "überschrift"] {
    if let Some(rest) = lower.strip_prefix(prefix)
      && let Ok(level) = rest.trim().parse::<u8>()
      && (1..=6).contains(&level)
    {
      return Some(level);
    }
  }
  None
}

fn render_table_markdown(
  table: &Table,
  doc: &Document,
  mut referenced_notes: Option<&mut BTreeSet<u32>>,
  mut textboxes: Option<TextBoxCollector<'_>>,
) -> String {
  let mut rows_text: Vec<Vec<String>> = Vec::with_capacity(table.rows.len());
  for row in &table.rows {
    let mut cells_text = Vec::with_capacity(row.cells.len());
    for cell in &row.cells {
      let mut parts = Vec::new();
      for block in &cell.blocks {
        match block.as_ref() {
          Block::Para(para) => {
            let tb = textboxes.as_mut().map(|(q, s)| (&mut **q, &mut **s));
            let text = clean_paragraph_text(para, doc, referenced_notes.as_deref_mut(), tb);
            if !text.is_empty() {
              parts.push(text);
            }
          }
          Block::Table(nested) => {
            let tb = textboxes.as_mut().map(|(q, s)| (&mut **q, &mut **s));
            let nested_text = render_table_markdown(nested, doc, referenced_notes.as_deref_mut(), tb);
            if !nested_text.is_empty() {
              parts.push(nested_text.replace('\n', " "));
            }
          }
        }
      }
      let joined = parts.join(" ").replace('\n', " ").replace('|', "\\|");
      cells_text.push(joined);
    }
    if cells_text.iter().any(|c| !c.is_empty()) {
      rows_text.push(cells_text);
    }
  }
  if rows_text.is_empty() {
    return String::new();
  }
  let col_count = rows_text.iter().map(Vec::len).max().unwrap_or(0);
  if col_count == 0 {
    return String::new();
  }

  let mut lines = Vec::with_capacity(rows_text.len() + 1);
  for (row_idx, row) in rows_text.iter().enumerate() {
    let mut padded = Vec::with_capacity(col_count);
    for col in 0..col_count {
      padded.push(row.get(col).map(String::as_str).unwrap_or(""));
    }
    lines.push(format!("| {} |", padded.join(" | ")));
    if row_idx == 0 {
      let sep = vec!["---"; col_count].join(" | ");
      lines.push(format!("| {sep} |"));
    }
  }
  lines.join("\n")
}

#[cfg(test)]
mod tests {
  use std::sync::Arc;

  use craft_wordmodel::{Block, Cell, CharProps, Document, ParaProps, Paragraph, Part, PartKind, Row, Table};

  use super::*;

  fn sample_document() -> Document {
    let mut doc = Document::new();
    doc.core.title = "Architecture Specification".into();
    doc.core.creator = "Myoxus Team".into();

    let mut heading = Paragraph::with_text("Overview", CharProps::default());
    heading.props = ParaProps {
      style: Some("Heading1".into()),
      outline_level: Some(0),
      ..Default::default()
    };

    let mut body = Paragraph::with_text("Unified Office parsing via craft-libs.", CharProps::default());
    body
      .insert_object(
        body.text.len(),
        craft_wordmodel::InlineObject::NoteRef {
          id: 1,
          kind: craft_wordmodel::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .expect("insert footnote ref");

    let table = Table {
      rows: vec![
        Row {
          cells: vec![Cell::with_text("Format"), Cell::with_text("Status")],
          ..Default::default()
        },
        Row {
          cells: vec![Cell::with_text("ODT"), Cell::with_text("Supported")],
          ..Default::default()
        },
      ],
      ..Default::default()
    };

    doc.body = vec![
      Arc::new(Block::Para(heading)),
      Arc::new(Block::Para(body)),
      Arc::new(Block::Table(table)),
    ];
    doc.parts.insert(
      1,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
          "Footnote detail for RAG.",
          CharProps::default(),
        )))],
        body: Default::default(),
      },
    );
    doc
  }

  #[test]
  fn parse_docx_extracts_headings_paragraphs_tables_footnotes_and_metadata() {
    let bytes = craft_docx::write(&sample_document()).expect("write docx");
    let parsed = parse_docx(&bytes).expect("parse docx");
    assert_eq!(parsed.format, DocumentFormat::Docx);
    assert_eq!(parsed.title.as_deref(), Some("Architecture Specification"));
    assert_eq!(parsed.metadata.get("creator").map(String::as_str), Some("Myoxus Team"));
    assert!(
      parsed
        .chunks
        .iter()
        .any(|c| c.chunk_type == ChunkType::Heading && c.content == "# Overview")
    );
    assert!(
      parsed
        .chunks
        .iter()
        .any(|c| c.chunk_type == ChunkType::Table && c.content.contains("| Format | Status |"))
    );
    assert!(parsed.text.contains("Footnote detail for RAG."));
  }

  #[test]
  fn parse_doc_odt_fodt_and_rtf_through_shared_codecs() {
    let doc_model = sample_document();

    let doc_bytes = craft_doc_binary::write(&doc_model).expect("write doc");
    let parsed_doc = parse_office(&doc_bytes, DocumentFormat::Doc).expect("parse doc");
    assert_eq!(parsed_doc.format, DocumentFormat::Doc);
    assert!(parsed_doc.text.contains("Unified Office parsing via craft-libs."));
    assert!(parsed_doc.chunks.iter().any(|c| c.chunk_type == ChunkType::Table));

    let odt_bytes = craft_odf::text::export(&doc_model).expect("export odt");
    let parsed_odt = parse_office(&odt_bytes, DocumentFormat::Odt).expect("parse odt");
    assert_eq!(parsed_odt.format, DocumentFormat::Odt);
    assert!(parsed_odt.text.contains("Unified Office parsing via craft-libs."));
    assert!(parsed_odt.chunks.iter().any(|c| c.chunk_type == ChunkType::Table));

    let fodt_bytes = craft_odf::text::export_flat(&doc_model).expect("export fodt");
    let parsed_fodt = parse_office(&fodt_bytes, DocumentFormat::Odt).expect("parse fodt");
    assert_eq!(parsed_fodt.format, DocumentFormat::Odt);
    assert!(parsed_fodt.text.contains("Unified Office parsing via craft-libs."));

    let rtf_bytes = br"{\rtf1\ansi\pard\outlinelevel0 Intro\par\pard Hello RTF chunk!\par}";
    let parsed_rtf = parse_office(rtf_bytes, DocumentFormat::Rtf).expect("parse rtf");
    assert_eq!(parsed_rtf.format, DocumentFormat::Rtf);
    assert!(parsed_rtf.text.contains("Hello RTF chunk!"));
  }

  #[test]
  fn encrypted_docx_and_odt_return_pipeline_error_encrypted() {
    let doc_model = sample_document();

    let plain_docx = craft_docx::write(&doc_model).expect("write docx");
    let encrypted_docx = craft_docx::encrypt(&plain_docx, "secret").expect("encrypt docx");
    assert!(matches!(
      parse_office(&encrypted_docx, DocumentFormat::Docx),
      Err(PipelineError::Encrypted)
    ));

    let plain_odt = craft_odf::text::export(&doc_model).expect("export odt");
    let encrypted_odt = craft_odf::text::encrypt(&plain_odt, "secret").expect("encrypt odt");
    assert!(matches!(
      parse_office(&encrypted_odt, DocumentFormat::Odt),
      Err(PipelineError::Encrypted)
    ));
  }

  #[test]
  fn empty_docx_returns_no_content() {
    let empty = Document::new();
    let bytes = craft_docx::write(&empty).expect("write empty docx");
    assert!(matches!(parse_docx(&bytes), Err(PipelineError::NoContent)));
  }

  #[test]
  fn excludes_deleted_hidden_and_unreferenced_footnotes_and_preserves_chunk_offsets() {
    let mut doc = Document::new();
    doc.core.title = "Redaction Guard".into();

    let mut para = Paragraph::with_text("Visible ", CharProps::default());
    para.text.push_str("DeletedSecret ");
    para.runs.push(craft_wordmodel::para::Run {
      len: "DeletedSecret ".len(),
      props: CharProps {
        del: Some(1),
        ..Default::default()
      },
    });
    para.text.push_str("HiddenSecret ");
    para.runs.push(craft_wordmodel::para::Run {
      len: "HiddenSecret ".len(),
      props: CharProps {
        hidden: Some(true),
        ..Default::default()
      },
    });
    para.text.push_str("Keep");
    para.runs.push(craft_wordmodel::para::Run {
      len: "Keep".len(),
      props: CharProps::default(),
    });
    para
      .insert_object(
        para.text.len(),
        InlineObject::Field {
          instr: "DATE".into(),
          result: " 2026-12-06".into(),
          locked: false,
          dirty: false,
          code: false,
          form: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();

    let second = Paragraph::with_text("Second paragraph.", CharProps::default());
    doc.body = vec![Arc::new(Block::Para(para)), Arc::new(Block::Para(second))];
    // Orphaned footnote never referenced in visible body must not leak into RAG text.
    doc.parts.insert(
      99,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
          "OrphanedNoteSecret",
          CharProps::default(),
        )))],
        body: Default::default(),
      },
    );

    let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
    assert!(parsed.text.contains("Visible Keep 2026-12-06"), "{}", parsed.text);
    assert!(!parsed.text.contains("DeletedSecret"), "{}", parsed.text);
    assert!(!parsed.text.contains("HiddenSecret"), "{}", parsed.text);
    assert!(!parsed.text.contains("OrphanedNoteSecret"), "{}", parsed.text);

    for chunk in &parsed.chunks {
      let start = chunk.start_offset.expect("start_offset");
      let end = chunk.end_offset.expect("end_offset");
      assert_eq!(
        &parsed.text[start..end],
        chunk.content,
        "chunk slice must match content exactly"
      );
    }

    // Encrypted `.docx` is classified as Docx (not Doc) even under `application/msword`.
    let plain_docx = craft_docx::write(&sample_document()).unwrap();
    let encrypted_docx = craft_docx::encrypt(&plain_docx, "pw").unwrap();
    assert_eq!(
      crate::router::detect_format(&encrypted_docx, None),
      DocumentFormat::Docx
    );
    let parser = crate::pipeline::DefaultDocumentParser::new(crate::pipeline::ParserConfig::default());
    assert!(matches!(
      parser.parse(&encrypted_docx, "application/msword; charset=binary", "locked.bin"),
      Err(PipelineError::Encrypted)
    ));
  }

  #[test]
  fn outline_level_demotion_and_multiline_table_cells_are_handled_accurately() {
    let mut doc = Document::new();
    let styles = Arc::make_mut(&mut doc.styles);
    styles.styles.push(craft_wordmodel::Style {
      id: "Normal".into(),
      name: "Normal".into(),
      kind: craft_wordmodel::StyleKind::Paragraph,
      para: ParaProps {
        outline_level: Some(9),
        ..Default::default()
      },
      ..Default::default()
    });
    styles.styles.push(craft_wordmodel::Style {
      id: "Title".into(),
      name: "Title".into(),
      kind: craft_wordmodel::StyleKind::Paragraph,
      based_on: Some("Normal".into()),
      ..Default::default()
    });
    styles.styles.push(craft_wordmodel::Style {
      id: "DemotedHeading1".into(),
      name: "Heading 1".into(),
      kind: craft_wordmodel::StyleKind::Paragraph,
      based_on: Some("Heading1".into()),
      para: ParaProps {
        outline_level: Some(9),
        ..Default::default()
      },
      ..Default::default()
    });
    styles.styles.push(craft_wordmodel::Style {
      id: "DerivedDocTitle".into(),
      name: "Document Title".into(),
      kind: craft_wordmodel::StyleKind::Paragraph,
      based_on: Some("Title".into()),
      ..Default::default()
    });
    styles.styles.push(craft_wordmodel::Style {
      id: "GermanH1".into(),
      name: "Überschrift 1".into(),
      kind: craft_wordmodel::StyleKind::Paragraph,
      based_on: Some("Normal".into()),
      ..Default::default()
    });

    let mut demoted_direct = Paragraph::with_text("Direct demoted heading", CharProps::default());
    demoted_direct.props = ParaProps {
      style: Some("Heading1".into()),
      outline_level: Some(9),
      ..Default::default()
    };
    let mut demoted_style = Paragraph::with_text("Style-demoted heading", CharProps::default());
    demoted_style.props = ParaProps {
      style: Some("DemotedHeading1".into()),
      ..Default::default()
    };
    let mut derived_title = Paragraph::with_text("Inherited title", CharProps::default());
    derived_title.props = ParaProps {
      style: Some("DerivedDocTitle".into()),
      ..Default::default()
    };
    let mut german_h1 = Paragraph::with_text("Kapitel Eins", CharProps::default());
    german_h1.props = ParaProps {
      style: Some("GermanH1".into()),
      ..Default::default()
    };
    let multiline_cell = Cell {
      blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
        "Line A\nLine B",
        CharProps::default(),
      )))],
      ..Default::default()
    };
    let table = Table {
      rows: vec![Row {
        cells: vec![multiline_cell, Cell::with_text("Col 2")],
        ..Default::default()
      }],
      ..Default::default()
    };
    doc.body = vec![
      Arc::new(Block::Para(demoted_direct)),
      Arc::new(Block::Para(demoted_style)),
      Arc::new(Block::Para(derived_title)),
      Arc::new(Block::Para(german_h1)),
      Arc::new(Block::Table(table)),
    ];

    let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
    let headings: Vec<&str> = parsed
      .chunks
      .iter()
      .filter(|c| c.chunk_type == ChunkType::Heading)
      .map(|c| c.content.as_str())
      .collect();
    assert_eq!(
      headings,
      vec!["# Inherited title", "# Kapitel Eins"],
      "direct and style-level outline_level=9 must demote headings while based_on Title and localized Überschrift 1 promote even when Normal has outline_level=9: {:?}",
      parsed.chunks
    );
    let table_chunk = parsed
      .chunks
      .iter()
      .find(|c| c.chunk_type == ChunkType::Table)
      .expect("table chunk");
    assert!(
      table_chunk.content.contains("| Line A Line B | Col 2 |"),
      "cell newlines must be flattened inside Markdown table row: {}",
      table_chunk.content
    );
  }

  #[test]
  fn textbox_stories_and_footnotes_inside_shapes_are_extracted() {
    let mut doc = Document::new();
    let mut anchor_para = Paragraph::with_text("Body before box.", CharProps::default());
    anchor_para
      .insert_object(
        anchor_para.text.len(),
        craft_wordmodel::InlineObject::Shape {
          kind: craft_wordmodel::para::ShapeKind::TextBox,
          w: 144.0,
          h: 72.0,
          fill: None,
          stroke: None,
          stroke_width: 0.75,
          float: Default::default(),
          story: Some(10),
          freeform: None,
          effects: Default::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();
    anchor_para
      .insert_object(
        anchor_para.text.len(),
        craft_wordmodel::InlineObject::Shape {
          kind: craft_wordmodel::para::ShapeKind::TextBox,
          w: 144.0,
          h: 72.0,
          fill: None,
          stroke: None,
          stroke_width: 0.75,
          float: craft_wordmodel::para::Float {
            hidden: true,
            ..Default::default()
          },
          story: Some(11),
          freeform: None,
          effects: Default::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      )
      .unwrap();
    doc.body = vec![Arc::new(Block::Para(anchor_para))];

    let mut tb_para = Paragraph::with_text("Callout box insight", CharProps::default());
    tb_para
      .insert_object(
        tb_para.text.len(),
        craft_wordmodel::InlineObject::NoteRef {
          id: 20,
          kind: craft_wordmodel::para::NoteKind::Footnote,
          custom: String::new(),
        },
        &CharProps::default(),
      )
      .unwrap();
    doc.parts.insert(
      10,
      Part {
        kind: PartKind::TextBox,
        blocks: vec![Arc::new(Block::Para(tb_para))],
        body: Default::default(),
      },
    );
    doc.parts.insert(
      11,
      Part {
        kind: PartKind::TextBox,
        blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
          "HiddenSelectionPaneTextBox",
          CharProps::default(),
        )))],
        body: Default::default(),
      },
    );
    doc.parts.insert(
      20,
      Part {
        kind: PartKind::Footnote,
        blocks: vec![Arc::new(Block::Para(Paragraph::with_text(
          "TextBox footnote note",
          CharProps::default(),
        )))],
        body: Default::default(),
      },
    );

    let parsed = extract_document(&doc, DocumentFormat::Docx).expect("extract");
    assert!(parsed.text.contains("Callout box insight"), "{}", parsed.text);
    assert!(parsed.text.contains("TextBox footnote note"), "{}", parsed.text);
    assert!(!parsed.text.contains("HiddenSelectionPaneTextBox"), "{}", parsed.text);
  }
}
