// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! Round-trip revision metadata and revision-reference rewriting from
//! `myoxus:word-doc` Yjs payloads into [`craft_wordmodel`] revisions.

use std::collections::{BTreeMap, HashMap};

use craft_wordmodel::{Revision, RevisionKind};
use serde_json::{Map, Value};
use yrs::{Any, Array as _, Map as YMap, Out, ReadTxn};

use super::yjs_schema::TextDocRevisionMeta;

/// Deterministic mapping from `myoxus:word-doc.revisions` string `revId` keys
/// to dense `u32` indices into `craft_wordmodel::Document::revisions`.
#[derive(Clone, Debug, Default)]
pub struct RevisionRegistry {
  rev_ids_to_index: BTreeMap<String, u32>,
  revisions: Vec<Revision>,
}

impl RevisionRegistry {
  /// Build a deterministic registry from `myoxus:word-doc.revisions`.
  pub fn from_yjs_map<T: ReadTxn>(revisions_map: Option<&yrs::MapRef>, txn: &T) -> Self {
    let Some(map) = revisions_map else {
      return Self::default();
    };

    let mut parsed: BTreeMap<String, Revision> = BTreeMap::new();
    for (rev_id, out) in map.iter(txn) {
      let val = yjs_out_to_json_value(out, txn);
      if let Ok(meta) = serde_json::from_value::<TextDocRevisionMeta>(val.clone()) {
        parsed.insert(
          rev_id.to_string(),
          Revision {
            kind: meta.kind,
            author: meta.author,
            date: meta.date,
            move_name: meta.move_name,
            date_utc: meta.date_utc,
          },
        );
      } else if let Some(obj) = val.as_object() {
        let kind = obj
          .get("kind")
          .and_then(|v| serde_json::from_value::<RevisionKind>(v.clone()).ok())
          .unwrap_or(RevisionKind::Insert);
        let author = obj
          .get("author")
          .and_then(Value::as_str)
          .unwrap_or_default()
          .to_string();
        let date = obj.get("date").and_then(Value::as_str).unwrap_or_default().to_string();
        let move_name = obj.get("moveName").and_then(Value::as_str).map(str::to_string);
        let date_utc = obj.get("dateUtc").and_then(Value::as_str).map(str::to_string);
        parsed.insert(
          rev_id.to_string(),
          Revision {
            kind,
            author,
            date,
            move_name,
            date_utc,
          },
        );
      }
    }

    let mut registry = Self::default();
    for (rev_id, rev) in parsed {
      let Ok(idx) = u32::try_from(registry.revisions.len()) else {
        break;
      };
      registry.rev_ids_to_index.insert(rev_id, idx);
      registry.revisions.push(rev);
    }
    registry
  }

  /// Resolve an existing `revId` or deterministically synthesize a fallback
  /// [`Revision`] entry if a concurrent edit left a dangling `revId` reference.
  pub fn resolve_rev_id(
    &mut self,
    rev_id: &str,
    default_kind: RevisionKind,
    fallback_author: Option<&str>,
    fallback_date: Option<&str>,
  ) -> u32 {
    if let Some(&idx) = self.rev_ids_to_index.get(rev_id) {
      return idx;
    }
    let idx = u32::try_from(self.revisions.len()).unwrap_or(u32::MAX);
    self.rev_ids_to_index.insert(rev_id.to_string(), idx);
    self.revisions.push(Revision {
      kind: default_kind,
      author: fallback_author.unwrap_or("Unknown").to_string(),
      date: fallback_date.unwrap_or_default().to_string(),
      move_name: None,
      date_utc: None,
    });
    idx
  }

  /// Rewrite string `revId` fields (`ins`, `del`, `numChange.rev`, `fmtChange.rev`,
  /// and nested `fmtChange.old`) inside a serialized property JSON object into `u32` indices.
  pub fn rewrite_props_json(&mut self, val: &mut Value) {
    let Some(obj) = val.as_object_mut() else {
      return;
    };

    rewrite_single_rev_field(self, obj, "ins", RevisionKind::Insert);
    rewrite_single_rev_field(self, obj, "del", RevisionKind::Delete);

    if let Some(num_change) = obj.get_mut("numChange").and_then(Value::as_object_mut) {
      rewrite_prop_change_header(self, num_change, RevisionKind::Format);
    }

    if let Some(fmt_change) = obj.get_mut("fmtChange").and_then(Value::as_object_mut) {
      rewrite_prop_change_header(self, fmt_change, RevisionKind::Format);
      if let Some(old) = fmt_change.get_mut("old") {
        self.rewrite_props_json(old);
      }
    }

    // RowProps::exceptions is an optional boxed TableProps that may carry fmtChange.
    if let Some(exceptions) = obj.get_mut("exceptions") {
      self.rewrite_props_json(exceptions);
    }
  }

  /// Rewrite revision references inside a serialized `SectionProps` JSON object
  /// (`fmtChange` and recursive `fmtChange.old`) and map header/footer `storyId`s
  /// to numeric `Part` IDs.
  pub fn rewrite_section_json(&mut self, val: &mut Value, story_to_part_id: &BTreeMap<String, u32>) {
    let Some(obj) = val.as_object_mut() else {
      return;
    };

    for field in ["headers", "footers"] {
      if let Some(set_obj) = obj.get_mut(field).and_then(Value::as_object_mut) {
        let mut rewritten = Map::new();
        for slot in ["default", "first", "even"] {
          if let Some(id_num) = set_obj.get(slot).and_then(Value::as_u64) {
            rewritten.insert(slot.to_string(), Value::from(id_num));
          } else if let Some(story_id) = set_obj.get(slot).and_then(Value::as_str)
            && let Some(&part_id) = story_to_part_id.get(story_id)
          {
            rewritten.insert(slot.to_string(), Value::from(part_id));
          }
        }
        if rewritten.is_empty() {
          obj.remove(field);
        } else {
          obj.insert(field.to_string(), Value::Object(rewritten));
        }
      }
    }

    if let Some(fmt_change) = obj.get_mut("fmtChange").and_then(Value::as_object_mut) {
      rewrite_prop_change_header(self, fmt_change, RevisionKind::Format);
      if let Some(old) = fmt_change.get_mut("old") {
        self.rewrite_section_json(old, story_to_part_id);
      }
    }
  }

  /// Rewrite revision references inside a serialized `craft_wordmodel::styles::Style`
  /// JSON object (`para`, `chr`, `paraChange`, `chrChange`, and `table` sub-parts).
  pub fn rewrite_style_json(&mut self, val: &mut Value) {
    let Some(obj) = val.as_object_mut() else {
      return;
    };

    if let Some(para) = obj.get_mut("para") {
      self.rewrite_props_json(para);
    }
    if let Some(chr) = obj.get_mut("chr") {
      self.rewrite_props_json(chr);
    }

    for change_key in ["paraChange", "chrChange"] {
      if let Some(change_obj) = obj.get_mut(change_key).and_then(Value::as_object_mut) {
        rewrite_prop_change_header(self, change_obj, RevisionKind::Format);
        if let Some(old) = change_obj.get_mut("old") {
          self.rewrite_props_json(old);
        }
      }
    }

    if let Some(table) = obj.get_mut("table").and_then(Value::as_object_mut) {
      for chr_key in [
        "headerChr",
        "bandChr",
        "firstColChr",
        "totalChr",
        "lastColChr",
        "colBandChr",
      ] {
        if let Some(chr) = table.get_mut(chr_key) {
          self.rewrite_props_json(chr);
        }
      }
      if let Some(regions) = table.get_mut("regions").and_then(Value::as_object_mut) {
        for region_val in regions.values_mut() {
          if let Some(chr) = region_val.as_object_mut().and_then(|r| r.get_mut("chr")) {
            self.rewrite_props_json(chr);
          }
        }
      }
    }
  }

  /// Consume the registry and return the ordered `Document::revisions` table.
  #[must_use]
  pub fn into_revisions(self) -> Vec<Revision> {
    self.revisions
  }

  /// Read-only view of collected revisions.
  #[must_use]
  pub fn revisions(&self) -> &[Revision] {
    &self.revisions
  }
}

/// Extract optional `ins`/`del` revision references from a serialized `ParaProps`
/// object (in case a TS writer recorded paragraph mark revisions on `para.props`)
/// without altering canonical `ParaProps` fields.
pub(crate) fn extract_para_mark_revs_from_props(
  registry: &mut RevisionRegistry,
  props_obj: &mut Map<String, Value>,
) -> (Option<u32>, Option<u32>) {
  let ins = take_rev_index(registry, props_obj, "ins", RevisionKind::Insert);
  let del = take_rev_index(registry, props_obj, "del", RevisionKind::Delete);
  (ins, del)
}

fn take_rev_index(
  registry: &mut RevisionRegistry,
  obj: &mut Map<String, Value>,
  key: &str,
  default_kind: RevisionKind,
) -> Option<u32> {
  let val = obj.remove(key)?;
  match val {
    Value::String(rev_id) if !rev_id.trim().is_empty() => {
      Some(registry.resolve_rev_id(&rev_id, default_kind, None, None))
    }
    Value::Number(num) => num.as_u64().and_then(|n| u32::try_from(n).ok()),
    _ => None,
  }
}

fn rewrite_single_rev_field(
  registry: &mut RevisionRegistry,
  obj: &mut Map<String, Value>,
  key: &str,
  default_kind: RevisionKind,
) {
  let Some(raw) = obj.get(key) else {
    return;
  };
  if let Some(rev_id) = raw.as_str() {
    if rev_id.trim().is_empty() {
      obj.remove(key);
    } else {
      let idx = registry.resolve_rev_id(rev_id, default_kind, None, None);
      obj.insert(key.to_string(), Value::from(idx));
    }
  } else if raw.is_null() {
    obj.remove(key);
  }
}

fn rewrite_prop_change_header(
  registry: &mut RevisionRegistry,
  change_obj: &mut Map<String, Value>,
  default_kind: RevisionKind,
) {
  let author = change_obj.get("author").and_then(Value::as_str).map(str::to_string);
  let date = change_obj.get("date").and_then(Value::as_str).map(str::to_string);
  if let Some(rev_id) = change_obj.get("rev").and_then(Value::as_str).map(str::to_string) {
    let idx = registry.resolve_rev_id(&rev_id, default_kind, author.as_deref(), date.as_deref());
    change_obj.insert("rev".to_string(), Value::from(idx));
  }
  change_obj.remove("author");
  change_obj.remove("date");
}

/// Convert [`yrs::Any`] to [`serde_json::Value`], preserving integer representation
/// for finite whole-number `f64` values so `serde_json::from_value` succeeds for both
/// integer (`u32`, `u16`, `u8`, `i32`, `usize`) and float (`f32`, `f64`) target fields.
pub(crate) fn yjs_any_to_json_value(value: &Any) -> Value {
  match value {
    Any::Null | Any::Undefined => Value::Null,
    Any::Bool(b) => Value::Bool(*b),
    Any::Number(n) => {
      if let Some(i) = n.as_i64() {
        return Value::Number(serde_json::Number::from(i));
      }
      let Some(f) = n.as_f64() else {
        return Value::Null;
      };
      if !f.is_finite() {
        return Value::Null;
      }
      if f.fract() == 0.0 {
        if f >= 0.0 && f <= (u64::MAX as f64) {
          let u = f as u64;
          if (u as f64) == f {
            return Value::Number(serde_json::Number::from(u));
          }
        } else if f < 0.0 && f >= (i64::MIN as f64) {
          let i = f as i64;
          if (i as f64) == f {
            return Value::Number(serde_json::Number::from(i));
          }
        }
      }
      serde_json::Number::from_f64(f)
        .map(Value::Number)
        .unwrap_or(Value::Null)
    }
    Any::BigInt(i) => Value::Number(serde_json::Number::from(*i)),
    Any::String(s) => Value::String(s.to_string()),
    Any::Array(items) => Value::Array(items.iter().map(yjs_any_to_json_value).collect()),
    Any::Map(map) => {
      let mut out = Map::new();
      for (k, v) in map.iter() {
        if !matches!(v, Any::Undefined) {
          out.insert(k.to_string(), yjs_any_to_json_value(v));
        }
      }
      Value::Object(out)
    }
    Any::Buffer(buf) => Value::Array(buf.iter().map(|b| Value::from(*b)).collect()),
  }
}

/// Convert [`yrs::Out`] to [`serde_json::Value`], preserving integer whole-number precision.
pub(crate) fn yjs_out_to_json_value<T: ReadTxn>(value: Out, txn: &T) -> Value {
  match value {
    Out::Any(any) => yjs_any_to_json_value(&any),
    Out::YArray(arr) => Value::Array(arr.iter(txn).map(|v| yjs_out_to_json_value(v, txn)).collect()),
    Out::YMap(map) => {
      let mut out = Map::new();
      for (k, v) in map.iter(txn) {
        if !matches!(v, Out::Any(Any::Undefined)) {
          out.insert(k.to_string(), yjs_out_to_json_value(v, txn));
        }
      }
      Value::Object(out)
    }
    Out::YText(text) => {
      use yrs::GetString;
      Value::String(text.get_string(txn))
    }
    _ => Value::Null,
  }
}

/// Convert a `yrs::types::Attrs` (`HashMap<Arc<str>, Any>`) into a `serde_json::Value::Object`.
pub(crate) fn attrs_to_json_object(attrs: &HashMap<std::sync::Arc<str>, Any>) -> Value {
  let mut out = Map::with_capacity(attrs.len());
  for (k, v) in attrs {
    if !matches!(v, Any::Undefined | Any::Null) {
      out.insert(k.to_string(), yjs_any_to_json_value(v));
    }
  }
  Value::Object(out)
}

#[cfg(test)]
mod tests {
  use super::*;
  use craft_wordmodel::props::{CharProps, ParaProps, RowProps, TableProps};
  use craft_wordmodel::section::SectionProps;
  use craft_wordmodel::styles::{Style, StyleKind};
  use yrs::{Doc, MapPrelim, Transact};

  #[test]
  fn revisions_registry_rewrites_all_revision_targets_deterministically() {
    let ydoc = Doc::new();
    let rev_map = ydoc.get_or_insert_map("revisions");
    {
      let mut txn = ydoc.transact_mut();
      rev_map.insert(
        &mut txn,
        "rev-ins-1",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "kind": "insert",
          "author": "Alice",
          "date": "2026-12-30T10:00:00Z",
          "moveName": "move-1",
          "dateUtc": "2026-12-30T10:00:00Z"
        }))
        .expect("any"),
      );
      rev_map.insert(
        &mut txn,
        "rev-del-1",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "kind": "delete",
          "author": "Bob",
          "date": "2026-12-30T10:05:00Z"
        }))
        .expect("any"),
      );
      rev_map.insert(
        &mut txn,
        "rev-fmt-1",
        crate::text_doc::yjs_schema::json_to_yrs_any(&serde_json::json!({
          "kind": "format",
          "author": "Carol",
          "date": "2026-12-30T10:06:00Z"
        }))
        .expect("any"),
      );
    }

    let txn = ydoc.transact();
    let mut reg = RevisionRegistry::from_yjs_map(Some(&rev_map), &txn);
    assert_eq!(reg.revisions().len(), 3);

    // Run CharProps with ins + del + nested fmtChange.old
    let mut run_val = serde_json::json!({
      "bold": true,
      "ins": "rev-ins-1",
      "del": "rev-del-1",
      "fmtChange": {
        "rev": "rev-fmt-1",
        "old": { "bold": false }
      }
    });
    reg.rewrite_props_json(&mut run_val);
    let char_props: CharProps = serde_json::from_value(run_val).expect("CharProps");
    assert!(char_props.ins.is_some());
    assert!(char_props.del.is_some());
    assert_eq!(char_props.fmt_change.as_ref().map(|c| c.old.bold), Some(Some(false)));
    let ins_idx = char_props.ins.expect("ins idx");
    assert_eq!(reg.revisions()[ins_idx as usize].move_name.as_deref(), Some("move-1"));
    assert_eq!(
      reg.revisions()[ins_idx as usize].date_utc.as_deref(),
      Some("2026-12-30T10:00:00Z")
    );

    // ParaProps with numChange + fmtChange
    let mut para_val = serde_json::json!({
      "numChange": { "rev": "rev-fmt-1", "original": "1." },
      "fmtChange": { "rev": "rev-fmt-1", "old": { "spaceAfter": 6.0 } }
    });
    reg.rewrite_props_json(&mut para_val);
    let para_props: ParaProps = serde_json::from_value(para_val).expect("ParaProps");
    assert_eq!(para_props.num_change.as_ref().map(|n| n.original.as_str()), Some("1."));
    assert_eq!(
      para_props.fmt_change.as_ref().map(|c| c.old.space_after),
      Some(Some(6.0))
    );

    // RowProps + TableProps + SectionProps + Style
    let mut row_val = serde_json::json!({
      "del": "rev-del-1",
      "fmtChange": { "rev": "rev-fmt-1", "old": { "cantSplit": true } }
    });
    reg.rewrite_props_json(&mut row_val);
    let row_props: RowProps = serde_json::from_value(row_val).expect("RowProps");
    assert!(row_props.del.is_some());
    assert_eq!(row_props.fmt_change.as_ref().map(|c| c.old.cant_split), Some(true));

    let mut tbl_val = serde_json::json!({
      "fmtChange": { "rev": "rev-fmt-1", "old": { "fixed": true } }
    });
    reg.rewrite_props_json(&mut tbl_val);
    let tbl_props: TableProps = serde_json::from_value(tbl_val).expect("TableProps");
    assert_eq!(tbl_props.fmt_change.as_ref().map(|c| c.old.fixed), Some(true));

    let story_map = BTreeMap::from([("header:1".to_string(), 1u32)]);
    let mut sec_val = serde_json::json!({
      "headers": { "default": "header:1" },
      "fmtChange": { "rev": "rev-fmt-1", "old": { "landscape": true, "headers": { "default": "header:1" } } }
    });
    reg.rewrite_section_json(&mut sec_val, &story_map);
    let sec_props: SectionProps = serde_json::from_value(sec_val).expect("SectionProps");
    assert_eq!(sec_props.headers.default, Some(1));
    assert_eq!(
      sec_props
        .fmt_change
        .as_ref()
        .map(|c| (c.old.landscape, c.old.headers.default)),
      Some((true, Some(1)))
    );

    let mut style_val = serde_json::json!({
      "id": "Custom",
      "name": "Custom",
      "kind": "paragraph",
      "paraChange": { "rev": "rev-fmt-1", "old": { "spaceAfter": 0.0 } },
      "chrChange": { "rev": "rev-fmt-1", "old": { "size": 10.0 } }
    });
    reg.rewrite_style_json(&mut style_val);
    let style: Style = serde_json::from_value(style_val).expect("Style");
    assert_eq!(style.kind, StyleKind::Paragraph);
    assert!(style.para_change.is_some());
    assert!(style.chr_change.is_some());

    // Dangling revId synthesizes fallback revision rather than dropping
    let mut dangling = serde_json::json!({
      "fmtChange": { "rev": "rev-missing", "author": "FallbackAuthor", "date": "2026-12-31T00:00:00Z", "old": { "italic": true } }
    });
    reg.rewrite_props_json(&mut dangling);
    let dp: CharProps = serde_json::from_value(dangling).expect("dangling CharProps");
    let d_idx = dp.fmt_change.expect("fmt_change").rev as usize;
    assert_eq!(reg.revisions()[d_idx].author, "FallbackAuthor");
    assert_eq!(reg.revisions()[d_idx].kind, RevisionKind::Format);
  }

  #[test]
  fn yjs_any_to_json_value_preserves_integers_and_floats() {
    let ydoc = Doc::new();
    let m = ydoc.get_or_insert_map("m");
    {
      let mut txn = ydoc.transact_mut();
      let sub = m.insert(&mut txn, "sub", MapPrelim::default());
      sub.insert(&mut txn, "u", Any::from(42.0_f64));
      sub.insert(&mut txn, "f", Any::from(11.5_f64));
    }
    let txn = ydoc.transact();
    let v = yjs_out_to_json_value(Out::YMap(m), &txn);
    #[derive(serde::Deserialize)]
    struct Target {
      u: u32,
      f: f32,
    }
    let parsed: Target = serde_json::from_value(v["sub"].clone()).expect("integer + float");
    assert_eq!(parsed.u, 42);
    assert!((parsed.f - 11.5).abs() < 1e-6);
  }
}
