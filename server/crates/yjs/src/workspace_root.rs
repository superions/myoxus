// SPDX-License-Identifier: AGPL-3.0-or-later
//! Workspace root document creation, metadata/label/tag projection, and page-trash extraction.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use tracing::{debug, instrument, trace, warn};
use yrs::updates::decoder::Decode;
use yrs::{Any, Array, Doc, GetString, Map, ReadTxn, StateVector, Text, Transact, Update};

use super::legacy_database::{block_string, yjs_any_to_json};
use super::portable_snapshot::json_to_yjs_any;
use super::references::resolve_flavour;

/// Creates the minimal initial Yjs binary for a workspace root document.
///
/// The AFFiNE/Virgultum frontend expects the root doc to contain a YMap
/// called `meta` with at least a `name` (String) and `pages` (YArray).
/// Without this structure, a newly created workspace appears blank because
/// the client loads an empty Yjs doc and never auto-initializes it.
#[instrument]
pub fn create_initial_workspace_doc(name: &str) -> Vec<u8> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let update = {
    let mut txn = doc.transact_mut();
    meta.insert(&mut txn, "name", name);
    meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
    meta.insert(&mut txn, "docKindProjectionVersion", Any::from(1_f64));
    txn.encode_update_v1()
  };
  debug!(name, update_size = update.len(), "created initial workspace root doc");
  update
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ImportedWorkspacePage {
  pub id: String,
  pub title: String,
  pub mode: String,
  pub parent_id: Option<String>,
  pub order: String,
  pub created_at_ms: i64,
  pub updated_at_ms: i64,
  pub is_trashed: bool,
  /// Optional read-only `systemDocKind` (`None` for ordinary `"content"` docs).
  pub system_doc_kind: Option<String>,
}

/// Build the complete root metadata state for a hidden workspace import.
/// Page ordering is supplied by the validated decoder; hierarchy and trash
/// flags remain portable metadata rather than client-side reconstruction.
pub fn create_imported_workspace_doc(name: &str, pages: &[ImportedWorkspacePage]) -> Vec<u8> {
  create_imported_workspace_doc_with_overview(name, pages, None)
}

/// Build the complete root metadata state for a hidden workspace import,
/// optionally projecting `rootOverviewDocId` and per-page `systemDocKind`
/// alongside `docKindProjectionVersion = 1`.
pub fn create_imported_workspace_doc_with_overview(
  name: &str,
  pages: &[ImportedWorkspacePage],
  root_overview_doc_id: Option<&str>,
) -> Vec<u8> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    meta.insert(&mut txn, "name", name);
    meta.insert(&mut txn, "docKindProjectionVersion", Any::from(1_f64));
    if let Some(root_overview_id) = root_overview_doc_id.filter(|id| !id.trim().is_empty()) {
      meta.insert(&mut txn, "rootOverviewDocId", Any::String(root_overview_id.into()));
    }
    let target_pages = meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
    for page in pages {
      let mut values = HashMap::from([
        ("id".to_string(), Any::String(page.id.clone().into())),
        ("title".to_string(), Any::String(page.title.clone().into())),
        ("mode".to_string(), Any::String(page.mode.clone().into())),
        ("order".to_string(), Any::String(page.order.clone().into())),
        ("createDate".to_string(), Any::from(page.created_at_ms as f64)),
        ("updatedDate".to_string(), Any::from(page.updated_at_ms as f64)),
      ]);
      if let Some(parent_id) = &page.parent_id {
        values.insert("parentId".to_string(), Any::String(parent_id.clone().into()));
      }
      if page.is_trashed {
        values.insert("trash".to_string(), Any::Bool(true));
      }
      if let Some(kind) = page
        .system_doc_kind
        .as_deref()
        .filter(|kind| !kind.is_empty() && *kind != "content")
      {
        values.insert("systemDocKind".to_string(), Any::String(kind.into()));
      }
      target_pages.push_back(&mut txn, values.into_iter().collect::<yrs::MapPrelim>());
    }
  }
  doc.transact().encode_state_as_update_v1(&StateVector::default())
}

/// Project portable labels into detached import/export root bytes. This helper
/// does not write a live document, invalidate caches or broadcast sync updates.
pub fn project_workspace_tags_in_root_doc(
  update: &[u8],
  catalog: &serde_json::Value,
  assignments: &HashMap<String, Vec<String>>,
) -> Result<Vec<u8>, String> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(update).map_err(|error| error.to_string())?)
      .map_err(|error| error.to_string())?;
    let properties = match meta.get(&txn, "properties") {
      Some(yrs::Out::YMap(properties)) => properties,
      None => meta.insert(&mut txn, "properties", yrs::MapPrelim::default()),
      _ => return Err("workspace properties must be a shared map".into()),
    };
    let tags = match properties.get(&txn, "tags") {
      Some(yrs::Out::YMap(tags)) => tags,
      None => properties.insert(&mut txn, "tags", yrs::MapPrelim::default()),
      _ => return Err("workspace tags must be a shared map".into()),
    };
    tags.insert(&mut txn, "options", json_to_yjs_any(catalog)?);
    if let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") {
      let pages = pages.iter(&txn).collect::<Vec<_>>();
      for page in pages {
        if let yrs::Out::YMap(page) = page {
          let id = page.get(&txn, "id").and_then(|value| match value {
            yrs::Out::Any(Any::String(id)) => Some(id.to_string()),
            _ => None,
          });
          if let Some(ids) = id.as_ref().and_then(|id| assignments.get(id)) {
            page.insert(&mut txn, "tags", json_to_yjs_any(&serde_json::json!(ids))?);
          }
        }
      }
    }
  }
  Ok(doc.transact().encode_state_as_update_v1(&StateVector::default()))
}

/// Adds page entries to the workspace root doc's `meta.pages` YArray.
///
/// The frontend reads `rootDoc.getMap('meta').get('pages')` as a
/// `YArray<YMap<{id: string, title: string}>>` to discover which pages exist
/// in the workspace sidebar.  This function merges all existing updates,
/// appends the new page entries to the `pages` array, and returns **only the
/// incremental update** (not the full doc state).
///
/// # Arguments
/// * `existing_updates` — all Yjs v1 update payloads for the root doc
/// * `pages` — list of `(doc_id_string, title)` pairs to add
///
/// # Returns
/// A Yjs v1 update containing only the new page entries.
#[instrument(skip(existing_updates, pages))]
pub fn add_pages_to_root_doc(existing_updates: &[Vec<u8>], pages: &[(String, String)]) -> Result<Vec<u8>, String> {
  let with_kinds: Vec<(String, String, Option<&str>)> = pages
    .iter()
    .map(|(id, title)| (id.clone(), title.clone(), None))
    .collect();
  add_pages_to_root_doc_with_kinds(existing_updates, &with_kinds)
}

/// Adds page entries to the workspace root doc's `meta.pages` YArray while
/// optionally projecting read-only `systemDocKind` for non-content documents.
///
/// Ordinary `"content"` documents pass `None` (or `Some("content")`) and omit
/// `systemDocKind` so regular creates emit no extra root fields. Mermaid/BPMN's
/// pre-existing `docKind` key is never touched.
#[instrument(skip(existing_updates, pages))]
pub fn add_pages_to_root_doc_with_kinds(
  existing_updates: &[Vec<u8>],
  pages: &[(String, String, Option<&str>)],
) -> Result<Vec<u8>, String> {
  add_pages_to_root_doc_with_kinds_and_overview(existing_updates, pages, None)
}

/// Adds page entries (with optional `systemDocKind`) and optionally sets
/// `meta.rootOverviewDocId` + `meta.docKindProjectionVersion = 1` in **one
/// single incremental root Yjs update**.
#[instrument(skip(existing_updates, pages))]
pub fn add_pages_to_root_doc_with_kinds_and_overview(
  existing_updates: &[Vec<u8>],
  pages: &[(String, String, Option<&str>)],
  root_overview_doc_id: Option<&str>,
) -> Result<Vec<u8>, String> {
  if pages.is_empty() && root_overview_doc_id.is_none() {
    return Ok(Vec::new());
  }

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");

  // Apply each update in its own transaction to mirror normal sync replay.
  // Later delete sets must see already-integrated structs; batching the whole
  // history into one transaction can leave Rust-side phantom root entries that
  // the JS/Yjs client has already removed.
  for update_data in existing_updates {
    if !update_data.is_empty() {
      let u = Update::decode_v1(update_data).map_err(|e| e.to_string())?;
      let mut txn = doc.transact_mut();
      txn.apply_update(u).map_err(|e| e.to_string())?;
    }
  }

  // Capture state vector before our changes
  let sv_before = {
    let txn = doc.transact();
    txn.state_vector()
  };

  let mut appended_pages = 0usize;
  let mut repaired_pages = 0usize;

  // Append new pages to the pages array, or repair existing hidden entries.
  {
    let mut txn = doc.transact_mut();
    let version_matches = matches!(
      meta.get(&txn, "docKindProjectionVersion"),
      Some(yrs::Out::Any(Any::Number(n))) if n.as_f64() == Some(1.0)
    ) || matches!(
      meta.get(&txn, "docKindProjectionVersion"),
      Some(yrs::Out::Any(Any::BigInt(1)))
    );
    if !version_matches {
      meta.insert(&mut txn, "docKindProjectionVersion", Any::from(1_f64));
    }
    if let Some(root_overview_id) = root_overview_doc_id.filter(|id| !id.trim().is_empty()) {
      meta.insert(&mut txn, "rootOverviewDocId", Any::String(root_overview_id.into()));
    }
    let pages_array = match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(arr)) => arr,
      _ => {
        // pages array doesn't exist yet — create it
        meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
        match meta.get(&txn, "pages") {
          Some(yrs::Out::YArray(arr)) => arr,
          _ => return Err("Failed to create pages array in root doc".to_string()),
        }
      }
    };

    for (page_id, title, system_doc_kind) in pages {
      let normalized_kind = system_doc_kind.filter(|kind| !kind.is_empty() && *kind != "content");
      let existing_pages: Vec<_> = pages_array
        .iter(&txn)
        .filter_map(|item| {
          let yrs::Out::YMap(page) = item else {
            return None;
          };
          match page.get(&txn, "id") {
            Some(yrs::Out::Any(yrs::Any::String(id))) if id.as_ref() == page_id.as_str() => Some(page),
            _ => None,
          }
        })
        .collect();

      if !existing_pages.is_empty() {
        // A seed/import rerun is allowed to make a live relational document
        // visible again. Repair every matching CRDT entry instead of appending a
        // duplicate, because server-side trash sync uses any-trash-wins for
        // duplicate page IDs.
        for page in existing_pages {
          page.insert(&mut txn, "title", yrs::Any::String(title.clone().into()));
          page.remove(&mut txn, "trash");
          if let Some(kind) = normalized_kind {
            page.insert(&mut txn, "systemDocKind", yrs::Any::String(kind.into()));
          } else {
            page.remove(&mut txn, "systemDocKind");
          }
        }
        repaired_pages += 1;
      } else {
        let mut fields = HashMap::from([
          ("id".to_string(), yrs::Any::String(page_id.clone().into())),
          ("title".to_string(), yrs::Any::String(title.clone().into())),
        ]);
        if let Some(kind) = normalized_kind {
          fields.insert("systemDocKind".to_string(), yrs::Any::String(kind.into()));
        }
        pages_array.push_back(&mut txn, fields.into_iter().collect::<yrs::MapPrelim>());
        appended_pages += 1;
      }
    }
  }

  // Encode only the diff (new entries)
  let txn = doc.transact();
  let diff = txn.encode_diff_v1(&sv_before);
  debug!(
    pages_requested = pages.len(),
    pages_appended = appended_pages,
    pages_repaired = repaired_pages,
    diff_size = diff.len(),
    "updated root doc page entries"
  );
  Ok(diff)
}

/// Reconcile `meta.pages[].systemDocKind` for one or more page IDs in a single
/// root-doc pass.
///
/// Every matching `meta.pages` entry (including CRDT duplicates) is brought into
/// alignment with SQL's authoritative `doc_kind`: non-`"content"` kinds write
/// `systemDocKind`, while `"content"` (`None`) removes any spoofed or stale
/// `systemDocKind` key. Mermaid/BPMN's `docKind` key is never modified.
/// Returns an empty `Vec` when no entry requires modification.
#[instrument(skip(root_doc_update, updates), fields(update_count = updates.len(), root_size = root_doc_update.len()))]
pub fn reconcile_root_pages_system_doc_kind(
  root_doc_update: &[u8],
  updates: &[(String, Option<&str>)],
) -> Result<Vec<u8>, String> {
  if root_doc_update.is_empty() || updates.is_empty() {
    return Ok(Vec::new());
  }
  let expected_by_id: HashMap<&str, Option<&str>> = updates
    .iter()
    .map(|(id, kind)| (id.as_str(), kind.filter(|k| !k.is_empty() && *k != "content")))
    .collect();

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let update = Update::decode_v1(root_doc_update)
    .map_err(|error| format!("reconcile_root_pages_system_doc_kind: decode failed: {error}"))?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|error| format!("reconcile_root_pages_system_doc_kind: apply failed: {error}"))?;

  let state_before = doc.transact().state_vector();
  let mut changed = false;

  {
    let mut txn = doc.transact_mut();
    let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") else {
      return Ok(Vec::new());
    };
    let matching: Vec<(yrs::MapRef, Option<&str>)> = pages
      .iter(&txn)
      .filter_map(|item| {
        let yrs::Out::YMap(page) = item else {
          return None;
        };
        let Some(yrs::Out::Any(Any::String(id))) = page.get(&txn, "id") else {
          return None;
        };
        expected_by_id
          .get(id.as_ref())
          .copied()
          .map(|expected| (page, expected))
      })
      .collect();

    for (page, expected) in matching {
      match expected {
        Some(kind) => {
          let matches_current = matches!(
            page.get(&txn, "systemDocKind"),
            Some(yrs::Out::Any(Any::String(current))) if current.as_ref() == kind
          );
          if !matches_current {
            page.insert(&mut txn, "systemDocKind", Any::String(kind.into()));
            changed = true;
          }
        }
        None => {
          if page.get(&txn, "systemDocKind").is_some() {
            page.remove(&mut txn, "systemDocKind");
            changed = true;
          }
        }
      }
    }
  }

  if !changed {
    return Ok(Vec::new());
  }
  let diff = doc.transact().encode_diff_v1(&state_before);
  Ok(diff)
}

/// Reconcile `meta.docKindProjectionVersion = 1`, `meta.rootOverviewDocId`, and
/// `meta.pages[].systemDocKind` across the workspace root document in a single
/// idempotent delta.
///
/// - Every `meta.pages` entry whose `id` appears in `expected_page_kinds` gets
///   `systemDocKind` set for non-`"content"` kinds and removed for `"content"`
///   (`None`), without ever touching Mermaid/BPMN's `docKind` key.
/// - `meta.docKindProjectionVersion` is ensured to be `1`.
/// - `meta.rootOverviewDocId` is set to `Some(id)` or removed when `None`.
/// - Returns an empty `Vec` when the root document is already converged.
#[instrument(skip(root_doc_update, expected_page_kinds), fields(page_count = expected_page_kinds.len(), root_size = root_doc_update.len()))]
pub fn reconcile_root_doc_kind_and_overview_projection(
  root_doc_update: &[u8],
  expected_page_kinds: &HashMap<String, Option<String>>,
  root_overview_doc_id: Option<&str>,
) -> Result<Vec<u8>, String> {
  if root_doc_update.is_empty() {
    return Ok(Vec::new());
  }

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let update = Update::decode_v1(root_doc_update)
    .map_err(|error| format!("reconcile_root_doc_kind_and_overview_projection: decode failed: {error}"))?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|error| format!("reconcile_root_doc_kind_and_overview_projection: apply failed: {error}"))?;

  let state_before = doc.transact().state_vector();
  let mut changed = false;

  {
    let mut txn = doc.transact_mut();

    let version_matches = matches!(
      meta.get(&txn, "docKindProjectionVersion"),
      Some(yrs::Out::Any(Any::Number(n))) if n.as_f64() == Some(1.0)
    ) || matches!(
      meta.get(&txn, "docKindProjectionVersion"),
      Some(yrs::Out::Any(Any::BigInt(1)))
    );
    if !version_matches {
      meta.insert(&mut txn, "docKindProjectionVersion", Any::from(1_f64));
      changed = true;
    }

    match root_overview_doc_id.filter(|id| !id.is_empty()) {
      Some(expected_id) => {
        let matches_current = matches!(
          meta.get(&txn, "rootOverviewDocId"),
          Some(yrs::Out::Any(Any::String(current))) if current.as_ref() == expected_id
        );
        if !matches_current {
          meta.insert(&mut txn, "rootOverviewDocId", Any::String(expected_id.into()));
          changed = true;
        }
      }
      None => {
        if meta.get(&txn, "rootOverviewDocId").is_some() {
          meta.remove(&mut txn, "rootOverviewDocId");
          changed = true;
        }
      }
    }

    if let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") {
      let matching: Vec<(yrs::MapRef, Option<&str>)> = pages
        .iter(&txn)
        .filter_map(|item| {
          let yrs::Out::YMap(page) = item else {
            return None;
          };
          let Some(yrs::Out::Any(Any::String(id))) = page.get(&txn, "id") else {
            return None;
          };
          expected_page_kinds.get(id.as_ref()).map(|expected| {
            (
              page,
              expected
                .as_deref()
                .filter(|kind| !kind.is_empty() && *kind != "content"),
            )
          })
        })
        .collect();

      for (page, expected) in matching {
        match expected {
          Some(kind) => {
            let matches_current = matches!(
              page.get(&txn, "systemDocKind"),
              Some(yrs::Out::Any(Any::String(current))) if current.as_ref() == kind
            );
            if !matches_current {
              page.insert(&mut txn, "systemDocKind", Any::String(kind.into()));
              changed = true;
            }
          }
          None => {
            if page.get(&txn, "systemDocKind").is_some() {
              page.remove(&mut txn, "systemDocKind");
              changed = true;
            }
          }
        }
      }
    }
  }

  if !changed {
    return Ok(Vec::new());
  }
  let diff = doc.transact().encode_diff_v1(&state_before);
  Ok(diff)
}

/// Reconcile `meta.rootOverviewDocId` on the workspace root document in one
/// idempotent delta.
///
/// Sets `meta.rootOverviewDocId` to `expected` when `Some(id)` (non-empty), or
/// removes it when `None`. Returns an empty `Vec` when already converged.
#[instrument(skip(root_doc_update), fields(root_size = root_doc_update.len()))]
pub fn reconcile_root_overview_doc_id(
  root_doc_update: &[u8],
  root_overview_doc_id: Option<&str>,
) -> Result<Vec<u8>, String> {
  if root_doc_update.is_empty() {
    return Ok(Vec::new());
  }

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let update = Update::decode_v1(root_doc_update)
    .map_err(|error| format!("reconcile_root_overview_doc_id: decode failed: {error}"))?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|error| format!("reconcile_root_overview_doc_id: apply failed: {error}"))?;

  let state_before = doc.transact().state_vector();
  let mut changed = false;

  {
    let mut txn = doc.transact_mut();
    match root_overview_doc_id.filter(|id| !id.is_empty()) {
      Some(expected_id) => {
        let matches_current = matches!(
          meta.get(&txn, "rootOverviewDocId"),
          Some(yrs::Out::Any(Any::String(current))) if current.as_ref() == expected_id
        );
        if !matches_current {
          meta.insert(&mut txn, "rootOverviewDocId", Any::String(expected_id.into()));
          changed = true;
        }
      }
      None => {
        if meta.get(&txn, "rootOverviewDocId").is_some() {
          meta.remove(&mut txn, "rootOverviewDocId");
          changed = true;
        }
      }
    }
  }

  if !changed {
    return Ok(Vec::new());
  }
  let diff = doc.transact().encode_diff_v1(&state_before);
  Ok(diff)
}

/// Incremental mutation of one existing workspace-root page entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootPageMetadataMutation {
  pub update: Vec<u8>,
  pub matched_entries: usize,
}

/// Update title, trash state and timestamps of one root `meta.pages` entry.
///
/// Every matching entry is updated so old duplicate metadata converges instead
/// of retaining contradictory title or trash values. The caller decides which
/// fields change; untouched fields preserve their current CRDT value.
#[instrument(skip(root_doc_update, title), fields(%page_id, root_size = root_doc_update.len()))]
pub fn update_root_page_metadata(
  root_doc_update: &[u8],
  page_id: &str,
  title: Option<&str>,
  is_trashed: Option<bool>,
  created_at_ms: Option<i64>,
  updated_at_ms: i64,
) -> Result<RootPageMetadataMutation, String> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  if !root_doc_update.is_empty() {
    let update = Update::decode_v1(root_doc_update)
      .map_err(|error| format!("update_root_page_metadata: decode failed: {error}"))?;
    doc
      .transact_mut()
      .apply_update(update)
      .map_err(|error| format!("update_root_page_metadata: apply failed: {error}"))?;
  }
  let state_before = doc.transact().state_vector();
  let targets = {
    let txn = doc.transact();
    let pages = match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(pages)) => pages,
      _ => {
        return Ok(RootPageMetadataMutation {
          update: Vec::new(),
          matched_entries: 0,
        });
      }
    };
    pages
      .iter(&txn)
      .filter_map(|entry| {
        let yrs::Out::YMap(page) = entry else {
          return None;
        };
        match page.get(&txn, "id") {
          Some(yrs::Out::Any(Any::String(id))) if id.as_ref() == page_id => Some(page),
          _ => None,
        }
      })
      .collect::<Vec<_>>()
  };

  if targets.is_empty() {
    return Ok(RootPageMetadataMutation {
      update: Vec::new(),
      matched_entries: 0,
    });
  }
  {
    let mut txn = doc.transact_mut();
    for page in &targets {
      if let Some(title) = title {
        page.insert(&mut txn, "title", Any::String(title.into()));
      }
      if let Some(is_trashed) = is_trashed {
        if is_trashed {
          page.insert(&mut txn, "trash", Any::Bool(true));
        } else {
          page.remove(&mut txn, "trash");
        }
      }
      if let Some(created_at_ms) = created_at_ms {
        page.insert(&mut txn, "createDate", Any::from(created_at_ms as f64));
      }
      page.insert(&mut txn, "updatedDate", Any::from(updated_at_ms as f64));
    }
  }
  let update = doc.transact().encode_diff_v1(&state_before);
  Ok(RootPageMetadataMutation {
    update,
    matched_entries: targets.len(),
  })
}

/// Replace the collaborative title of the canonical page block.
///
/// This edits only the active page-title `Y.Text` and returns its incremental
/// Yjs-v1 delta. Document body blocks and their identities remain untouched.
#[instrument(skip(document_update, title), fields(document_size = document_update.len()))]
pub fn update_document_title(document_update: &[u8], title: &str) -> Result<Vec<u8>, String> {
  if document_update.is_empty() {
    return Err("update_document_title: document is empty".to_string());
  }
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  let update =
    Update::decode_v1(document_update).map_err(|error| format!("update_document_title: decode failed: {error}"))?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|error| format!("update_document_title: apply failed: {error}"))?;
  let state_before = doc.transact().state_vector();
  let page = {
    let txn = doc.transact();
    blocks.iter(&txn).find_map(|(_, value)| {
      let yrs::Out::YMap(block) = value else {
        return None;
      };
      let flavour = block_string(&block, &txn, "flavour")?;
      (resolve_flavour(&flavour) == "myoxus:page").then_some(block)
    })
  }
  .ok_or_else(|| "update_document_title: canonical page block is missing".to_string())?;

  let mut txn = doc.transact_mut();
  let title_text = match page.get(&txn, "prop:title").or_else(|| page.get(&txn, "title")) {
    Some(yrs::Out::YText(text)) => text,
    _ => page.insert(&mut txn, "prop:title", yrs::TextPrelim::new("")),
  };
  // A native template clone can already contain the requested title after
  // variable projection. Avoiding a byte-identical rewrite retains existing
  // YText attributes (including native inline references) in that case.
  if title_text.get_string(&txn) != title {
    let length = title_text.len(&txn);
    if length > 0 {
      title_text.remove_range(&mut txn, 0, length);
    }
    if !title.is_empty() {
      title_text.insert(&mut txn, 0, title);
    }
  }
  drop(txn);
  let update = doc.transact().encode_diff_v1(&state_before);
  Ok(update)
}

/// Result of removing page entries from a workspace root doc.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootPageRemoval {
  /// Incremental Yjs update containing only the removals.
  pub update: Vec<u8>,
  /// Number of `meta.pages` entries removed. Duplicate entries for the same id
  /// are intentionally removed together to heal stale/phantom root metadata.
  pub removed_entries: usize,
}

/// Incremental cleanup of one retired workspace Tag from compatibility-only
/// root metadata.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RootTagRemoval {
  pub update: Vec<u8>,
  pub removed_options: usize,
  pub cleaned_pages: usize,
}

pub(crate) fn any_option_matches_retired_id(value: &Any, retired_ids: &HashSet<&str>) -> bool {
  let Any::Map(option) = value else {
    return false;
  };
  matches!(option.get("id"), Some(Any::String(id)) if retired_ids.contains(id.as_ref()))
}

pub(crate) fn remove_retired_options_from_any(value: &mut Any, retired_ids: &HashSet<&str>) -> usize {
  let Any::Array(options) = value else {
    return 0;
  };
  let before = options.len();
  let retained = options
    .iter()
    .filter(|option| !any_option_matches_retired_id(option, retired_ids))
    .cloned()
    .collect::<Vec<_>>();
  let removed = before - retained.len();
  if removed > 0 {
    *options = retained.into();
  }
  removed
}

pub(crate) fn remove_retired_page_tags_from_any(value: &mut Any, retired_ids: &HashSet<&str>) -> bool {
  let Any::Array(tags) = value else {
    return false;
  };
  let retained = tags
    .iter()
    .filter(|tag| !matches!(tag, Any::String(id) if retired_ids.contains(id.as_ref())))
    .cloned()
    .collect::<Vec<_>>();
  if retained.len() == tags.len() {
    return false;
  }
  *tags = retained.into();
  true
}

/// Remove retired Tag identifiers from the workspace root compatibility
/// projection (`meta.properties.tags.options` and every `meta.pages[].tags`).
///
/// Both shared Y.Map/Y.Array values and older JSON-like scalar values are
/// handled. The canonical catalog remains SQL-owned; this helper only removes
/// stale compatibility references and deliberately emits no update when the
/// semantic projection is already clean.
#[instrument(skip(root_doc_update, retired_tag_ids), fields(retired_count = retired_tag_ids.len(), root_size = root_doc_update.len()))]
pub fn remove_workspace_tags_from_root_doc(
  root_doc_update: &[u8],
  retired_tag_ids: &[String],
) -> Result<RootTagRemoval, String> {
  if root_doc_update.is_empty() || retired_tag_ids.is_empty() {
    return Ok(RootTagRemoval {
      update: Vec::new(),
      removed_options: 0,
      cleaned_pages: 0,
    });
  }
  let retired_ids = retired_tag_ids.iter().map(String::as_str).collect::<HashSet<_>>();
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  let update = Update::decode_v1(root_doc_update)
    .map_err(|error| format!("remove_workspace_tags_from_root_doc: decode failed: {error}"))?;
  doc
    .transact_mut()
    .apply_update(update)
    .map_err(|error| format!("remove_workspace_tags_from_root_doc: apply failed: {error}"))?;
  let state_before = doc.transact().state_vector();
  let mut removed_options = 0;
  let mut cleaned_pages = 0;

  {
    let mut txn = doc.transact_mut();
    match meta.get(&txn, "properties") {
      Some(yrs::Out::YMap(properties)) => match properties.get(&txn, "tags") {
        Some(yrs::Out::YMap(tags)) => match tags.get(&txn, "options") {
          Some(yrs::Out::YArray(options)) => {
            let indexes = options
              .iter(&txn)
              .enumerate()
              .filter_map(|(index, option)| match option {
                yrs::Out::YMap(option) => {
                  matches!(option.get(&txn, "id"), Some(yrs::Out::Any(Any::String(id))) if retired_ids.contains(id.as_ref()))
                    .then_some(index as u32)
                }
                yrs::Out::Any(option) => any_option_matches_retired_id(&option, &retired_ids).then_some(index as u32),
                _ => None,
              })
              .collect::<Vec<_>>();
            for index in indexes.iter().rev() {
              options.remove(&mut txn, *index);
            }
            removed_options += indexes.len();
          }
          Some(yrs::Out::Any(mut options)) => {
            let removed = remove_retired_options_from_any(&mut options, &retired_ids);
            if removed > 0 {
              tags.insert(&mut txn, "options", options);
              removed_options += removed;
            }
          }
          _ => {}
        },
        Some(yrs::Out::Any(Any::Map(tags))) => {
          let mut tags = tags.as_ref().clone();
          let removed = tags
            .get_mut("options")
            .map(|options| remove_retired_options_from_any(options, &retired_ids))
            .unwrap_or(0);
          if removed > 0 {
            properties.insert(&mut txn, "tags", Any::Map(tags.into()));
            removed_options += removed;
          }
        }
        _ => {}
      },
      Some(yrs::Out::Any(Any::Map(properties))) => {
        let mut properties = properties.as_ref().clone();
        let removed = properties
          .get_mut("tags")
          .and_then(|tags| match tags {
            Any::Map(tags) => Some(tags),
            _ => None,
          })
          .and_then(|tags| Arc::make_mut(tags).get_mut("options"))
          .map(|options| remove_retired_options_from_any(options, &retired_ids))
          .unwrap_or(0);
        if removed > 0 {
          meta.insert(&mut txn, "properties", Any::Map(properties.into()));
          removed_options += removed;
        }
      }
      _ => {}
    }

    if let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") {
      let pages = pages
        .iter(&txn)
        .filter_map(|page| match page {
          yrs::Out::YMap(page) => Some(page),
          _ => None,
        })
        .collect::<Vec<_>>();
      for page in pages {
        match page.get(&txn, "tags") {
          Some(yrs::Out::YArray(tags)) => {
            let indexes = tags
              .iter(&txn)
              .enumerate()
              .filter_map(|(index, tag)| {
                matches!(tag, yrs::Out::Any(Any::String(id)) if retired_ids.contains(id.as_ref()))
                  .then_some(index as u32)
              })
              .collect::<Vec<_>>();
            if !indexes.is_empty() {
              for index in indexes.iter().rev() {
                tags.remove(&mut txn, *index);
              }
              cleaned_pages += 1;
            }
          }
          Some(yrs::Out::Any(mut tags)) => {
            if remove_retired_page_tags_from_any(&mut tags, &retired_ids) {
              page.insert(&mut txn, "tags", tags);
              cleaned_pages += 1;
            }
          }
          _ => {}
        }
      }
    }
  }

  if removed_options == 0 && cleaned_pages == 0 {
    return Ok(RootTagRemoval {
      update: Vec::new(),
      removed_options,
      cleaned_pages,
    });
  }
  let update = doc.transact().encode_diff_v1(&state_before);
  Ok(RootTagRemoval {
    update,
    removed_options,
    cleaned_pages,
  })
}

/// Removes client-visible page ids from the workspace root doc's `meta.pages`.
///
/// The function accepts a merged root-doc update, reconstructs the Yjs document,
/// removes matching page entries by their `id` field and returns an incremental
/// update. It does not manipulate the binary codec directly because delete-set
/// preservation is a Yjs semantic requirement for root-doc array removals.
#[instrument(skip(root_doc_update, page_ids), fields(page_count = page_ids.len(), root_size = root_doc_update.len()))]
pub fn remove_pages_from_root_doc(root_doc_update: &[u8], page_ids: &[String]) -> Result<RootPageRemoval, String> {
  if page_ids.is_empty() || root_doc_update.is_empty() {
    return Ok(RootPageRemoval {
      update: Vec::new(),
      removed_entries: 0,
    });
  }

  let target_ids: std::collections::HashSet<&str> = page_ids.iter().map(String::as_str).collect();
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");

  {
    let mut txn = doc.transact_mut();
    let update =
      Update::decode_v1(root_doc_update).map_err(|e| format!("remove_pages_from_root_doc: decode_v1 failed: {e}"))?;
    txn
      .apply_update(update)
      .map_err(|e| format!("remove_pages_from_root_doc: apply_update failed: {e}"))?;
  }

  let sv_before = {
    let txn = doc.transact();
    txn.state_vector()
  };

  let mut indexes_to_remove = Vec::new();
  {
    let txn = doc.transact();
    let pages = match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(arr)) => arr,
      Some(other) => {
        debug!(?other, "remove_pages_from_root_doc: meta.pages is not a YArray");
        return Ok(RootPageRemoval {
          update: Vec::new(),
          removed_entries: 0,
        });
      }
      None => {
        debug!("remove_pages_from_root_doc: meta.pages missing");
        return Ok(RootPageRemoval {
          update: Vec::new(),
          removed_entries: 0,
        });
      }
    };

    for (idx, item) in pages.iter(&txn).enumerate() {
      let yrs::Out::YMap(page) = item else {
        continue;
      };
      let Some(yrs::Out::Any(yrs::Any::String(id))) = page.get(&txn, "id") else {
        continue;
      };
      if target_ids.contains(id.as_ref()) {
        indexes_to_remove.push(idx as u32);
      }
    }
  }

  if indexes_to_remove.is_empty() {
    return Ok(RootPageRemoval {
      update: Vec::new(),
      removed_entries: 0,
    });
  }

  {
    let mut txn = doc.transact_mut();
    let pages = match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(arr)) => arr,
      _ => return Err("remove_pages_from_root_doc: meta.pages disappeared before removal".to_string()),
    };
    for idx in indexes_to_remove.iter().rev() {
      pages.remove(&mut txn, *idx);
    }
  }

  let txn = doc.transact();
  let diff = txn.encode_diff_v1(&sv_before);
  debug!(
    requested_pages = page_ids.len(),
    removed_entries = indexes_to_remove.len(),
    diff_size = diff.len(),
    "removed pages from root doc"
  );
  Ok(RootPageRemoval {
    update: diff,
    removed_entries: indexes_to_remove.len(),
  })
}

// ── P102-TRASH-03: Root-doc page-trash extraction ────────────────────────────

/// One entry from `meta.pages` in a workspace root doc.
///
/// Produced by [`extract_page_trash_state`]. Used by the server to sync
/// SQL document projections with root CRDT metadata on every root-doc
/// push_update.
#[derive(Debug, Clone)]
pub struct TrashEntry {
  /// The page's doc ID string (UUID or system-doc key) as stored in the YMap.
  pub id: String,
  /// The page title as stored in root `meta.pages`, if present.
  pub title: Option<String>,
  /// `true` when the page's `trash` field in the CRDT is `true`.
  pub is_trashed: bool,
  /// Server-projected read-only `systemDocKind` in `meta.pages`, if present.
  pub system_doc_kind: Option<String>,
  /// `true` when duplicate `meta.pages` entries disagree on `systemDocKind` or
  /// an entry carries a non-string `systemDocKind` value that requires cleanup.
  pub has_system_doc_kind_conflict: bool,
}

/// Portable root-document metadata needed by full-workspace import.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRootMetadata {
  pub workspace_tags: serde_json::Value,
  pub name: Option<String>,
  pub pages: Vec<WorkspaceRootPage>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct WorkspaceRootPage {
  pub tags: serde_json::Value,
  /// Distinguishes an explicitly empty legacy assignment from an absent field.
  pub tags_present: bool,
  pub id: String,
  pub title: Option<String>,
  /// Server-projected read-only `systemDocKind` (`None` for ordinary content docs).
  pub system_doc_kind: Option<String>,
  /// Server-authoritative creation time projected into the client directory.
  pub created_at_ms: Option<i64>,
  /// Last server-authoritative update time projected into the client directory.
  pub updated_at_ms: Option<i64>,
  pub order: usize,
  pub is_trashed: bool,
}

// Label metadata has only a catalog array, option maps and scalar values (or an
// assignment string array). Reject nested payloads before recursive conversion.
pub(crate) fn workspace_label_value(
  value: yrs::Out,
  txn: &yrs::Transaction<'_>,
  depth: usize,
) -> Result<serde_json::Value, String> {
  if depth > 3 {
    return Err("workspace label metadata exceeds its nesting limit".into());
  }
  match value {
    yrs::Out::YArray(values) => values
      .iter(txn)
      .map(|value| workspace_label_value(value, txn, depth + 1))
      .collect::<Result<Vec<_>, _>>()
      .map(serde_json::Value::Array),
    yrs::Out::YMap(values) => values
      .iter(txn)
      .map(|(key, value)| Ok((key.to_string(), workspace_label_value(value, txn, depth + 1)?)))
      .collect::<Result<serde_json::Map<_, _>, String>>()
      .map(serde_json::Value::Object),
    yrs::Out::Any(Any::Array(values)) => values
      .iter()
      .cloned()
      .map(|value| workspace_label_value(yrs::Out::Any(value), txn, depth + 1))
      .collect::<Result<Vec<_>, _>>()
      .map(serde_json::Value::Array),
    yrs::Out::Any(Any::Map(values)) => values
      .iter()
      .map(|(key, value)| {
        Ok((
          key.clone(),
          workspace_label_value(yrs::Out::Any(value.clone()), txn, depth + 1)?,
        ))
      })
      .collect::<Result<serde_json::Map<_, _>, String>>()
      .map(serde_json::Value::Object),
    yrs::Out::Any(value) => Ok(yjs_any_to_json(&value)),
    _ => Err("workspace label metadata has an unsupported value type".into()),
  }
}

pub(crate) fn workspace_label_child(
  value: yrs::Out,
  key: &str,
  txn: &yrs::Transaction<'_>,
) -> Result<Option<yrs::Out>, String> {
  match value {
    yrs::Out::YMap(map) => Ok(map.get(txn, key)),
    yrs::Out::Any(Any::Map(map)) => Ok(map.get(key).cloned().map(yrs::Out::Any)),
    _ => Err("workspace label metadata container must be a map".into()),
  }
}

/// Read workspace name and portable page metadata from a merged root-document
/// update. Trash state is retained because silently dropping those documents
/// would make a full-workspace import lossy. Account and sync metadata remain
/// deliberately excluded.
pub fn extract_workspace_root_metadata(update: &[u8]) -> Result<WorkspaceRootMetadata, String> {
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  if !update.is_empty() {
    let update = Update::decode_v1(update).map_err(|error| format!("workspace root decode failed: {error}"))?;
    doc
      .transact_mut()
      .apply_update(update)
      .map_err(|error| format!("workspace root apply failed: {error}"))?;
  }
  let txn = doc.transact();
  let name = meta.get(&txn, "name").and_then(|value| match value {
    yrs::Out::Any(Any::String(value)) if !value.trim().is_empty() => Some(value.to_string()),
    _ => None,
  });
  let mut pages = Vec::new();
  let page_values = match meta.get(&txn, "pages") {
    Some(yrs::Out::YArray(values)) => values.iter(&txn).collect::<Vec<_>>(),
    Some(yrs::Out::Any(Any::Array(values))) => values.iter().cloned().map(yrs::Out::Any).collect(),
    None => Vec::new(),
    _ => return Err("workspace root pages must be an array".into()),
  };
  for (order, page) in page_values.into_iter().enumerate() {
    let id = workspace_label_child(page.clone(), "id", &txn)?.and_then(|value| match value {
      yrs::Out::Any(Any::String(value)) if !value.trim().is_empty() => Some(value.to_string()),
      _ => None,
    });
    let id = id.ok_or("workspace root page identity is invalid")?;
    let title = workspace_label_child(page.clone(), "title", &txn)?.and_then(|value| match value {
      yrs::Out::Any(Any::String(value)) if !value.trim().is_empty() => Some(value.to_string()),
      _ => None,
    });
    let timestamp = |key| {
      workspace_label_child(page.clone(), key, &txn).map(|value| {
        value.and_then(|value| match value {
          yrs::Out::Any(Any::Number(value)) => value
            .as_f64()
            .filter(|value| value.is_finite())
            .map(|value| value as i64),
          _ => None,
        })
      })
    };
    let created_at_ms = timestamp("createDate")?;
    let updated_at_ms = timestamp("updatedDate")?;
    let system_doc_kind = workspace_label_child(page.clone(), "systemDocKind", &txn)?.and_then(|value| match value {
      yrs::Out::Any(Any::String(value)) if !value.trim().is_empty() => Some(value.to_string()),
      _ => None,
    });
    let tag_value = workspace_label_child(page.clone(), "tags", &txn)?;
    let tags_present = tag_value.is_some();
    let tags = tag_value
      .map(|value| workspace_label_value(value, &txn, 0))
      .transpose()?
      .unwrap_or_else(|| serde_json::json!([]));
    pages.push(WorkspaceRootPage {
      id,
      title,
      system_doc_kind,
      created_at_ms,
      updated_at_ms,
      order,
      tags,
      tags_present,
      is_trashed: matches!(
        workspace_label_child(page, "trash", &txn)?,
        Some(yrs::Out::Any(Any::Bool(true)))
      ),
    });
  }
  let mut options = meta.get(&txn, "properties");
  for key in ["tags", "options"] {
    options = match options {
      Some(value) => workspace_label_child(value, key, &txn)?,
      None => None,
    };
  }
  let workspace_tags = options
    .map(|value| workspace_label_value(value, &txn, 0))
    .transpose()?
    .unwrap_or_else(|| serde_json::json!([]));
  Ok(WorkspaceRootMetadata {
    name,
    pages,
    workspace_tags,
  })
}

pub struct RootLabelReconciliation {
  pub update: Vec<u8>,
  pub catalog_removed: bool,
}

/// Remove only explicitly reconciled page label fields. Unselected fields,
/// including empty arrays, prevent removal of the shared legacy catalog. The
/// caller persists this delta together with its authoritative SQL decisions.
/// Plain JSON values retain their original granularity; no whole-document
/// snapshot replacement or live synchronization policy is introduced here.
pub fn reconcile_workspace_labels_in_root_doc(
  update: &[u8],
  selected: &HashSet<String>,
) -> Result<RootLabelReconciliation, String> {
  let metadata = extract_workspace_root_metadata(update)?;
  let remove_catalog = metadata
    .pages
    .iter()
    .all(|page| !page.tags_present || selected.contains(&page.id));
  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");
  if !update.is_empty() {
    let update = Update::decode_v1(update).map_err(|_| "invalid workspace root update")?;
    doc
      .transact_mut()
      .apply_update(update)
      .map_err(|_| "invalid workspace root state")?;
  }
  let before = doc.transact().state_vector();
  let mut changed = false;
  let mut catalog_removed = false;
  {
    let mut txn = doc.transact_mut();
    match meta.get(&txn, "pages") {
      Some(yrs::Out::YArray(pages)) => {
        for index in 0..pages.len(&txn) {
          match pages.get(&txn, index) {
            Some(yrs::Out::YMap(page)) => {
              if matches!(page.get(&txn, "id"), Some(yrs::Out::Any(Any::String(id))) if selected.contains(id.as_ref()))
              {
                changed |= page.remove(&mut txn, "tags").is_some();
              }
            }
            Some(yrs::Out::Any(Any::Map(page))) => {
              if matches!(page.get("id"), Some(Any::String(id)) if selected.contains(id.as_ref())) {
                let mut page = page.as_ref().clone();
                if page.remove("tags").is_some() {
                  pages.remove(&mut txn, index);
                  pages.insert(&mut txn, index, Any::Map(page.into()));
                  changed = true;
                }
              }
            }
            _ => return Err("invalid workspace root page".into()),
          }
        }
      }
      Some(yrs::Out::Any(Any::Array(pages))) => {
        let mut pages = pages.to_vec();
        for page in &mut pages {
          let Any::Map(page) = page else {
            return Err("invalid workspace root page".into());
          };
          if matches!(page.get("id"), Some(Any::String(id)) if selected.contains(id.as_ref())) {
            changed |= Arc::make_mut(page).remove("tags").is_some();
          }
        }
        if changed {
          meta.insert(&mut txn, "pages", Any::Array(pages.into()));
        }
      }
      None => {}
      _ => return Err("invalid workspace root page list".into()),
    }
    if remove_catalog {
      match meta.get(&txn, "properties") {
        Some(yrs::Out::YMap(properties)) => {
          catalog_removed = properties.remove(&mut txn, "tags").is_some();
        }
        Some(yrs::Out::Any(Any::Map(properties))) => {
          let mut properties = properties.as_ref().clone();
          catalog_removed = properties.remove("tags").is_some();
          if catalog_removed {
            meta.insert(&mut txn, "properties", Any::Map(properties.into()));
          }
        }
        None => {}
        _ => return Err("invalid workspace root properties".into()),
      }
    }
  }
  let update = if changed || catalog_removed {
    doc.transact().encode_diff_v1(&before)
  } else {
    Vec::new()
  };
  Ok(RootLabelReconciliation {
    update,
    catalog_removed,
  })
}

pub(crate) fn extract_page_trash_state_from_doc(doc: &Doc, meta: &yrs::MapRef) -> Vec<TrashEntry> {
  let txn = doc.transact();

  let pages_arr = match meta.get(&txn, "pages") {
    Some(yrs::Out::YArray(arr)) => arr,
    Some(other) => {
      debug!("extract_page_trash_state: meta.pages is not a YArray ({other:?}), returning empty");
      return Vec::new();
    }
    None => {
      debug!("extract_page_trash_state: meta.pages not found, returning empty");
      return Vec::new();
    }
  };

  let mut entries = Vec::new();
  let mut skipped = 0usize;

  for item in pages_arr.iter(&txn) {
    if let yrs::Out::YMap(map) = item {
      // Extract the page ID — skip entries without a valid string id.
      let id = match map.get(&txn, "id") {
        Some(yrs::Out::Any(yrs::Any::String(s))) => s.to_string(),
        _ => {
          skipped += 1;
          continue;
        }
      };
      let title = match map.get(&txn, "title") {
        Some(yrs::Out::Any(yrs::Any::String(s))) => Some(s.to_string()),
        None | Some(yrs::Out::Any(yrs::Any::Undefined)) => None,
        Some(unexpected) => {
          warn!(%id, ?unexpected, "extract_page_trash_state: title field has unexpected type, ignoring");
          None
        }
      };
      // Only a boolean true marks a page as trashed. Accepting string/number
      // lookalikes here would make malformed root metadata silently destructive.
      let is_trashed = match map.get(&txn, "trash") {
        Some(yrs::Out::Any(yrs::Any::Bool(b))) => b,
        None | Some(yrs::Out::Any(yrs::Any::Undefined)) => false,
        Some(unexpected) => {
          warn!(%id, ?unexpected, "extract_page_trash_state: trash field has unexpected type, treating as false");
          false
        }
      };
      let (system_doc_kind, has_system_doc_kind_conflict) = match map.get(&txn, "systemDocKind") {
        Some(yrs::Out::Any(yrs::Any::String(s))) => (Some(s.to_string()), false),
        None | Some(yrs::Out::Any(yrs::Any::Undefined)) => (None, false),
        Some(unexpected) => {
          warn!(
            %id,
            ?unexpected,
            "extract_page_trash_state: systemDocKind field has unexpected type, scheduling reconciliation"
          );
          (None, true)
        }
      };
      trace!(%id, ?title, is_trashed, ?system_doc_kind, "page root metadata entry extracted");
      entries.push(TrashEntry {
        id,
        title,
        is_trashed,
        system_doc_kind,
        has_system_doc_kind_conflict,
      });
    } else {
      skipped += 1;
    }
  }

  // Deduplicate by page_id: any-trash-wins (LRN-20260405-290).
  // CRDT merge can produce two YMap entries for the same page_id when clients
  // with different client IDs each insert the page into the YArray. In that case
  // both entries survive the merge. If one says trash=true and the other doesn't,
  // the page is treated as trashed (conservative — data preservation over visibility).
  let mut seen: std::collections::HashMap<String, usize> = std::collections::HashMap::with_capacity(entries.len());
  let mut deduped: Vec<TrashEntry> = Vec::with_capacity(entries.len());
  let mut duplicate_count = 0usize;

  for entry in entries {
    if let Some(&idx) = seen.get(&entry.id) {
      duplicate_count += 1;
      if entry.is_trashed && !deduped[idx].is_trashed {
        warn!(
          id = %entry.id,
          "extract_page_trash_state: duplicate page_id, upgrading to trashed (any-trash-wins, LRN-20260405-290)"
        );
        deduped[idx].is_trashed = true;
      } else {
        warn!(
          id = %entry.id,
          is_trashed = entry.is_trashed,
          "extract_page_trash_state: duplicate page_id discarded (LRN-20260405-290)"
        );
      }
      if entry.has_system_doc_kind_conflict || deduped[idx].system_doc_kind != entry.system_doc_kind {
        deduped[idx].has_system_doc_kind_conflict = true;
      }
      if entry.title.as_deref().is_some_and(|title| !title.is_empty()) {
        let existing_title = deduped[idx].title.as_deref().unwrap_or("");
        if existing_title != entry.title.as_deref().unwrap_or("") {
          warn!(
            id = %entry.id,
            existing_title,
            incoming_title = entry.title.as_deref().unwrap_or(""),
            "extract_page_trash_state: duplicate page_id title conflict, preferring latest non-empty root title"
          );
        }
        deduped[idx].title = entry.title;
      }
    } else {
      seen.insert(entry.id.clone(), deduped.len());
      deduped.push(entry);
    }
  }

  if duplicate_count > 0 {
    warn!(
      duplicate_count,
      unique_pages = deduped.len(),
      "extract_page_trash_state: root-doc has duplicate page entries — CRDT state is inconsistent"
    );
  }

  debug!(
    entries = deduped.len(),
    skipped,
    duplicate_count,
    trashed = deduped.iter().filter(|e| e.is_trashed).count(),
    "extract_page_trash_state complete"
  );
  deduped
}

/// Extracts page/trash state from root-doc updates applied in storage order.
///
/// This mirrors the state reconstructed by syncing clients and by
/// [`add_pages_to_root_doc`]: optional compacted snapshot first, then pending
/// root updates in sequence. Out-of-band writers such as the seed importer must
/// dedupe against this client-visible state, not against raw strings that may
/// still be present in tombstoned CRDT structs.
#[instrument(skip(updates), fields(update_count = updates.len()))]
pub fn extract_page_trash_state_from_updates(updates: &[Vec<u8>]) -> Result<Vec<TrashEntry>, String> {
  if updates.iter().all(Vec::is_empty) {
    debug!("extract_page_trash_state_from_updates: empty input, returning empty list");
    return Ok(Vec::new());
  }

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");

  for (index, data) in updates.iter().enumerate() {
    if data.is_empty() {
      continue;
    }
    let update = Update::decode_v1(data).map_err(|e| {
      format!(
        "extract_page_trash_state_from_updates: decode_v1 update {} failed: {e}",
        index + 1
      )
    })?;
    {
      let mut txn = doc.transact_mut();
      txn.apply_update(update).map_err(|e| {
        format!(
          "extract_page_trash_state_from_updates: apply_update update {} failed: {e}",
          index + 1
        )
      })?;
    }
  }

  Ok(extract_page_trash_state_from_doc(&doc, &meta))
}

/// Extracts the trash state of all pages from a merged root-doc Yjs binary.
///
/// Reads `rootDoc.getMap('meta').get('pages')` — a `YArray<YMap>` where each
/// entry represents a workspace page. For each entry that has a valid `id`
/// string, one [`TrashEntry`] is returned. Pages without an `id` field are
/// skipped silently (malformed entries).
///
/// **Input contract**: `data` must be a FULLY MERGED Yjs v1 binary — i.e. the
/// merged result of `merge_updates(snapshot + pending_updates)`. Passing a
/// single delta update will produce an incomplete page list. Behavior on
/// partially-merged input: incomplete pages list (some trash state may be
/// missing). No error is returned in that case.
///
/// **Duplicate page IDs**: If `meta.pages` contains two YMap entries with the
/// same `id` (can occur with certain CRDT merge patterns / LRN-20260405-290),
/// duplicates are deduplicated with **any-trash-wins** semantics: if ANY entry
/// for a page_id has `trash = true`, the returned `TrashEntry` has
/// `is_trashed = true`. A `warn!` is emitted for each deduplicated entry.
/// The returned `Vec` always has at most one entry per page_id.
///
/// **`trash` field type safety**: Only `Bool(true)` is treated as trashed.
/// Unexpected types (String, Number, etc.) emit a WARN log and are treated as
/// false (not trashed). This prevents silent data loss if the client serializes
/// the trash flag incorrectly.
///
/// # Arguments
/// * `data` — merged root-doc Yjs v1 binary
///
/// # Returns
/// `Vec<TrashEntry>` — one entry per valid `meta.pages` element. Empty if no
/// `meta.pages` array is found (e.g. freshly created workspace without pages).
///
/// # Errors
/// Returns `Err(String)` if the binary cannot be decoded as a Yjs v1 update.
/// This should only happen if `data` is corrupt or not a Yjs binary at all.
#[instrument(skip(data), fields(data_size = data.len()))]
pub fn extract_page_trash_state(data: &[u8]) -> Result<Vec<TrashEntry>, String> {
  if data.is_empty() {
    debug!("extract_page_trash_state: empty input, returning empty list");
    return Ok(Vec::new());
  }

  let doc = Doc::new();
  // Pre-register the meta map BEFORE applying the update.
  // yrs panics if get_or_insert_* is called while any transaction is open.
  let meta = doc.get_or_insert_map("meta");

  {
    let mut txn = doc.transact_mut();
    let update = Update::decode_v1(data).map_err(|e| format!("extract_page_trash_state: decode_v1 failed: {e}"))?;
    txn
      .apply_update(update)
      .map_err(|e| format!("extract_page_trash_state: apply_update failed: {e}"))?;
  }

  Ok(extract_page_trash_state_from_doc(&doc, &meta))
}

/// Combined read-only projection snapshot extracted in a single decode of the
/// workspace root document (`meta.pages` + `meta.rootOverviewDocId`).
#[derive(Debug, Clone, Default)]
pub struct RootMetadataProjectionState {
  pub pages: Vec<TrashEntry>,
  pub root_overview_doc_id: Option<String>,
  /// `true` when `meta.rootOverviewDocId` exists with a non-string or empty
  /// value so spoofed/corrupted client writes are stripped even when SQL expects `None`.
  pub has_root_overview_doc_id_conflict: bool,
  /// `true` when `meta.docKindProjectionVersion` is already stamped to `1`.
  pub has_doc_kind_projection_version_v1: bool,
}

/// Extract `meta.pages` trash/`systemDocKind` entries together with
/// `meta.rootOverviewDocId` and `meta.docKindProjectionVersion` in a single Yjs decode pass.
#[instrument(skip(data), fields(data_size = data.len()))]
pub fn extract_root_metadata_projection(data: &[u8]) -> Result<RootMetadataProjectionState, String> {
  if data.is_empty() {
    return Ok(RootMetadataProjectionState::default());
  }

  let doc = Doc::new();
  let meta = doc.get_or_insert_map("meta");

  {
    let mut txn = doc.transact_mut();
    let update =
      Update::decode_v1(data).map_err(|e| format!("extract_root_metadata_projection: decode_v1 failed: {e}"))?;
    txn
      .apply_update(update)
      .map_err(|e| format!("extract_root_metadata_projection: apply_update failed: {e}"))?;
  }

  let pages = extract_page_trash_state_from_doc(&doc, &meta);
  let txn = doc.transact();
  let (root_overview_doc_id, has_root_overview_doc_id_conflict) = match meta.get(&txn, "rootOverviewDocId") {
    None => (None, false),
    Some(yrs::Out::Any(Any::String(value))) if !value.is_empty() => (Some(value.to_string()), false),
    Some(_) => (None, true),
  };
  let has_doc_kind_projection_version_v1 = matches!(
    meta.get(&txn, "docKindProjectionVersion"),
    Some(yrs::Out::Any(Any::Number(n))) if n.as_f64() == Some(1.0)
  ) || matches!(
    meta.get(&txn, "docKindProjectionVersion"),
    Some(yrs::Out::Any(Any::BigInt(1)))
  );

  Ok(RootMetadataProjectionState {
    pages,
    root_overview_doc_id,
    has_root_overview_doc_id_conflict,
    has_doc_kind_projection_version_v1,
  })
}
