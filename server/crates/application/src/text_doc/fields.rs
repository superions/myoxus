// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Server-side dynamic Field and Table of Contents (`TOC` / `PAGEREF`) refresh
//! computed from `wordcraft-layout` (`WD-09b-1`).
//!
//! Resolves heading outline entries (`Heading 1`..`Heading 9` / `outlineLvl`)
//! and named `PAGEREF` bookmark targets against the exact same `wordcraft-layout`
//! pass (with `output_page_refs = true` and section page-number restarts) used
//! by Print Preview and PDF export.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use myoxus_domain::text_doc::TextDocMarkupViewMode;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use wordcraft_doc::control::{ControlEvent, control_events, pair_events};
use wordcraft_doc::para::{InlineObject, OBJ};
use wordcraft_doc::section::NumFormat;
use wordcraft_doc::{Blocks, BoxBudget, Document, PartKind, Path, StoryRef};
use wordcraft_layout::para::LineEnd;
use wordcraft_layout::{DocLayout, Placed};

const MAX_FIELD_RESULTS: usize = 2048;
const MAX_TITLE_CHARS: usize = 200;

/// One heading/outline entry computed from laid-out `wordcraft-layout` pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocTocEntry {
  pub level: u8,
  pub title: String,
  pub page_index: usize,
  pub page_number: usize,
  pub bookmark: Option<String>,
}

/// One resolved `PAGEREF` bookmark target computed from laid-out pages.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocPageRefEntry {
  pub bookmark: String,
  pub page_index: usize,
  pub page_number: usize,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub formatted_page: Option<String>,
}

/// Body block span matching `craft-docx`'s `written_toc_span` SDT structure.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocTocSpan {
  pub start_block: usize,
  pub end_block: usize,
  /// `true` when the TOC heading paragraph is already enclosed in a block-level
  /// content control (`w:sdt`), so `craft-docx` keeps that SDT wrapper as read.
  pub in_sdt: bool,
}

/// Result returned by dynamic Field / TOC refresh.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct TextDocFieldRefreshResult {
  pub toc_entries: Vec<TextDocTocEntry>,
  pub page_refs: Vec<TextDocPageRefEntry>,
  pub page_count: usize,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub toc_span: Option<TextDocTocSpan>,
}

/// Typed error returned by `TextDocument` dynamic field refresh.
#[derive(Debug, Error)]
pub enum TextDocFieldRefreshError {
  #[error("text document field refresh failed: {0}")]
  Layout(String),
}

/// Compute refreshed TOC and `PAGEREF` field values using `AllMarkup` view
/// (matching default HTTP Print Preview and PDF export).
pub fn refresh_text_doc_fields(
  doc: &craft_wordmodel::Document,
) -> Result<TextDocFieldRefreshResult, TextDocFieldRefreshError> {
  refresh_text_doc_fields_with_options(doc, TextDocMarkupViewMode::AllMarkup, false)
}

/// Compute refreshed TOC and `PAGEREF` field values under an explicit markup
/// view mode and comment-balloon flag.
pub fn refresh_text_doc_fields_with_options(
  doc: &craft_wordmodel::Document,
  markup_mode: TextDocMarkupViewMode,
  show_comments: bool,
) -> Result<TextDocFieldRefreshResult, TextDocFieldRefreshError> {
  let (wd_doc, layout) = super::layout::layout_for_fields(doc, markup_mode, show_comments)
    .map_err(|err| TextDocFieldRefreshError::Layout(err.to_string()))?;

  let hide_deleted = matches!(
    markup_mode,
    TextDocMarkupViewMode::NoMarkup | TextDocMarkupViewMode::SimpleMarkup
  );
  let toc_entries = extract_toc_entries(&wd_doc, &layout, hide_deleted);
  let pageref_uses = collect_pageref_uses(&wd_doc);
  let target_names: HashSet<String> = pageref_uses.iter().map(|u| u.target.clone()).collect();
  let bookmark_pages = if target_names.is_empty() {
    HashMap::new()
  } else {
    resolve_bookmark_pages(&wd_doc, &layout, &target_names)
  };
  let page_refs = resolve_pageref_entries(&pageref_uses, &bookmark_pages);
  let toc_span = detect_toc_span(&wd_doc.body);

  Ok(TextDocFieldRefreshResult {
    toc_entries,
    page_refs,
    page_count: layout.pages.len(),
    toc_span,
  })
}

fn displayed_page_number(page_index: usize, page_number: u32) -> usize {
  if page_number > 0 {
    usize::try_from(page_number).unwrap_or(page_index + 1)
  } else {
    page_index + 1
  }
}

fn extract_toc_entries(doc: &Document, layout: &DocLayout, hide_deleted: bool) -> Vec<TextDocTocEntry> {
  let mut out = Vec::new();
  for (page_index, page) in layout.pages.iter().enumerate() {
    let page_number = displayed_page_number(page_index, page.number);
    for item in &page.items {
      let Placed::Lines {
        story: StoryRef::Body,
        path,
        para,
        l0,
        l1,
        ..
      } = item
      else {
        continue;
      };
      let Some(p) = doc.para(StoryRef::Body, path) else {
        continue;
      };
      let Some(level) = doc.styles.resolve_para(&p.props).outline_level else {
        continue;
      };
      let first = para
        .lines
        .iter()
        .take_while(|line| {
          line.end == LineEnd::PageBreak
            && para.clusters.get(line.c0..line.c1).is_some_and(|cs| {
              cs.iter().all(|c| {
                matches!(
                  c.kind,
                  wordcraft_layout::para::ClKind::PageBreak | wordcraft_layout::para::ClKind::Marker
                )
              })
            })
        })
        .count();
      if !(*l0..*l1).contains(&first) {
        continue;
      }
      let mut dropped = para.left_out.clone();
      if hide_deleted {
        dropped.extend(p.deleted_ranges());
      }
      let title: String = p
        .text_without(&dropped)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .chars()
        .take(MAX_TITLE_CHARS)
        .collect();
      if title.is_empty() {
        continue;
      }
      let bookmark = preferred_heading_bookmark(p);
      out.push(TextDocTocEntry {
        level: level.min(8) + 1,
        title,
        page_index,
        page_number,
        bookmark,
      });
      if out.len() >= MAX_FIELD_RESULTS {
        return out;
      }
    }
  }
  out
}

fn preferred_heading_bookmark(p: &wordcraft_doc::para::Paragraph) -> Option<String> {
  let mut first: Option<&str> = None;
  for obj in &p.objects {
    if let InlineObject::BookmarkStart { name } = obj {
      if name.starts_with("_Toc") {
        return Some(name.clone());
      }
      if first.is_none() && !name.is_empty() {
        first = Some(name.as_str());
      }
    }
  }
  first.map(ToOwned::to_owned)
}

struct PageRefUse {
  target: String,
  instr: String,
}

/// Collect `PAGEREF` field instructions across body and part stories so only
/// actually referenced bookmarks need to be tracked during page resolution.
fn collect_pageref_uses(doc: &Document) -> Vec<PageRefUse> {
  let mut stories = vec![StoryRef::Body];
  let mut part_ids: Vec<u32> = doc.parts.keys().copied().collect();
  part_ids.sort_unstable();
  stories.extend(part_ids.into_iter().map(StoryRef::Part));

  let mut out = Vec::new();
  for story in stories {
    for path in doc.para_paths(story) {
      let Some(p) = doc.para(story, &path) else {
        continue;
      };
      for obj in &p.objects {
        let instr = match obj {
          InlineObject::Field { instr, .. } | InlineObject::FieldStart { instr, .. } => instr.as_str(),
          _ => continue,
        };
        if wordcraft_layout::fields::field_name(instr) != "PAGEREF" {
          continue;
        }
        let Some(target) = parse_pageref_target(instr) else {
          continue;
        };
        out.push(PageRefUse {
          target: target.to_owned(),
          instr: instr.to_owned(),
        });
        if out.len() >= MAX_FIELD_RESULTS {
          return out;
        }
      }
    }
  }
  out
}

type BookmarkPageInfo = (usize, u32, NumFormat);
type WantedBookmarks = HashMap<StoryRef, HashMap<Path, Vec<(String, usize, Option<(usize, usize)>)>>>;

/// Resolve each referenced `BookmarkStart` in body, footnotes, endnotes, and
/// anchored text boxes (mirroring `wordcraft_layout::headers::bookmark_pages`)
/// to its laid-out physical page index, displayed page number, and section format.
fn resolve_bookmark_pages(
  doc: &Document,
  layout: &DocLayout,
  targets: &HashSet<String>,
) -> HashMap<String, BookmarkPageInfo> {
  let sections = doc.sections();
  let mut wanted: WantedBookmarks = HashMap::new();
  let mut seen: HashSet<String> = HashSet::new();
  let mut stories = vec![StoryRef::Body];
  let mut notes: Vec<u32> = doc
    .parts
    .iter()
    .filter(|(_, part)| matches!(part.kind, PartKind::Footnote | PartKind::Endnote))
    .map(|(id, _)| *id)
    .collect();
  notes.sort_unstable();
  stories.extend(notes.into_iter().map(StoryRef::Part));

  for &story in &stories {
    for path in doc.para_paths(story) {
      let Some(p) = doc.para(story, &path) else {
        continue;
      };
      if !p
        .objects
        .iter()
        .any(|o| matches!(o, InlineObject::BookmarkStart { .. }))
      {
        continue;
      }
      for (off, obj) in p.object_offsets().into_iter().zip(&p.objects) {
        if let InlineObject::BookmarkStart { name } = obj
          && targets.contains(name)
          && seen.insert(name.clone())
        {
          wanted
            .entry(story)
            .or_default()
            .entry(path.clone())
            .or_default()
            .push((name.clone(), off, None));
        }
      }
    }
  }

  if doc.parts.values().any(|part| part.kind == PartKind::TextBox) {
    let mut boxes = HashSet::new();
    for &story in &stories {
      for path in doc.para_paths(story) {
        let Some(p) = doc.para(story, &path) else {
          continue;
        };
        for (off, obj) in p.object_offsets().into_iter().zip(&p.objects) {
          for id in obj.text_boxes() {
            collect_text_box_bookmarks(
              doc,
              id,
              (story, &path, off),
              targets,
              &mut boxes,
              &mut BoxBudget::default(),
              &mut seen,
              &mut wanted,
            );
          }
        }
      }
    }
  }

  let mut out: HashMap<String, BookmarkPageInfo> = HashMap::new();
  for (page_index, page) in layout.pages.iter().enumerate() {
    if wanted.is_empty() {
      break;
    }
    let fmt = sections
      .get(page.section)
      .map(|(_, s)| s.page_num_format)
      .unwrap_or_default();
    for item in &page.items {
      let Placed::Lines {
        story,
        path,
        para,
        l0,
        l1,
        ..
      } = item
      else {
        continue;
      };
      let Some(paras) = wanted.get_mut(story) else {
        continue;
      };
      let Some(marks) = paras.get_mut(path) else {
        continue;
      };
      let layout_ptr = Arc::as_ptr(para) as usize;
      marks.retain_mut(|(name, off, cached_line)| {
        let li = match *cached_line {
          Some((k, li)) if k == layout_ptr => li,
          _ => {
            let li = para.line_of(*off);
            *cached_line = Some((layout_ptr, li));
            li
          }
        };
        if !(*l0..*l1).contains(&li) {
          return true;
        }
        out.insert(std::mem::take(name), (page_index, page.number, fmt));
        false
      });
      if marks.is_empty() {
        paras.remove(path);
        if paras.is_empty() {
          wanted.remove(story);
        }
      }
    }
  }
  out
}

#[allow(clippy::too_many_arguments)]
fn collect_text_box_bookmarks(
  doc: &Document,
  id: u32,
  anchor: (StoryRef, &Path, usize),
  targets: &HashSet<String>,
  boxes: &mut HashSet<u32>,
  budget: &mut BoxBudget,
  seen: &mut HashSet<String>,
  wanted: &mut WantedBookmarks,
) {
  if boxes.contains(&id) || !budget.enter(id) {
    return;
  }
  boxes.insert(id);
  let story = StoryRef::Part(id);
  for path in doc.para_paths(story) {
    let Some(p) = doc.para(story, &path) else {
      continue;
    };
    for obj in &p.objects {
      if let InlineObject::BookmarkStart { name } = obj
        && targets.contains(name)
        && seen.insert(name.clone())
      {
        wanted
          .entry(anchor.0)
          .or_default()
          .entry(anchor.1.clone())
          .or_default()
          .push((name.clone(), anchor.2, None));
      }
      for inner in obj.text_boxes() {
        collect_text_box_bookmarks(doc, inner, anchor, targets, boxes, budget, seen, wanted);
      }
    }
  }
  budget.leave();
}

fn resolve_pageref_entries(
  uses: &[PageRefUse],
  bookmark_pages: &HashMap<String, BookmarkPageInfo>,
) -> Vec<TextDocPageRefEntry> {
  let mut seen: HashSet<(String, Option<String>)> = HashSet::new();
  let mut out = Vec::new();
  for use_site in uses {
    let Some(&(page_index, page_num, section_fmt)) = bookmark_pages.get(&use_site.target) else {
      continue;
    };
    let formatted_page = if has_switch(&use_site.instr, 'p') {
      None
    } else {
      let fmt = wordcraft_layout::fields::format_switch(&use_site.instr).unwrap_or(section_fmt);
      Some(wordcraft_layout::fields::field_number(&use_site.instr, fmt, page_num))
    };
    let key = (use_site.target.clone(), formatted_page.clone());
    if !seen.insert(key) {
      continue;
    }
    out.push(TextDocPageRefEntry {
      bookmark: use_site.target.clone(),
      page_index,
      page_number: displayed_page_number(page_index, page_num),
      formatted_page,
    });
  }
  out
}

/// Extract the bookmark name from a `PAGEREF` field instruction without
/// byte-index slicing on arbitrary UTF-8 input.
fn parse_pageref_target(instr: &str) -> Option<&str> {
  let trimmed = instr.trim_start();
  let after_name = trimmed.split_once(char::is_whitespace)?.1.trim_start();
  if let Some(rest) = after_name.strip_prefix('"') {
    let bookmark = rest.split('"').next()?;
    return (!bookmark.is_empty()).then_some(bookmark);
  }
  let token = after_name.split_whitespace().next()?;
  let target = token.split('\\').next().unwrap_or("").trim_matches('"');
  (!target.is_empty()).then_some(target)
}

fn has_switch(instr: &str, sw: char) -> bool {
  instr.split('\\').skip(1).any(|s| {
    let mut chars = s.chars();
    chars.next().is_some_and(|c| c.eq_ignore_ascii_case(&sw)) && chars.next().is_none_or(|c| !c.is_alphanumeric())
  })
}

fn is_toc_instr(instr: &str) -> bool {
  instr
    .split_whitespace()
    .next()
    .is_some_and(|k| k.eq_ignore_ascii_case("TOC"))
}

/// Mirror `craft-docx`'s `written_toc_span` predicate: locate an empty `TOC`
/// field paragraph followed by contiguous `TOC*` (non-`TOCHeading`) paragraphs
/// without section breaks, reporting whether `sdt::plan(blocks).covers(start)`.
fn detect_toc_span(blocks: &Blocks) -> Option<TextDocTocSpan> {
  let start = blocks.iter().position(|b| {
    b.as_para().is_some_and(|p| {
      p.objects
        .iter()
        .any(|o| matches!(o, InlineObject::Field { instr, result, .. } if is_toc_instr(instr) && result.is_empty()))
    })
  })?;
  let entries = blocks[start + 1..]
    .iter()
    .take_while(|b| {
      b.as_para().is_some_and(|p| {
        p.section.is_none()
          && p
            .props
            .style
            .as_deref()
            .is_some_and(|st| st.starts_with("TOC") && st != "TOCHeading")
      })
    })
    .count();
  if entries == 0 {
    return None;
  }
  Some(TextDocTocSpan {
    start_block: start,
    end_block: start + entries,
    in_sdt: sdt_block_covers(blocks, start),
  })
}

/// Mirror `vendor/craft-libs/crates/docx/src/write/sdt.rs::plan(bl).covers(target)`
/// using `wordcraft_doc::control::{control_events, pair_events}` so block-level
/// SDT wrappers (including single-block SDTs and `Block::Table` controls) match
/// `craft-docx` exactly.
fn sdt_block_covers(blocks: &Blocks, target: usize) -> bool {
  #[derive(Clone, Copy, PartialEq)]
  enum Mode {
    Inline,
    Block,
  }

  let n = blocks.len();
  let events = control_events(blocks);
  if events.is_empty() {
    return false;
  }
  let (pairs, _) = pair_events(&events);
  let mut ranges: Vec<(usize, usize)> = pairs.iter().map(|(o, c, _)| (*o, *c)).collect();
  ranges.sort_unstable();

  let mut parent: Vec<Option<usize>> = vec![None; ranges.len()];
  let mut stack: Vec<usize> = Vec::new();
  for (k, (o, _)) in ranges.iter().enumerate() {
    while let Some(&top) = stack.last() {
      if ranges.get(top).is_some_and(|(_, tc)| tc < o) {
        stack.pop();
      } else {
        break;
      }
    }
    if let Some(slot) = parent.get_mut(k) {
      *slot = stack.last().copied();
    }
    stack.push(k);
  }

  let para = |b: usize| blocks.get(b).and_then(|x| x.as_para());
  let at_start = |b: usize, off: usize| {
    para(b).is_some_and(|p| {
      p.text.get(..off).is_some_and(|t| t.chars().all(|c| c == OBJ))
        && (0..off)
          .step_by(OBJ.len_utf8())
          .all(|o| matches!(p.object_at(o), Some(InlineObject::ControlStart { .. })))
    })
  };
  let at_end = |b: usize, off: usize| {
    para(b).is_some_and(|p| {
      let from = off + OBJ.len_utf8();
      p.text.get(from..).is_some_and(|t| t.chars().all(|c| c == OBJ))
        && (from..p.len()).step_by(OBJ.len_utf8()).all(|o| {
          matches!(
            p.object_at(o),
            Some(
              InlineObject::ControlEnd
                | InlineObject::BookmarkStart { .. }
                | InlineObject::BookmarkEnd { .. }
                | InlineObject::CommentStart { .. }
                | InlineObject::CommentEnd { .. }
                | InlineObject::PermStart { .. }
                | InlineObject::PermEnd { .. }
            )
          )
        })
    })
  };

  let mut mode = vec![Mode::Inline; ranges.len()];
  let mut span: Vec<(usize, usize)> = vec![(0, 0); ranges.len()];
  for (k, (o, c)) in ranges.iter().enumerate() {
    let (
      Some(ControlEvent::Open {
        block: sb,
        off: so,
        control,
      }),
      Some(e),
    ) = (events.get(*o), events.get(*c))
    else {
      continue;
    };
    let (eb, eo) = (e.block(), e.off());
    let m = match (so, eo) {
      (Some(so), Some(eo)) if *sb == eb => {
        let parent_inline = parent
          .get(k)
          .copied()
          .flatten()
          .and_then(|p| mode.get(p))
          .is_some_and(|m| *m == Mode::Inline);
        if !parent_inline && control.block && at_start(*sb, *so) && at_end(eb, eo) {
          Mode::Block
        } else {
          Mode::Inline
        }
      }
      _ => Mode::Block,
    };
    mode[k] = m;
    span[k] = (*sb, eb);
  }

  let mut first_close = vec![usize::MAX; n + 1];
  let mut second_close = vec![usize::MAX; n + 1];
  let mut first_owner = vec![usize::MAX; n + 1];
  for (q, (_, qc)) in ranges.iter().enumerate() {
    if mode[q] != Mode::Block {
      continue;
    }
    let e = span[q].1.min(n);
    if *qc < first_close[e] {
      second_close[e] = first_close[e];
      first_close[e] = *qc;
      first_owner[e] = q;
    } else if *qc < second_close[e] {
      second_close[e] = *qc;
    }
  }
  for (k, (o, _)) in ranges.iter().enumerate() {
    if mode[k] != Mode::Block {
      continue;
    }
    let (sb, eb) = span[k];
    let e = sb.min(n);
    let close = if first_owner[e] == k {
      second_close[e]
    } else {
      first_close[e]
    };
    if close < *o {
      span[k].0 = (sb + 1).min(eb);
    }
  }

  let mut opens = vec![0i64; n];
  let mut closes = vec![0i64; n];
  for (k, _) in ranges.iter().enumerate() {
    if mode[k] == Mode::Block {
      let (sb, eb) = span[k];
      if let Some(o) = opens.get_mut(sb) {
        *o += 1;
      }
      if let Some(c) = closes.get_mut(eb) {
        *c += 1;
      }
    }
  }
  let mut open = 0i64;
  for k in 0..=target {
    open += opens.get(k).copied().unwrap_or(0);
    if k < target {
      open -= closes.get(k).copied().unwrap_or(0);
    }
  }
  open > 0
}

#[cfg(test)]
mod tests {
  use super::*;
  use craft_wordmodel::control::{ContentControl, ControlKind};
  use craft_wordmodel::para::{Float, InlineObject as WmInlineObject};
  use craft_wordmodel::props::{CharProps, ParaProps};
  use craft_wordmodel::section::{NumFormat as WmNumFormat, SectionProps};
  use craft_wordmodel::{Block, Document, Paragraph, Part, PartKind as WmPartKind, para_block};

  fn heading(text: &str, level: u8, bookmark: Option<&str>, page_break_before: bool) -> Arc<Block> {
    let mut p = Paragraph::with_text(text, CharProps::default());
    p.props = ParaProps {
      style: Some(format!("Heading{level}")),
      outline_level: Some(level.saturating_sub(1)),
      page_break_before: Some(page_break_before),
      ..Default::default()
    };
    if let Some(name) = bookmark {
      p.insert_object(
        0,
        WmInlineObject::BookmarkStart { name: name.to_owned() },
        &CharProps::default(),
      )
      .expect("insert bookmark start");
      let end = p.len();
      p.insert_object(
        end,
        WmInlineObject::BookmarkEnd { name: name.to_owned() },
        &CharProps::default(),
      )
      .expect("insert bookmark end");
    }
    para_block(p)
  }

  #[test]
  fn computes_toc_entries_pagerefs_roman_restart_textbox_and_preserves_written_toc_span() {
    let mut doc = Document::default();

    // Text box part containing a bookmark anchored on page 2.
    let tb_id = 42u32;
    let mut tb_para = Paragraph::with_text("Callout", CharProps::default());
    tb_para
      .insert_object(
        0,
        WmInlineObject::BookmarkStart {
          name: "BoxMark".to_owned(),
        },
        &CharProps::default(),
      )
      .expect("insert box bookmark start");
    let tb_end = tb_para.len();
    tb_para
      .insert_object(
        tb_end,
        WmInlineObject::BookmarkEnd {
          name: "BoxMark".to_owned(),
        },
        &CharProps::default(),
      )
      .expect("insert box bookmark end");
    doc.parts.insert(
      tb_id,
      Part {
        kind: WmPartKind::TextBox,
        blocks: vec![para_block(tb_para)],
        ..Default::default()
      },
    );

    // TOC heading + empty TOC field + TOC1 entry matching craft-docx `written_toc_span`.
    let mut toc_heading = Paragraph::with_text("Contents", CharProps::default());
    toc_heading.props.style = Some("TOCHeading".to_owned());
    toc_heading.push_object(
      WmInlineObject::Field {
        instr: r#"TOC \o "1-3" \h"#.to_owned(),
        result: String::new(),
        form: String::new(),
        locked: false,
        dirty: false,
        code: false,
      },
      &CharProps::default(),
    );
    let mut toc_entry = Paragraph::with_text("Chapter One\t1", CharProps::default());
    toc_entry.props.style = Some("TOC1".to_owned());

    // Section 0: LowerRoman starting at page 1 (displays as "i").
    let mut sec0_end = Paragraph::with_text("Intro body", CharProps::default());
    sec0_end.section = Some(Box::new(SectionProps {
      page_num_format: WmNumFormat::LowerRoman,
      page_num_start: Some(1),
      ..Default::default()
    }));
    for instr in [
      r#"PAGEREF "Appendix A" \h"#,
      r"PAGEREF _Toc1 \h",
      r"PAGEREF _Toc1 \p",
      r"PAGEREF BoxMark \h",
    ] {
      sec0_end.push_object(
        WmInlineObject::Field {
          instr: instr.to_owned(),
          result: "?".to_owned(),
          form: String::new(),
          locked: false,
          dirty: false,
          code: false,
        },
        &CharProps::default(),
      );
    }

    // Section 1: Decimal restart at page 1 (physical page_index 1, displayed page_number 1).
    doc.last_section = SectionProps {
      page_num_format: WmNumFormat::Decimal,
      page_num_start: Some(1),
      ..Default::default()
    };

    let mut ch1_block = heading("Chapter One", 1, Some("Appendix A"), true);
    if let Block::Para(p) = Arc::make_mut(&mut ch1_block) {
      p.push_object(
        WmInlineObject::Shape {
          kind: craft_wordmodel::para::ShapeKind::Rectangle,
          w: 72.0,
          h: 24.0,
          fill: None,
          stroke: None,
          stroke_width: 0.0,
          freeform: None,
          story: Some(tb_id),
          effects: Default::default(),
          float: Float::default(),
          extra: Default::default(),
        },
        &CharProps::default(),
      );
    }

    doc.body = vec![
      para_block(toc_heading),
      para_block(toc_entry),
      heading("Intro", 1, Some("_Toc1"), false),
      para_block(sec0_end),
      ch1_block,
      heading("Sub Section", 2, None, false),
    ];

    let refreshed = refresh_text_doc_fields(&doc).expect("refresh fields");
    assert_eq!(refreshed.page_count, 2);
    assert_eq!(
      refreshed.toc_span,
      Some(TextDocTocSpan {
        start_block: 0,
        end_block: 1,
        in_sdt: false,
      })
    );
    assert_eq!(refreshed.toc_entries.len(), 3);
    assert_eq!(refreshed.toc_entries[0].title, "Intro");
    assert_eq!(refreshed.toc_entries[0].page_index, 0);
    assert_eq!(refreshed.toc_entries[0].page_number, 1);
    assert_eq!(refreshed.toc_entries[0].bookmark.as_deref(), Some("_Toc1"));
    assert_eq!(refreshed.toc_entries[1].title, "Chapter One");
    assert_eq!(refreshed.toc_entries[1].page_index, 1);
    assert_eq!(refreshed.toc_entries[1].page_number, 1);
    assert_eq!(refreshed.toc_entries[2].level, 2);

    assert!(
      refreshed
        .page_refs
        .iter()
        .any(|r| r.bookmark == "_Toc1" && r.page_index == 0 && r.formatted_page.as_deref() == Some("i"))
    );
    assert!(
      refreshed
        .page_refs
        .iter()
        .any(|r| r.bookmark == "_Toc1" && r.formatted_page.is_none())
    );
    assert!(
      refreshed
        .page_refs
        .iter()
        .any(|r| r.bookmark == "Appendix A" && r.page_index == 1 && r.formatted_page.as_deref() == Some("1"))
    );
    assert!(
      refreshed
        .page_refs
        .iter()
        .any(|r| r.bookmark == "BoxMark" && r.page_index == 1 && r.formatted_page.as_deref() == Some("1"))
    );

    // Verify craft-docx preserves the TOC SDT wrapper when writing back.
    let docx_bytes = craft_docx::write(&doc).expect("write docx");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(docx_bytes)).expect("open docx zip");
    let mut xml = String::new();
    std::io::Read::read_to_string(&mut zip.by_name("word/document.xml").expect("document.xml"), &mut xml)
      .expect("read document.xml");
    assert!(
      xml.contains(r#"<w:docPartGallery w:val="Table of Contents"/>"#),
      "expected preserved TOC SDT wrapper in word/document.xml"
    );

    // Single-block SDT covering the TOC heading reports in_sdt: true.
    let mut sdt_doc = doc.clone();
    if let Some(Block::Para(p)) = sdt_doc.body.get_mut(0).map(Arc::make_mut) {
      let cc = ContentControl {
        kind: ControlKind::Gallery {
          list: false,
          gallery: "Table of Contents".to_owned(),
          category: String::new(),
          unique: true,
        },
        block: true,
        ..Default::default()
      };
      p.insert_object(
        0,
        WmInlineObject::ControlStart { control: Box::new(cc) },
        &CharProps::default(),
      )
      .expect("insert control start");
      let end = p.len();
      p.insert_object(end, WmInlineObject::ControlEnd, &CharProps::default())
        .expect("insert control end");
    }
    let sdt_refreshed = refresh_text_doc_fields(&sdt_doc).expect("refresh sdt fields");
    assert_eq!(sdt_refreshed.toc_span.map(|s| s.in_sdt), Some(true));
  }
}
