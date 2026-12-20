// SPDX-License-Identifier: AGPL-3.0-or-later
//! Honest multi-format read and search-text projections for Presentations
//! (`yjs::edgeless`) and Workbooks (`WorkbookService`).

use serde::Serialize;
use uuid::Uuid;
use yjs::edgeless::{
  DeckRole, EdgelessDeckSnapshot, EdgelessRichBlock, EdgelessSlideElement, EdgelessTableSpec, PresentationDeckSlideSize,
};

pub const PRESENTATION_GUIDANCE: &str = "Use presentation_get, presentation_slide_get, and presentation_patch for full slide coordinates, visual inspection, and in-place editing.";

pub const WORKBOOK_GUIDANCE: &str = "Use workbook_get, workbook_read_range, workbook_formula_get, and workbook_edit for full spreadsheet cells, formulas, and atomic editing.";

/// Lightweight slide outline included in structured `read_doc` responses for
/// Presentation / Edgeless decks.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSlideOutline {
  pub frame_id: String,
  pub slide_number: usize,
  pub title: String,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub slide_layout: Option<String>,
  pub hidden: bool,
}

/// Summary of an Edgeless / Presentation deck surfaced by `read_doc`.
#[derive(Debug, Clone, Serialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct PresentationSummary {
  pub slide_count: usize,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub template_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub aspect_ratio: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub slide_size: Option<PresentationDeckSlideSize>,
  pub slides: Vec<PresentationSlideOutline>,
  pub guidance: &'static str,
}

/// Summary of one visible worksheet surfaced by `read_doc` for Workbooks.
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookSheetSummary {
  pub id: Uuid,
  pub name: String,
  pub active: bool,
  pub row_count: u32,
  pub column_count: u32,
  pub frozen_rows: u32,
  pub frozen_columns: u32,
  pub protected: bool,
}

/// Summary of a GridCraft Workbook surfaced by `read_doc` (`representation: "structured"`).
#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct WorkbookSummary {
  pub head_id: Uuid,
  pub revision_id: Uuid,
  pub signed: bool,
  pub calculation: &'static str,
  pub sheets: Vec<WorkbookSheetSummary>,
  pub guidance: &'static str,
}

/// Build the structured [`PresentationSummary`] from a decoded deck snapshot.
pub fn build_presentation_summary(deck: &EdgelessDeckSnapshot) -> PresentationSummary {
  let meta = deck.presentation_deck_meta.as_ref();
  let slides = deck
    .frames
    .iter()
    .enumerate()
    .map(|(index, frame)| PresentationSlideOutline {
      frame_id: frame.id.clone(),
      slide_number: index + 1,
      title: frame.title.clone(),
      slide_layout: frame.slide_layout.clone(),
      hidden: frame.hidden,
    })
    .collect::<Vec<_>>();
  PresentationSummary {
    slide_count: slides.len(),
    template_id: meta.and_then(|m| m.template_id.clone()),
    aspect_ratio: meta.and_then(|m| m.aspect_ratio.clone()),
    slide_size: meta.and_then(|m| m.slide_size.clone()),
    slides,
    guidance: PRESENTATION_GUIDANCE,
  }
}

fn is_decorative_chrome(role: Option<DeckRole>) -> bool {
  matches!(
    role,
    Some(DeckRole::MasterBackdrop | DeckRole::MasterChrome | DeckRole::SlideNumber)
  )
}

fn segments_plain_text(segments: &[yjs::YjsTextSegment]) -> String {
  segments.iter().map(|seg| seg.text.as_str()).collect()
}

fn segments_markdown(segments: &[yjs::YjsTextSegment]) -> String {
  let mut out = String::new();
  for seg in segments {
    if seg.text.is_empty() {
      continue;
    }
    let mut chunk = seg.text.clone();
    if seg.code {
      chunk = format!("`{chunk}`");
    }
    if seg.bold {
      chunk = format!("**{chunk}**");
    }
    if seg.italic {
      chunk = format!("*{chunk}*");
    }
    if seg.strike {
      chunk = format!("~~{chunk}~~");
    }
    if let Some(link) = seg.link.as_deref().filter(|href| !href.is_empty()) {
      chunk = format!("[{chunk}]({link})");
    }
    out.push_str(&chunk);
  }
  out
}

fn render_table_markdown(table: &EdgelessTableSpec) -> String {
  if table.rows.is_empty() {
    return String::new();
  }
  let col_count = table.rows.iter().map(Vec::len).max().unwrap_or(0);
  if col_count == 0 {
    return String::new();
  }
  let mut lines = Vec::with_capacity(table.rows.len() + 1);
  for (row_idx, row) in table.rows.iter().enumerate() {
    let mut cells = Vec::with_capacity(col_count);
    for col in 0..col_count {
      let text = row
        .get(col)
        .map(|cell| segments_plain_text(&cell.segments))
        .unwrap_or_default()
        .replace('|', "\\|")
        .replace('\n', " ");
      cells.push(text.trim().to_string());
    }
    lines.push(format!("| {} |", cells.join(" | ")));
    if row_idx == 0 {
      let sep = vec!["---"; col_count].join(" | ");
      lines.push(format!("| {sep} |"));
    }
  }
  lines.join("\n")
}

fn render_table_plain(table: &EdgelessTableSpec) -> String {
  let mut lines = Vec::new();
  for row in &table.rows {
    let cells = row
      .iter()
      .map(|cell| segments_plain_text(&cell.segments).trim().to_string())
      .collect::<Vec<_>>();
    let joined = cells.join("\t");
    if !joined.trim().is_empty() {
      lines.push(joined);
    }
  }
  lines.join("\n")
}

fn render_rich_blocks_markdown(blocks: &[EdgelessRichBlock], indent: usize, out: &mut Vec<String>) {
  let pad = "  ".repeat(indent);
  for block in blocks {
    match block {
      EdgelessRichBlock::Paragraph { kind, segments, .. } => {
        let text = segments_markdown(segments);
        let trimmed = text.trim();
        if trimmed.is_empty() {
          continue;
        }
        match kind.as_str() {
          "h1" => out.push(format!("### {trimmed}")),
          "h2" => out.push(format!("#### {trimmed}")),
          "h3" | "h4" | "h5" | "h6" => out.push(format!("##### {trimmed}")),
          "quote" => out.push(format!("> {trimmed}")),
          _ => out.push(format!("{pad}{trimmed}")),
        }
      }
      EdgelessRichBlock::List {
        kind,
        segments,
        checked,
        order,
        children,
        ..
      } => {
        let text = segments_markdown(segments);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
          let marker = match kind.as_str() {
            "numbered" => format!("{}. ", order.unwrap_or(1)),
            "todo" => {
              if *checked {
                "- [x] ".to_string()
              } else {
                "- [ ] ".to_string()
              }
            }
            _ => "- ".to_string(),
          };
          out.push(format!("{pad}{marker}{trimmed}"));
        }
        if !children.is_empty() {
          render_rich_blocks_markdown(children, indent + 1, out);
        }
      }
      EdgelessRichBlock::Table(table) => {
        let rendered = render_table_markdown(table);
        if !rendered.is_empty() {
          out.push(rendered);
        }
      }
    }
  }
}

fn render_rich_blocks_plain(blocks: &[EdgelessRichBlock], out: &mut Vec<String>) {
  for block in blocks {
    match block {
      EdgelessRichBlock::Paragraph { segments, .. } => {
        let text = segments_plain_text(segments);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
          out.push(trimmed.to_string());
        }
      }
      EdgelessRichBlock::List { segments, children, .. } => {
        let text = segments_plain_text(segments);
        let trimmed = text.trim();
        if !trimmed.is_empty() {
          out.push(trimmed.to_string());
        }
        if !children.is_empty() {
          render_rich_blocks_plain(children, out);
        }
      }
      EdgelessRichBlock::Table(table) => {
        let rendered = render_table_plain(table);
        if !rendered.is_empty() {
          out.push(rendered);
        }
      }
    }
  }
}

fn render_element_markdown(element: &EdgelessSlideElement, out: &mut Vec<String>) {
  if is_decorative_chrome(element.deck_role()) {
    return;
  }
  match element {
    EdgelessSlideElement::EdgelessText(text) => render_rich_blocks_markdown(&text.blocks, 0, out),
    EdgelessSlideElement::Note(note) => render_rich_blocks_markdown(&note.blocks, 0, out),
    EdgelessSlideElement::SurfaceText(text) => {
      let trimmed = text.text.trim();
      if !trimmed.is_empty() {
        out.push(trimmed.to_string());
      }
    }
    EdgelessSlideElement::Shape(shape) => {
      if let Some(text) = shape.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        out.push(text.to_string());
      }
    }
    EdgelessSlideElement::Image(image) => {
      let caption = image.caption.trim();
      if !caption.is_empty() {
        out.push(format!("![{caption}]"));
      }
    }
    EdgelessSlideElement::Code(code) => {
      let trimmed = code.code.trim();
      if !trimmed.is_empty() {
        let lang = code.language.as_deref().unwrap_or("");
        out.push(format!("```{lang}\n{trimmed}\n```"));
      }
    }
    EdgelessSlideElement::Latex(latex) => {
      let trimmed = latex.latex.trim();
      if !trimmed.is_empty() {
        out.push(format!("$$\n{trimmed}\n$$"));
      }
    }
    EdgelessSlideElement::Mermaid(mmd) => {
      let trimmed = mmd.source.trim();
      if !trimmed.is_empty() {
        out.push(format!("```mermaid\n{trimmed}\n```"));
      }
    }
    EdgelessSlideElement::Bpmn(bpmn) => {
      let title = bpmn.title.trim();
      let label = if title.is_empty() { "BPMN Diagram" } else { title };
      out.push(format!("> BPMN: {label}"));
    }
    EdgelessSlideElement::Connector(_) | EdgelessSlideElement::Group(_) => {}
  }
}

fn render_element_plain(element: &EdgelessSlideElement, include_notes_blocks: bool, out: &mut Vec<String>) {
  if is_decorative_chrome(element.deck_role()) {
    return;
  }
  match element {
    EdgelessSlideElement::EdgelessText(text) => render_rich_blocks_plain(&text.blocks, out),
    EdgelessSlideElement::Note(note) if include_notes_blocks => render_rich_blocks_plain(&note.blocks, out),
    EdgelessSlideElement::Note(_) => {}
    EdgelessSlideElement::SurfaceText(text) => {
      let trimmed = text.text.trim();
      if !trimmed.is_empty() {
        out.push(trimmed.to_string());
      }
    }
    EdgelessSlideElement::Shape(shape) => {
      if let Some(text) = shape.text.as_deref().map(str::trim).filter(|t| !t.is_empty()) {
        out.push(text.to_string());
      }
    }
    EdgelessSlideElement::Image(image) => {
      let caption = image.caption.trim();
      if !caption.is_empty() {
        out.push(caption.to_string());
      }
    }
    EdgelessSlideElement::Code(code) => {
      let trimmed = code.code.trim();
      if !trimmed.is_empty() {
        out.push(trimmed.to_string());
      }
    }
    EdgelessSlideElement::Latex(latex) => {
      let trimmed = latex.latex.trim();
      if !trimmed.is_empty() {
        out.push(trimmed.to_string());
      }
    }
    EdgelessSlideElement::Mermaid(mmd) => {
      let title = mmd.title.trim();
      if !title.is_empty() {
        out.push(title.to_string());
      }
      let src = mmd.source.trim();
      if !src.is_empty() {
        out.push(src.to_string());
      }
    }
    EdgelessSlideElement::Bpmn(bpmn) => {
      let title = bpmn.title.trim();
      if !title.is_empty() {
        out.push(title.to_string());
      }
    }
    EdgelessSlideElement::Connector(_) | EdgelessSlideElement::Group(_) => {}
  }
}

/// Project an Edgeless / Presentation deck into ordered readable Markdown
/// suitable for `read_doc(representation="markdown")` and `myoxus-document://`.
pub fn render_presentation_markdown(deck: &EdgelessDeckSnapshot, fallback_title: &str) -> String {
  let title = if deck.page_title.trim().is_empty() {
    fallback_title.trim()
  } else {
    deck.page_title.trim()
  };
  let mut sections = Vec::new();
  if !title.is_empty() {
    sections.push(format!("# {title}"));
  }
  for (index, frame) in deck.frames.iter().enumerate() {
    let slide_number = index + 1;
    let slide_title = frame.title.trim();
    let hidden_suffix = if frame.hidden { " (Hidden)" } else { "" };
    let heading = if slide_title.is_empty() {
      format!("## Slide {slide_number}{hidden_suffix}")
    } else {
      format!("## Slide {slide_number}: {slide_title}{hidden_suffix}")
    };
    let mut body = vec![heading];
    for element in &frame.elements {
      render_element_markdown(element, &mut body);
    }
    if let Some(notes) = frame.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
      body.push(format!("### Speaker Notes\n\n{notes}"));
    }
    sections.push(body.join("\n\n"));
  }
  let mut unframed = Vec::new();
  for element in &deck.unframed_elements {
    render_element_markdown(element, &mut unframed);
  }
  if !unframed.is_empty() {
    let mut section = vec!["## Canvas Notes".to_string()];
    section.extend(unframed);
    sections.push(section.join("\n\n"));
  }
  sections.push(format!("> {PRESENTATION_GUIDANCE}"));
  sections.join("\n\n")
}

/// Project an Edgeless / Presentation deck into canonical ordered plain text.
///
/// When `include_notes_blocks` is `false` (search indexing after `document_from_yjs`),
/// `myoxus:note` elements are skipped so ordinary Page content is never duplicated.
pub fn render_presentation_plain_text(
  deck: &EdgelessDeckSnapshot,
  include_notes_blocks: bool,
  include_guidance: bool,
) -> String {
  let mut parts = Vec::new();
  for (index, frame) in deck.frames.iter().enumerate() {
    let slide_title = frame.title.trim();
    if include_guidance {
      let header = if slide_title.is_empty() {
        format!("Slide {}", index + 1)
      } else {
        format!("Slide {}: {slide_title}", index + 1)
      };
      parts.push(header);
    } else if !slide_title.is_empty() {
      parts.push(slide_title.to_string());
    }
    for element in &frame.elements {
      render_element_plain(element, include_notes_blocks, &mut parts);
    }
    if let Some(notes) = frame.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
      if include_guidance {
        parts.push(format!("Speaker Notes: {notes}"));
      } else {
        parts.push(notes.to_string());
      }
    }
  }
  for element in &deck.unframed_elements {
    render_element_plain(element, include_notes_blocks, &mut parts);
  }
  if include_guidance {
    parts.push(PRESENTATION_GUIDANCE.to_string());
  }
  parts.join("\n\n")
}

/// Render a clean, escaped HTML summary of a Presentation deck.
pub fn render_presentation_html(deck: &EdgelessDeckSnapshot, fallback_title: &str) -> String {
  let title = if deck.page_title.trim().is_empty() {
    fallback_title.trim()
  } else {
    deck.page_title.trim()
  };
  let mut html = String::from("<article data-myoxus-kind=\"presentation\">");
  if !title.is_empty() {
    html.push_str("<h1>");
    html.push_str(&escape_html(title));
    html.push_str("</h1>");
  }
  for (index, frame) in deck.frames.iter().enumerate() {
    let slide_number = index + 1;
    let slide_title = frame.title.trim();
    let heading = if slide_title.is_empty() {
      format!("Slide {slide_number}")
    } else {
      format!("Slide {slide_number}: {slide_title}")
    };
    html.push_str(&format!(
      "<section data-slide=\"{slide_number}\" data-frame-id=\"{}\"><h2>{}</h2>",
      escape_html(&frame.id),
      escape_html(&heading)
    ));
    let mut lines = Vec::new();
    for element in &frame.elements {
      render_element_plain(element, true, &mut lines);
    }
    for line in lines {
      html.push_str("<p>");
      html.push_str(&escape_html(&line));
      html.push_str("</p>");
    }
    if let Some(notes) = frame.notes.as_deref().map(str::trim).filter(|n| !n.is_empty()) {
      html.push_str("<aside data-role=\"speaker-notes\"><h3>Speaker Notes</h3><p>");
      html.push_str(&escape_html(notes));
      html.push_str("</p></aside>");
    }
    html.push_str("</section>");
  }
  html.push_str("</article>");
  html
}

/// Escape minimal HTML entities for safe summary projections.
pub fn escape_html(input: &str) -> String {
  let mut out = String::with_capacity(input.len());
  for ch in input.chars() {
    match ch {
      '&' => out.push_str("&amp;"),
      '<' => out.push_str("&lt;"),
      '>' => out.push_str("&gt;"),
      '"' => out.push_str("&quot;"),
      '\'' => out.push_str("&#39;"),
      other => out.push(other),
    }
  }
  out
}
