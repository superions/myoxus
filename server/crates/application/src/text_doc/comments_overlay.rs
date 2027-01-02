// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Postgres comment overlay applied during `materialize.rs` `.docx` export and
//! comment-balloon layout (`WD-10b`).
//!
//! Overlays live/resolved Postgres comments onto Yjs `textDocDurableId` anchors (or
//! remaps raw `.docx` package anchors via `durable_id` before clearing stale
//! package comments), suppresses orphan anchors belonging to deleted comments,
//! guarantees every comment `Part` contains at least one `Paragraph` for valid
//! Word `w14:paraId` / `commentsExtended.xml` / `commentsIds.xml` /
//! `commentsExtensible.xml` emission, and falls back to exact quote matching
//! for restored snapshots or quote-only comments.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use craft_wordmodel::para::InlineObject;
use craft_wordmodel::props::CharProps;
use craft_wordmodel::{Block, Comment, Document, Paragraph, Part, PartKind, para_block};
use uuid::Uuid;

use super::comments::assign_text_doc_durable_ids;
use super::materialize::{TextDocCommentsOverlay, TextDocMaterializeError};

/// No-op overlay kept for callers that explicitly disable Postgres comment overlay.
#[derive(Debug, Default, Clone)]
pub struct NoopTextDocCommentsOverlay;

impl TextDocCommentsOverlay for NoopTextDocCommentsOverlay {
  fn apply(&mut self, _doc: &mut Document) -> Result<(), TextDocMaterializeError> {
    Ok(())
  }
}

/// Live Postgres comment projected for materialization into native Word XML parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverlayCommentRecord {
  pub id: Uuid,
  pub parent_id: Option<Uuid>,
  pub text_doc_durable_id: Option<String>,
  pub author_name: String,
  pub author_initials: String,
  pub created_at_iso: String,
  pub resolved: bool,
  pub body_text: String,
  pub quote: Option<String>,
}

/// Authoritative overlay mapping live Postgres comments onto `craft_wordmodel::Document`.
#[derive(Debug, Clone)]
pub struct PostgresTextDocCommentsOverlay {
  records: Vec<OverlayCommentRecord>,
  uuid_to_cid: HashMap<Uuid, u32>,
  durable_to_cid: HashMap<String, u32>,
  remap_raw_package: bool,
}

impl PostgresTextDocCommentsOverlay {
  /// Construct an overlay for a materialized Yjs document whose anchors were
  /// already resolved through [`TextDocCommentsOverlay::resolve_durable_id`].
  pub fn new(records: Vec<OverlayCommentRecord>) -> Self {
    let mut uuid_to_cid = HashMap::with_capacity(records.len());
    let mut durable_to_cid = HashMap::new();
    let mut next_id = 1u32;
    for rec in &records {
      let cid = next_id;
      next_id = next_id.saturating_add(1).max(1);
      uuid_to_cid.insert(rec.id, cid);
      if let Some(durable) = rec
        .text_doc_durable_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        durable_to_cid.entry(durable.to_owned()).or_insert(cid);
      }
    }
    Self {
      records,
      uuid_to_cid,
      durable_to_cid,
      remap_raw_package: false,
    }
  }

  /// Construct an overlay for an unedited raw `.docx` package (`load_raw == true`),
  /// remapping package `CommentStart`/`CommentEnd` IDs through `durable_id` so
  /// deleted comments never cross-attach to surviving comments.
  pub fn for_raw_package(records: Vec<OverlayCommentRecord>) -> Self {
    let mut overlay = Self::new(records);
    overlay.remap_raw_package = true;
    overlay
  }

  /// Whether this overlay has zero live Postgres comment records.
  pub fn is_empty(&self) -> bool {
    self.records.is_empty()
  }
}

impl TextDocCommentsOverlay for PostgresTextDocCommentsOverlay {
  fn resolve_durable_id(&mut self, durable_id: &str) -> Option<Option<u32>> {
    let trimmed = durable_id.trim();
    if trimmed.is_empty() {
      return Some(None);
    }
    // Returning Some(None) suppresses orphan anchors of deleted comments.
    Some(self.durable_to_cid.get(trimmed).copied())
  }

  fn apply(&mut self, doc: &mut Document) -> Result<(), TextDocMaterializeError> {
    // 0. For raw `.docx` packages, remap existing package CommentStart/End IDs
    //    via durable_id -> new Postgres cid BEFORE clearing `doc.comments`.
    if self.remap_raw_package {
      let pkg_id_to_durable = assign_text_doc_durable_ids(doc);
      let old_to_new: HashMap<u32, u32> = pkg_id_to_durable
        .into_iter()
        .filter_map(|(old_cid, durable)| {
          self
            .durable_to_cid
            .get(&durable)
            .copied()
            .map(|new_cid| (old_cid, new_cid))
        })
        .collect();
      remap_comment_anchors(&mut doc.body, &old_to_new);
      for part in doc.parts.values_mut() {
        if part.kind != PartKind::Comment {
          remap_comment_anchors(&mut part.blocks, &old_to_new);
        }
      }
    }

    // 1. Replace stale package comment definitions/parts with authoritative Postgres rows.
    doc.comments.clear();
    doc.parts.retain(|_, part| part.kind != PartKind::Comment);

    let mut next_part_id = doc.parts.keys().copied().max().unwrap_or(0).saturating_add(1).max(1);
    let mut live_cids: HashSet<u32> = HashSet::with_capacity(self.records.len());

    for rec in &self.records {
      let Some(&cid) = self.uuid_to_cid.get(&rec.id) else {
        continue;
      };
      while doc.parts.contains_key(&next_part_id) {
        next_part_id = next_part_id.saturating_add(1).max(1);
      }
      let part_id = next_part_id;
      next_part_id = next_part_id.saturating_add(1).max(1);

      let part_blocks = build_nonempty_comment_blocks(&rec.body_text);
      doc.parts.insert(
        part_id,
        Part {
          kind: PartKind::Comment,
          blocks: part_blocks,
          ..Default::default()
        },
      );

      let parent = rec.parent_id.and_then(|pid| self.uuid_to_cid.get(&pid).copied());
      let durable_id = rec
        .text_doc_durable_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(ToOwned::to_owned);

      doc.comments.insert(
        cid,
        Comment {
          author: rec.author_name.clone(),
          initials: rec.author_initials.clone(),
          date: rec.created_at_iso.clone(),
          parent,
          resolved: rec.resolved,
          part: part_id,
          durable_id,
          date_utc: Some(rec.created_at_iso.clone()),
        },
      );
      live_cids.insert(cid);
    }

    // 2. Strip any orphan CommentStart/CommentEnd anchors not backed by a live comment.
    prune_orphan_comment_anchors(&mut doc.body, &live_cids);
    for part in doc.parts.values_mut() {
      if part.kind != PartKind::Comment {
        prune_orphan_comment_anchors(&mut part.blocks, &live_cids);
      }
    }

    // 3. Collect comment IDs already anchored in the document.
    let mut anchored: HashSet<u32> = HashSet::new();
    collect_anchored_comment_ids(&doc.body, &mut anchored);
    for part in doc.parts.values() {
      if part.kind != PartKind::Comment {
        collect_anchored_comment_ids(&part.blocks, &mut anchored);
      }
    }

    // 4. Quote-fallback anchoring for restored snapshots or quote-only top-level comments.
    for rec in &self.records {
      if rec.parent_id.is_some() {
        continue;
      }
      let Some(&cid) = self.uuid_to_cid.get(&rec.id) else {
        continue;
      };
      if anchored.contains(&cid) {
        continue;
      }
      let Some(quote) = rec.quote.as_deref().map(str::trim).filter(|s| !s.is_empty()) else {
        continue;
      };
      if attach_quote_anchor(&mut doc.body, cid, quote) {
        anchored.insert(cid);
      }
    }

    Ok(())
  }
}

/// Guarantee at least one `Paragraph` exists in every comment part so Word emits
/// valid `w14:paraId` / `commentsExtended.xml` / `commentsIds.xml` / `commentsExtensible.xml`.
fn build_nonempty_comment_blocks(body_text: &str) -> Vec<Arc<Block>> {
  let lines: Vec<&str> = body_text.split('\n').collect();
  if lines.is_empty() || (lines.len() == 1 && lines[0].is_empty()) {
    return vec![para_block(Paragraph::new())];
  }
  lines
    .into_iter()
    .map(|line| para_block(Paragraph::with_text(line, CharProps::default())))
    .collect()
}

fn remap_comment_anchors(blocks: &mut [Arc<Block>], old_to_new: &HashMap<u32, u32>) {
  for block in blocks.iter_mut() {
    match &**block {
      Block::Para(p) => {
        let touches = p
          .objects
          .iter()
          .any(|o| matches!(o, InlineObject::CommentStart { .. } | InlineObject::CommentEnd { .. }));
        if touches && let Block::Para(p_mut) = Arc::make_mut(block) {
          let mut remove_offsets = Vec::new();
          for (off, obj) in p_mut.object_offsets().into_iter().zip(p_mut.objects.iter_mut()) {
            match obj {
              InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => match old_to_new.get(id) {
                Some(&new_id) => *id = new_id,
                None => remove_offsets.push(off),
              },
              _ => {}
            }
          }
          remove_offsets.sort_unstable_by(|a, b| b.cmp(a));
          for off in remove_offsets {
            let _ = p_mut.delete(off, off + craft_wordmodel::para::OBJ.len_utf8());
          }
        }
      }
      Block::Table(_) => {
        if let Block::Table(t_mut) = Arc::make_mut(block) {
          for row in &mut t_mut.rows {
            for cell in &mut row.cells {
              remap_comment_anchors(&mut cell.blocks, old_to_new);
            }
          }
        }
      }
    }
  }
}

fn prune_orphan_comment_anchors(blocks: &mut [Arc<Block>], live_cids: &HashSet<u32>) {
  for block in blocks.iter_mut() {
    match &**block {
      Block::Para(p) => {
        let has_orphan = p.objects.iter().any(|o| match o {
          InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } => !live_cids.contains(id),
          _ => false,
        });
        if has_orphan && let Block::Para(p_mut) = Arc::make_mut(block) {
          let mut remove_offsets: Vec<usize> = p_mut
            .object_offsets()
            .into_iter()
            .zip(&p_mut.objects)
            .filter_map(|(off, o)| match o {
              InlineObject::CommentStart { id } | InlineObject::CommentEnd { id } if !live_cids.contains(id) => {
                Some(off)
              }
              _ => None,
            })
            .collect();
          remove_offsets.sort_unstable_by(|a, b| b.cmp(a));
          for off in remove_offsets {
            let end = off + craft_wordmodel::para::OBJ.len_utf8();
            let _ = p_mut.delete(off, end);
          }
        }
      }
      Block::Table(_) => {
        if let Block::Table(t_mut) = Arc::make_mut(block) {
          for row in &mut t_mut.rows {
            for cell in &mut row.cells {
              prune_orphan_comment_anchors(&mut cell.blocks, live_cids);
            }
          }
        }
      }
    }
  }
}

fn collect_anchored_comment_ids(blocks: &[Arc<Block>], out: &mut HashSet<u32>) {
  for block in blocks {
    match &**block {
      Block::Para(p) => {
        for obj in &p.objects {
          if let InlineObject::CommentStart { id } = obj {
            out.insert(*id);
          }
        }
      }
      Block::Table(t) => {
        for row in &t.rows {
          for cell in &row.cells {
            collect_anchored_comment_ids(&cell.blocks, out);
          }
        }
      }
    }
  }
}

/// Find the first exact UTF-8 match of `quote` inside `blocks` and wrap it with
/// paired `CommentStart`/`CommentEnd` markers (mapping raw text offsets back to
/// paragraph byte offsets without swallowing adjacent `OBJ` markers).
fn attach_quote_anchor(blocks: &mut [Arc<Block>], cid: u32, quote: &str) -> bool {
  for block in blocks.iter_mut() {
    match &**block {
      Block::Para(p) => {
        let mut plain = String::with_capacity(p.text.len());
        let mut plain_start_to_para: Vec<usize> = Vec::with_capacity(p.text.len());
        let mut plain_end_to_para: Vec<usize> = Vec::with_capacity(p.text.len());
        for (byte_idx, ch) in p.text.char_indices() {
          if ch == craft_wordmodel::para::OBJ {
            continue;
          }
          let ch_end = byte_idx + ch.len_utf8();
          for _ in 0..ch.len_utf8() {
            plain_start_to_para.push(byte_idx);
            plain_end_to_para.push(ch_end);
          }
          plain.push(ch);
        }

        if let Some(match_start) = plain.find(quote) {
          let match_end_inclusive = match_start + quote.len() - 1;
          let para_start = plain_start_to_para[match_start];
          let para_end = plain_end_to_para[match_end_inclusive];
          if let Block::Para(p_mut) = Arc::make_mut(block)
            && p_mut
              .insert_object(para_end, InlineObject::CommentEnd { id: cid }, &CharProps::default())
              .is_ok()
          {
            if p_mut
              .insert_object(
                para_start,
                InlineObject::CommentStart { id: cid },
                &CharProps::default(),
              )
              .is_ok()
            {
              return true;
            }
            // Roll back CommentEnd so no dangling marker remains.
            let _ = p_mut.delete(para_end, para_end + craft_wordmodel::para::OBJ.len_utf8());
          }
        }
      }
      Block::Table(_) => {
        if let Block::Table(t_mut) = Arc::make_mut(block) {
          for row in &mut t_mut.rows {
            for cell in &mut row.cells {
              if attach_quote_anchor(&mut cell.blocks, cid, quote) {
                return true;
              }
            }
          }
        }
      }
    }
  }
  false
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::text_doc::comments::{
    build_doc_comment_content, extract_comment_plain_text, extract_imported_text_doc_comments,
  };

  #[test]
  fn imported_comments_ingest_envelope_and_overlay_roundtrip_with_raw_remap_and_xml_parts() {
    let mut doc = Document::default();
    let mut body_p = Paragraph::with_text("Alpha beta gamma.", CharProps::default());
    let beta_start = "Alpha ".len();
    let beta_end = beta_start + "beta".len();
    body_p
      .insert_object(beta_end, InlineObject::CommentEnd { id: 2 }, &CharProps::default())
      .expect("end 2");
    body_p
      .insert_object(beta_start, InlineObject::CommentStart { id: 2 }, &CharProps::default())
      .expect("start 2");
    // Deleted comment 1 sits in raw package with id=1 — must NOT cross-attach to surviving comment 2!
    let alpha_end = "Alpha".len();
    body_p
      .insert_object(alpha_end, InlineObject::CommentEnd { id: 1 }, &CharProps::default())
      .expect("end 1");
    body_p
      .insert_object(0, InlineObject::CommentStart { id: 1 }, &CharProps::default())
      .expect("start 1");
    doc.body = vec![para_block(body_p)];

    doc.parts.insert(
      10,
      Part {
        kind: PartKind::Comment,
        blocks: vec![para_block(Paragraph::with_text("Deleted note", CharProps::default()))],
        ..Default::default()
      },
    );
    doc.parts.insert(
      11,
      Part {
        kind: PartKind::Comment,
        blocks: vec![para_block(Paragraph::with_text("Surviving note", CharProps::default()))],
        ..Default::default()
      },
    );
    doc.comments.insert(
      1,
      Comment {
        author: "Deleted Author".to_owned(),
        initials: "DA".to_owned(),
        date: "2026-12-29T10:00:00Z".to_owned(),
        parent: None,
        resolved: false,
        part: 10,
        durable_id: Some("AAAAAAAA".to_owned()),
        date_utc: Some(String::new()),
      },
    );
    doc.comments.insert(
      2,
      Comment {
        author: "Alice Reviewer".to_owned(),
        initials: "AR".to_owned(),
        date: "2026-12-30T10:00:00Z".to_owned(),
        parent: None,
        resolved: false,
        part: 11,
        durable_id: Some("BBBBBBBB".to_owned()),
        date_utc: Some("2026-12-30T10:00:00Z".to_owned()),
      },
    );

    let extracted = extract_imported_text_doc_comments(&doc);
    assert_eq!(extracted.len(), 2);
    // Empty date_utc falls back cleanly to `comment.date`.
    assert_eq!(extracted[0].date_utc.as_deref(), Some("2026-12-29T10:00:00Z"));
    assert_eq!(extracted[1].text_doc_durable_id, "BBBBBBBB");

    // Envelope must use canonical Virgultum schema (`myoxus:page` -> `myoxus:note` -> `myoxus:paragraph`).
    let envelope = build_doc_comment_content("Line 1\n\nLine 3", Some("beta"));
    assert_eq!(envelope["snapshot"]["blocks"]["flavour"], "myoxus:page");
    assert_eq!(envelope["snapshot"]["blocks"]["children"][0]["flavour"], "myoxus:note");
    assert_eq!(
      envelope["snapshot"]["blocks"]["children"][0]["children"][0]["flavour"],
      "myoxus:paragraph"
    );
    assert_eq!(
      envelope["snapshot"]["blocks"]["children"][0]["children"][0]["props"]["text"]["$virgultum:internal:text$"],
      true
    );
    assert_eq!(envelope["preview"], "beta");
    assert_eq!(extract_comment_plain_text(&envelope), "Line 1\n\nLine 3");

    // Raw-package overlay where AAAAAAAA (old cid=1) was deleted and BBBBBBBB (old cid=2) survives
    // plus a new empty-body quote-fallback comment (cid=2).
    let surviving_uuid = Uuid::new_v4();
    let quote_uuid = Uuid::new_v4();
    let mut overlay = PostgresTextDocCommentsOverlay::for_raw_package(vec![
      OverlayCommentRecord {
        id: surviving_uuid,
        parent_id: None,
        text_doc_durable_id: Some("BBBBBBBB".to_owned()),
        author_name: "Alice Reviewer".to_owned(),
        author_initials: "AR".to_owned(),
        created_at_iso: "2026-12-30T10:00:00Z".to_owned(),
        resolved: true,
        body_text: "Surviving note".to_owned(),
        quote: None,
      },
      OverlayCommentRecord {
        id: quote_uuid,
        parent_id: None,
        text_doc_durable_id: Some("CCCCCCCC".to_owned()),
        author_name: "Carol Quote".to_owned(),
        author_initials: "CQ".to_owned(),
        created_at_iso: "2026-12-30T12:00:00Z".to_owned(),
        resolved: false,
        body_text: String::new(),
        quote: Some("gamma".to_owned()),
      },
    ]);
    overlay.apply(&mut doc).expect("apply raw overlay");

    // Verify surviving comment 1 anchors "beta" (NOT deleted comment's "Alpha"!).
    let p = doc.body[0].as_para().expect("body para");
    let mut starts: Vec<(u32, usize)> = p
      .object_offsets()
      .into_iter()
      .zip(&p.objects)
      .filter_map(|(off, o)| match o {
        InlineObject::CommentStart { id } => Some((*id, off)),
        _ => None,
      })
      .collect();
    starts.sort_unstable_by_key(|&(id, _)| id);
    assert_eq!(starts.len(), 2, "deleted AAAAAAAA anchor must be dropped");
    assert_eq!(starts[0].0, 1);
    assert!(p.text[starts[0].1..].contains("beta") && !p.text[..starts[0].1].contains("beta"));
    assert_eq!(starts[1].0, 2);
    assert!(p.text[starts[1].1..].contains("gamma"));

    assert!(
      doc
        .comments
        .values()
        .all(|c| { doc.parts.get(&c.part).is_some_and(|part| !part.blocks.is_empty()) })
    );

    // Round-trip through craft-docx write emits all 4 native Word comments XML parts.
    let docx_bytes = craft_docx::write(&doc).expect("write docx with overlaid comments");
    let mut zip = zip::ZipArchive::new(std::io::Cursor::new(docx_bytes)).expect("open docx zip");
    for part_name in [
      "word/comments.xml",
      "word/commentsExtended.xml",
      "word/commentsIds.xml",
      "word/commentsExtensible.xml",
    ] {
      assert!(zip.by_name(part_name).is_ok(), "missing {part_name} in exported docx");
    }
  }
}
