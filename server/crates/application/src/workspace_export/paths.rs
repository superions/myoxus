// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared workspace export path planning for Obsidian Vault and OKF v0.3
//! bundles.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use myoxus_okf::{OkfPathPlanInput, OkfPathPlanner, slugify};
use uuid::Uuid;

use super::WorkspaceExportError;
use crate::git_sync::export::GitSyncManifestFolder;
use crate::ports::blob::BlobMetadata;
use crate::workspace_path::{PathPlanItem, is_safe_relative_path, plan_workspace_paths};

pub(crate) fn document_source_path(meta: &serde_json::Value) -> Option<String> {
  let path = meta.pointer("/obsidian/sourcePath")?.as_str()?.trim();
  (is_safe_relative_path(path) && path.to_ascii_lowercase().ends_with(".md")).then(|| path.to_string())
}

pub(crate) fn preferred_document_path(
  meta: &serde_json::Value,
  title: &str,
  current_folders: Option<&[String]>,
) -> String {
  let source_path = document_source_path(meta);
  let filename = source_path
    .as_deref()
    .and_then(|path| path.rsplit('/').next())
    .map(str::to_string)
    .unwrap_or_else(|| format!("{}.md", portable_segment(title)));
  match current_folders {
    Some(folders) => {
      let mut segments = folders.iter().map(|name| portable_segment(name)).collect::<Vec<_>>();
      segments.push(filename);
      segments.join("/")
    }
    None => source_path.unwrap_or(filename),
  }
}

pub(crate) fn safe_markdown_path(path: &str, id: Uuid) -> String {
  if is_safe_relative_path(path) && path.to_ascii_lowercase().ends_with(".md") {
    path.to_string()
  } else {
    format!("untitled-{}.md", &id.simple().to_string()[..12])
  }
}

pub(crate) fn strip_office_extension<'a>(title: &'a str, ext: &str) -> &'a str {
  let trimmed = title.trim();
  let suffix = format!(".{ext}");
  if trimmed.len() > suffix.len() && trimmed.to_ascii_lowercase().ends_with(&suffix.to_ascii_lowercase()) {
    &trimmed[..trimmed.len() - suffix.len()]
  } else {
    trimmed
  }
}

pub(crate) fn portable_segment(value: &str) -> String {
  let value = value
    .trim()
    .chars()
    .map(|character| {
      if matches!(character, '/' | '\\') || character.is_control() {
        '-'
      } else {
        character
      }
    })
    .collect::<String>();
  let value = value.trim_matches([' ', '.']);
  if value.is_empty() || matches!(value, "." | "..") {
    "Untitled".to_string()
  } else {
    value.to_string()
  }
}

/// Shared portable asset filename for Markdown directory/vault deliveries.
/// The source key remains opaque; path separators never escape the asset root.
pub fn portable_markdown_asset_path(key: &str, mime: &str) -> String {
  let extension = mime_guess::get_mime_extensions_str(mime)
    .and_then(|extensions| extensions.first().copied())
    .unwrap_or("bin");
  format!("assets/{}.{}", portable_segment(key), extension)
}

pub(crate) fn empty_folder_paths<'a>(
  workspace_id: Uuid,
  folders: &[GitSyncManifestFolder],
  entry_paths: impl Iterator<Item = &'a String>,
) -> Result<Vec<String>, WorkspaceExportError> {
  let entries = entry_paths.map(|path| path.to_lowercase()).collect::<Vec<_>>();
  let candidates = folders
    .iter()
    .filter_map(|folder| {
      let path = folder
        .path
        .iter()
        .map(|segment| portable_segment(segment))
        .collect::<Vec<_>>()
        .join("/");
      if !is_safe_relative_path(&path) {
        return None;
      }
      let prefix = format!("{}/", path.to_lowercase());
      (!entries.iter().any(|entry| entry.starts_with(&prefix))).then(|| PathPlanItem {
        id: Uuid::new_v5(
          &workspace_id,
          format!("organizer-folder:{}", folder.organizer_id).as_bytes(),
        ),
        preferred_path: path,
        existing_path: None,
      })
    })
    .collect::<Vec<_>>();
  let occupied = entries
    .into_iter()
    .map(|path| (path, "archive file".to_string()))
    .collect();
  let mut paths = plan_workspace_paths(&candidates, &occupied, true)?
    .into_iter()
    .map(|planned| planned.path)
    .collect::<Vec<_>>();
  paths.sort_by_key(|path| path.to_lowercase());
  Ok(paths)
}

/// Planned bundle-relative layout for one OKF v0.3 export.
#[derive(Debug, Clone)]
pub struct OkfPlannedLayout {
  /// Maps each in-scope Organizer `folder_id` to its bundle-relative directory
  /// path (`""` for the root folder of a folder-subtree export).
  pub folder_dirs: HashMap<String, String>,
  /// Deterministic depth-first order of non-root subfolder IDs to emit `<dir>/index.md`.
  pub subfolder_order: Vec<String>,
  /// Maps each in-scope content `doc_id` to its bundle-relative `.md` path.
  pub doc_paths: HashMap<Uuid, String>,
  /// Maps each in-scope `TextDocument` `doc_id` to its bundle-relative
  /// `assets/documents/.../<slug>.<ext>` path.
  pub text_doc_paths: HashMap<Uuid, String>,
  /// Maps each referenced `blob_key` to its bundle-relative `assets/...` path.
  pub asset_paths: HashMap<String, String>,
}

/// Input descriptor for one content document entering OKF path planning.
#[derive(Debug, Clone)]
pub struct OkfDocPathInput {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  /// Direct parent Organizer folder ID, if filed inside an in-scope folder.
  pub parent_folder_id: Option<String>,
}

/// Input descriptor for one `TextDocument` emitted under `assets/documents/...`.
#[derive(Debug, Clone)]
pub struct OkfTextDocPathInput {
  pub doc_id: Uuid,
  pub external_id: String,
  pub title: String,
  pub extension: &'static str,
  /// Direct parent Organizer folder ID, if filed inside an in-scope folder.
  pub parent_folder_id: Option<String>,
}

/// Plan collision-free OKF v0.3 paths for folders, concept documents, and
/// referenced assets using [`OkfPathPlanner`].
///
/// Guarantees:
/// - `<dir>/index.md` and `<dir>/log.md` are reserved at every depth.
/// - `assets/` is reserved at bundle root so no top-level folder or document
///   can collide with bundle assets.
/// - For `ExportScope::Folder`, the scope root folder maps to `""` (bundle
///   root) so its overview becomes root `index.md` and descendants sit cleanly
///   at top level.
pub fn plan_okf_bundle_paths(
  scope_root_folder_id: Option<&str>,
  folders: &[GitSyncManifestFolder],
  docs: &[OkfDocPathInput],
  referenced_blob_keys: &BTreeSet<String>,
  blob_metadata: &BTreeMap<String, BlobMetadata>,
) -> Result<OkfPlannedLayout, WorkspaceExportError> {
  // 1. Plan deterministic lowercase folder directory slugs via `OkfPathPlanner`
  //    (automatically reserves root `assets/` and prevents collisions).
  let mut planner = OkfPathPlanner::new();
  let mut folder_dirs: HashMap<String, String> = HashMap::new();
  let mut folder_segments_map: HashMap<String, Vec<String>> = HashMap::new();
  let mut subfolder_order: Vec<String> = Vec::new();

  if let Some(root_id) = scope_root_folder_id {
    folder_dirs.insert(root_id.to_string(), String::new());
    folder_segments_map.insert(root_id.to_string(), Vec::new());
  }

  // Sort folders by path depth ascending, then name/id so parents are always
  // assigned before children and output is completely deterministic.
  let mut ordered_folders: Vec<&GitSyncManifestFolder> = folders.iter().collect();
  ordered_folders.sort_by(|a, b| {
    a.organizer_path
      .len()
      .cmp(&b.organizer_path.len())
      .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
      .then_with(|| a.organizer_id.cmp(&b.organizer_id))
  });

  for folder in ordered_folders {
    if scope_root_folder_id == Some(folder.organizer_id.as_str()) {
      continue;
    }
    let parent_segs = folder
      .parent_organizer_id
      .as_deref()
      .and_then(|parent_id| folder_segments_map.get(parent_id))
      .map(Vec::as_slice)
      .unwrap_or(&[]);
    let allocated = planner.allocate_folder_dir(parent_segs, &folder.name, &folder.organizer_id);
    let dir_path = allocated.join("/");
    folder_segments_map.insert(folder.organizer_id.clone(), allocated);
    folder_dirs.insert(folder.organizer_id.clone(), dir_path);
    subfolder_order.push(folder.organizer_id.clone());
  }

  // 2. Plan concept `.md` paths via `myoxus_okf::OkfPathPlanner` (reserves
  //    `index.md`, `log.md`, and root `assets/` automatically).
  let mut doc_inputs: Vec<(Uuid, OkfPathPlanInput)> = docs
    .iter()
    .map(|doc| {
      let directory_segments: Vec<String> = doc
        .parent_folder_id
        .as_deref()
        .and_then(|fid| folder_segments_map.get(fid))
        .cloned()
        .unwrap_or_default();
      (
        doc.doc_id,
        OkfPathPlanInput {
          stable_id: doc.external_id.clone(),
          title: doc.title.clone(),
          directory_segments,
        },
      )
    })
    .collect();
  doc_inputs.sort_by(|a, b| {
    a.1
      .directory_segments
      .cmp(&b.1.directory_segments)
      .then_with(|| a.1.title.to_lowercase().cmp(&b.1.title.to_lowercase()))
      .then_with(|| a.1.stable_id.cmp(&b.1.stable_id))
  });

  let mut doc_paths = HashMap::with_capacity(doc_inputs.len());
  for (doc_id, input) in doc_inputs {
    let planned = planner
      .allocate_document_path(&input)
      .map_err(|_| WorkspaceExportError::Projection)?;
    doc_paths.insert(doc_id, planned);
  }

  // 3. Plan deterministic lowercase `assets/<slug>.<ext>` paths for referenced blobs.
  let mut used_assets = HashSet::new();
  let mut asset_paths = HashMap::with_capacity(referenced_blob_keys.len());
  for key in referenced_blob_keys {
    let metadata = blob_metadata
      .get(key)
      .ok_or_else(|| WorkspaceExportError::MissingContent(format!("blob {key}")))?;
    let ext = mime_guess::get_mime_extensions_str(&metadata.mime)
      .and_then(|exts| exts.first().copied())
      .unwrap_or("bin");
    let stem = slugify(key);
    let short_id = short_slug_id(&metadata.blob_id.simple().to_string());
    let mut candidate = format!("assets/{stem}.{ext}");
    if !used_assets.insert(candidate.to_ascii_lowercase()) {
      candidate = format!("assets/{stem}--{short_id}.{ext}");
      let mut n = 2usize;
      while !used_assets.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("assets/{stem}--{short_id}-{n}.{ext}");
        n += 1;
      }
    }
    asset_paths.insert(key.clone(), candidate);
  }

  // Sort subfolder order deterministically by planned directory path.
  subfolder_order.sort_by(|a, b| folder_dirs[a].cmp(&folder_dirs[b]));

  Ok(OkfPlannedLayout {
    folder_dirs,
    subfolder_order,
    doc_paths,
    text_doc_paths: HashMap::new(),
    asset_paths,
  })
}

/// Allocate collision-free `assets/documents/<folder>/<slug>.<ext>` paths for
/// native `TextDocument` entries inside an already-planned [`OkfPlannedLayout`].
pub fn plan_okf_text_doc_paths(
  layout: &mut OkfPlannedLayout,
  text_docs: &[OkfTextDocPathInput],
) -> Result<(), WorkspaceExportError> {
  let mut used: HashSet<String> = layout.asset_paths.values().map(|p| p.to_ascii_lowercase()).collect();
  let mut ordered: Vec<&OkfTextDocPathInput> = text_docs.iter().collect();
  ordered.sort_by(|a, b| {
    let dir_a = a
      .parent_folder_id
      .as_deref()
      .and_then(|fid| layout.folder_dirs.get(fid))
      .map(String::as_str)
      .unwrap_or("");
    let dir_b = b
      .parent_folder_id
      .as_deref()
      .and_then(|fid| layout.folder_dirs.get(fid))
      .map(String::as_str)
      .unwrap_or("");
    dir_a
      .cmp(dir_b)
      .then_with(|| a.title.to_lowercase().cmp(&b.title.to_lowercase()))
      .then_with(|| a.external_id.cmp(&b.external_id))
  });
  for doc in ordered {
    let folder_dir = doc
      .parent_folder_id
      .as_deref()
      .and_then(|fid| layout.folder_dirs.get(fid))
      .map(String::as_str)
      .unwrap_or("");
    let ext = match doc.extension {
      "docx" | "docm" | "dotx" | "dotm" => doc.extension,
      _ => "docx",
    };
    let stem = slugify(strip_office_extension(&doc.title, ext));
    let prefix = if folder_dir.is_empty() {
      "assets/documents".to_string()
    } else {
      format!("assets/documents/{folder_dir}")
    };
    let mut candidate = format!("{prefix}/{stem}.{ext}");
    if !used.insert(candidate.to_ascii_lowercase()) {
      let short_id = short_slug_id(&doc.doc_id.simple().to_string());
      candidate = format!("{prefix}/{stem}--{short_id}.{ext}");
      let mut n = 2usize;
      while !used.insert(candidate.to_ascii_lowercase()) {
        candidate = format!("{prefix}/{stem}--{short_id}-{n}.{ext}");
        n += 1;
      }
    }
    if !is_safe_relative_path(&candidate) {
      return Err(WorkspaceExportError::Projection);
    }
    layout.text_doc_paths.insert(doc.doc_id, candidate);
  }
  Ok(())
}

fn short_slug_id(raw: &str) -> String {
  let clean: String = raw
    .chars()
    .filter(|c| c.is_ascii_alphanumeric())
    .map(|c| c.to_ascii_lowercase())
    .take(8)
    .collect();
  if clean.is_empty() { "id".to_string() } else { clean }
}

#[cfg(test)]
mod tests {
  use super::*;
  use crate::ports::blob::BlobStatus;

  #[test]
  fn okf_path_planner_reserves_assets_index_log_and_flattens_folder_subtree() {
    let folders = vec![
      GitSyncManifestFolder {
        organizer_id: "f-root".into(),
        parent_organizer_id: None,
        name: "Engineering".into(),
        organizer_path: vec!["f-root".into()],
        path: vec!["Engineering".into()],
        repo_dir: None,
        overview: None,
      },
      GitSyncManifestFolder {
        organizer_id: "f-assets".into(),
        parent_organizer_id: Some("f-root".into()),
        name: "Assets".into(),
        organizer_path: vec!["f-root".into(), "f-assets".into()],
        path: vec!["Engineering".into(), "Assets".into()],
        repo_dir: None,
        overview: None,
      },
    ];
    let d1 = Uuid::new_v4();
    let d2 = Uuid::new_v4();
    let docs = vec![
      OkfDocPathInput {
        doc_id: d1,
        external_id: "doc-idx".into(),
        title: "Index".into(),
        parent_folder_id: Some("f-root".into()),
      },
      OkfDocPathInput {
        doc_id: d2,
        external_id: "doc-log".into(),
        title: "Log".into(),
        parent_folder_id: Some("f-assets".into()),
      },
    ];
    let blob_id = Uuid::new_v4();
    let blobs = BTreeMap::from([(
      "img-1".to_string(),
      BlobMetadata {
        blob_id,
        workspace_id: Uuid::nil(),
        key: "img-1".into(),
        size: 16,
        mime: "image/png".into(),
        checksum: None,
        status: BlobStatus::Completed,
        upload_id: None,
        created_at: chrono::Utc::now(),
        updated_at: chrono::Utc::now(),
        deleted_at: None,
      },
    )]);
    let referenced = BTreeSet::from(["img-1".to_string()]);

    let layout = plan_okf_bundle_paths(Some("f-root"), &folders, &docs, &referenced, &blobs).expect("plan");
    assert_eq!(layout.folder_dirs["f-root"], "");
    // Top-level folder named "Assets" must collide-suffix away from reserved `assets/`.
    assert!(layout.folder_dirs["f-assets"].starts_with("assets--"));
    assert_ne!(layout.doc_paths[&d1], "index.md", "index.md must be reserved");
    assert!(
      !layout.doc_paths[&d2].ends_with("/log.md"),
      "log.md must be reserved inside subfolders too"
    );
    assert_eq!(layout.asset_paths["img-1"], "assets/img-1.png");
  }
}
