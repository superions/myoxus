// SPDX-License-Identifier: AGPL-3.0-or-later
//! Single-pass Git working-tree scanning, MIME detection/policy evaluation,
//! pure classification partitioning, and bounded scrubbed diagnostics.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::Path;

use sha2::{Digest, Sha256};
use tracing::{info, instrument, trace, warn};
use uuid::Uuid;

use myoxus_application::git_sync::classification::{self, ClassifiedWorkingTreeItem, NonMarkdownCandidate};
use myoxus_application::git_sync::export::{GitSyncManifest, GitSyncWriterScope, is_git_sync_control_path};
use myoxus_application::git_sync::format_codec::push_bounded_diagnostic;
use myoxus_application::mime_policy::{self, MimeDetectionResult, MimePolicyConfig, MimePolicyDecision};
use myoxus_domain::git_sync::{
  GitSyncBinding, GitSyncFileBinding, GitSyncFileDiagnostic, GitSyncFileDiagnosticKind, GitSyncSourceFormat,
  OfficeSyncMode, RepoPath, StandaloneFileMode,
};

/// Maximum recursion depth for working-tree scanning (MED-04).
const MAX_SCAN_DEPTH: u32 = 20;

/// Hard limit on file size to prevent OOM from large files in git repos (100 MB).
pub const MAX_FILE_SIZE_BYTES: u64 = 100 * 1024 * 1024;

/// A non-markdown file loaded from the git working tree for `FilePipeline`.
#[derive(Debug, Clone)]
pub struct LoadedFileItem {
  pub repo_path: String,
  pub content_hash: String,
  pub bytes: Vec<u8>,
  pub mime_result: MimeDetectionResult,
  pub policy_decision: MimePolicyDecision,
}

/// A standalone non-markdown working-tree file classified as a document binding
/// (`docx`, `odt`, `pptx`, or `binary_document`).
#[derive(Debug, Clone)]
pub struct LoadedGitDocument {
  pub repo_path: String,
  pub source_format: GitSyncSourceFormat,
  pub content_hash: String,
  pub bytes: Vec<u8>,
  pub mime_result: MimeDetectionResult,
  pub policy_decision: MimePolicyDecision,
  /// Legacy active `git_sync_file_bindings.id` promoted to this document binding.
  pub supersedes_file_binding_id: Option<Uuid>,
}

/// Internal result of scanning non-markdown file objects in the working tree.
#[derive(Debug)]
struct FileLoadResult {
  pub items: Vec<LoadedFileItem>,
  /// Non-Markdown paths present in the worktree that were skipped due to
  /// size limits, unreadable metadata/bytes, or strict MIME policy denial.
  pub quarantined_paths: HashSet<String>,
  pub denied_count: usize,
  pub warned_count: usize,
  pub total_scanned: usize,
  pub diagnostics: Vec<GitSyncFileDiagnostic>,
}

/// Typed input for the single-pass working-tree scanner.
pub struct GitWorkingTreeScanInput<'a> {
  pub repo_dir: &'a Path,
  pub root_path: &'a str,
  pub previous_manifest: Option<&'a GitSyncManifest>,
  pub workspace_id: Uuid,
  pub document_bindings: &'a [GitSyncBinding],
  pub file_bindings: &'a [GitSyncFileBinding],
  pub mime_policy_config: &'a MimePolicyConfig,
  pub effective_office_sync_mode: OfficeSyncMode,
  pub effective_standalone_file_mode: StandaloneFileMode,
  pub scope: &'a GitSyncWriterScope,
}

/// Complete single-pass Git working-tree scan partitioned by owner.
#[derive(Debug)]
pub struct GitWorkingTreeScan {
  /// Ordinary `.md` documents (excluding Myoxus-owned overview READMEs).
  pub markdown_files: Vec<(String, String)>,
  /// Standalone `.docx`, `.odt`, `.pptx`, and `binary_document` items.
  pub non_markdown_documents: Vec<LoadedGitDocument>,
  /// Referenced assets (`<root_path>/assets/**` + `.md`-referenced paths) and
  /// raw standalone files routed to `FilePipeline`.
  pub file_items: Vec<LoadedFileItem>,
  /// Legacy active file bindings promoted to document bindings (`repo_path -> id`).
  pub superseded_file_bindings: BTreeMap<String, Uuid>,
  /// Every regular file observed under `root_path` excluding owned overviews
  /// and control files (including denied files).
  pub observed_paths: BTreeSet<String>,
  /// Complete unfiltered regular-file inventory observed under `root_path` in
  /// the single pass (including owned overviews and control files), reused by
  /// asset admission and overview publication without re-walking disk.
  pub all_worktree_paths: BTreeSet<String>,
  /// Non-Markdown paths observed on disk that were quarantined at scan time
  /// (size limit, unreadable, strict MIME denial, or Office ZIP preflight
  /// rejection) and must NEVER trigger `DeleteInMyoxus` or `DeleteFromMyoxus`.
  pub quarantined_git_paths: HashSet<String>,
  pub denied_count: usize,
  pub warned_count: usize,
  pub total_non_md_scanned: usize,
  /// Bounded (<= 200), scrubbed per-file diagnostics.
  pub diagnostics: Vec<GitSyncFileDiagnostic>,
}

struct RawWorktreeWalk {
  markdown_files: Vec<(String, String)>,
  non_md_paths: Vec<String>,
  observed_paths: BTreeSet<String>,
  quarantined_md_paths: HashSet<String>,
  md_denied_count: usize,
  md_diagnostics: Vec<GitSyncFileDiagnostic>,
}

/// Scan the Git working tree once under `root_path`, run MIME detection and
/// policy evaluation once per non-Markdown file, and partition every path via
/// [`classification::classify_working_tree`].
#[instrument(skip_all)]
pub async fn scan_git_working_tree(input: GitWorkingTreeScanInput<'_>) -> Result<GitWorkingTreeScan, String> {
  let GitWorkingTreeScanInput {
    repo_dir,
    root_path,
    previous_manifest,
    workspace_id,
    document_bindings,
    file_bindings,
    mime_policy_config,
    effective_office_sync_mode,
    effective_standalone_file_mode,
    scope,
  } = input;

  let repo_dir_owned = repo_dir.to_path_buf();
  let root_owned = root_path.to_string();
  let scope_owned = scope.clone();

  let walk =
    tokio::task::spawn_blocking(move || walk_working_tree_single_pass(&repo_dir_owned, &root_owned, &scope_owned))
      .await
      .map_err(|error| format!("join single-pass working tree scan: {error}"))??;

  let ordinary_paths: Vec<String> = document_bindings
    .iter()
    .map(|binding| binding.repo_path.clone())
    .chain(
      file_bindings
        .iter()
        .filter(|binding| !binding.tombstoned)
        .map(|binding| binding.repo_path.clone()),
    )
    .collect();

  let owned_manifest = previous_manifest
    .map(|previous| scope.owned_manifest(previous))
    .transpose()
    .map_err(|error| error.to_string())?;
  let owned_ordinary_paths = ordinary_paths
    .iter()
    .filter_map(|path| match scope.excludes(path) {
      Ok(false) => Some(Ok(path.as_str())),
      Ok(true) => None,
      Err(error) => Some(Err(error.to_string())),
    })
    .collect::<Result<Vec<_>, _>>()?;
  let owned_overviews = myoxus_application::git_sync::overview::classify_git_overview_paths(
    workspace_id,
    owned_manifest.as_ref(),
    owned_ordinary_paths,
    walk
      .markdown_files
      .iter()
      .map(|(path, content)| (path.as_str(), content.as_bytes())),
  )?;

  let all_worktree_paths = walk.observed_paths.clone();
  let mut observed_paths = walk.observed_paths;
  observed_paths.retain(|path| !owned_overviews.contains(path) && !is_git_sync_control_path(path));

  let markdown_files = validate_file_paths(
    walk
      .markdown_files
      .into_iter()
      .filter(|(path, _)| !owned_overviews.contains(path))
      .collect(),
  );
  let referenced_markdown_assets = classification::collect_referenced_markdown_asset_paths(&markdown_files);

  let non_md_paths: Vec<String> = walk
    .non_md_paths
    .into_iter()
    .filter(|path| {
      if is_git_sync_control_path(path) {
        return false;
      }
      match RepoPath::new(path.as_str()) {
        Ok(_) => true,
        Err(reason) => {
          warn!(
            path = path.as_str(),
            reason, "skipping non-md file with invalid repo path"
          );
          false
        }
      }
    })
    .collect();

  let evaluated = evaluate_non_md_files(repo_dir, &non_md_paths, mime_policy_config).await?;
  let mut denied_count = evaluated.denied_count + walk.md_denied_count;
  let warned_count = evaluated.warned_count;
  let total_non_md_scanned = evaluated.total_scanned;
  let mut diagnostics = walk.md_diagnostics;
  myoxus_application::git_sync::format_codec::extend_bounded_diagnostics(&mut diagnostics, evaluated.diagnostics);
  let mut quarantined_git_paths = evaluated.quarantined_paths;
  quarantined_git_paths.extend(walk.quarantined_md_paths);

  let md_paths: Vec<String> = markdown_files.iter().map(|(path, _)| path.clone()).collect();
  let candidates: Vec<NonMarkdownCandidate<'_>> = evaluated
    .items
    .iter()
    .map(|item| NonMarkdownCandidate {
      repo_path: item.repo_path.as_str(),
      effective_mime: item.mime_result.effective_mime.as_str(),
      content_hash: item.content_hash.as_str(),
      bytes: item.bytes.as_slice(),
    })
    .collect();

  let classified = classification::classify_working_tree(
    root_path,
    &md_paths,
    &candidates,
    &referenced_markdown_assets,
    document_bindings,
    file_bindings,
    effective_office_sync_mode,
    effective_standalone_file_mode,
  )?;

  for (path, rejection) in &classified.preflight_rejections {
    denied_count += 1;
    quarantined_git_paths.insert(path.clone());
    let kind = if rejection.size_limit_exceeded {
      GitSyncFileDiagnosticKind::SizeLimitExceeded
    } else {
      GitSyncFileDiagnosticKind::ConversionFailed
    };
    push_bounded_diagnostic(&mut diagnostics, path.clone(), kind, None, &rejection.message);
  }

  let mut items_by_path: HashMap<String, LoadedFileItem> = evaluated
    .items
    .into_iter()
    .map(|item| (item.repo_path.clone(), item))
    .collect();

  let mut file_items = Vec::new();
  let mut non_markdown_documents = Vec::new();
  for (path, kind) in &classified.items {
    let Some(item) = items_by_path.remove(path) else {
      continue;
    };
    match kind {
      ClassifiedWorkingTreeItem::MarkdownDocument => {}
      ClassifiedWorkingTreeItem::ReferencedAsset | ClassifiedWorkingTreeItem::FilePipeline => {
        file_items.push(item);
      }
      ClassifiedWorkingTreeItem::OfficeDocument(office_format) => {
        non_markdown_documents.push(LoadedGitDocument {
          supersedes_file_binding_id: classified.superseded_file_bindings.get(path).copied(),
          repo_path: item.repo_path,
          source_format: office_format.as_source_format(),
          content_hash: item.content_hash,
          bytes: item.bytes,
          mime_result: item.mime_result,
          policy_decision: item.policy_decision,
        });
      }
      ClassifiedWorkingTreeItem::BinaryDocument => {
        non_markdown_documents.push(LoadedGitDocument {
          supersedes_file_binding_id: classified.superseded_file_bindings.get(path).copied(),
          repo_path: item.repo_path,
          source_format: GitSyncSourceFormat::BinaryDocument,
          content_hash: item.content_hash,
          bytes: item.bytes,
          mime_result: item.mime_result,
          policy_decision: item.policy_decision,
        });
      }
    }
  }

  info!(
    markdown_files = markdown_files.len(),
    non_markdown_documents = non_markdown_documents.len(),
    file_items = file_items.len(),
    superseded_file_bindings = classified.superseded_file_bindings.len(),
    denied = denied_count,
    warned = warned_count,
    diagnostics = diagnostics.len(),
    "single-pass git working tree scan complete"
  );

  Ok(GitWorkingTreeScan {
    markdown_files,
    non_markdown_documents,
    file_items,
    superseded_file_bindings: classified.superseded_file_bindings,
    observed_paths,
    all_worktree_paths,
    quarantined_git_paths,
    denied_count,
    warned_count,
    total_non_md_scanned,
    diagnostics,
  })
}

/// Extend the single-pass `all_worktree_paths` inventory with any previously
/// tracked manifest overview paths outside `root_path` (e.g. repo-root
/// `README.md`), verifying none of them is a symlink without re-walking the
/// managed `root_path` subtree.
pub async fn extend_observed_with_previous_overviews(
  repo_dir: &Path,
  observed: &BTreeSet<String>,
  previous: Option<&GitSyncManifest>,
  scope: &GitSyncWriterScope,
) -> Result<BTreeSet<String>, String> {
  let mut paths = observed.clone();
  let extra_overviews: Vec<String> = previous
    .into_iter()
    .flat_map(|manifest| {
      manifest
        .overview
        .iter()
        .chain(manifest.folders.iter().filter_map(|folder| folder.overview.as_ref()))
    })
    .map(|output| output.repo_path.clone())
    .filter(|path| !paths.contains(path))
    .collect();
  if extra_overviews.is_empty() {
    return Ok(paths);
  }
  let repo_dir = repo_dir.to_path_buf();
  let scope = scope.clone();
  let extra_present = tokio::task::spawn_blocking(move || {
    let mut found = Vec::new();
    for path in extra_overviews {
      if scope.excludes(&path).map_err(|error| error.to_string())? {
        continue;
      }
      let candidate = repo_dir.join(&path);
      if candidate.is_symlink() {
        return Err("previous overview path is now a symlink".into());
      }
      if candidate.is_file() {
        found.push(path);
      }
    }
    Ok::<_, String>(found)
  })
  .await
  .map_err(|error| error.to_string())??;
  paths.extend(extra_present);
  Ok(paths)
}

fn verify_managed_root_inside_repo(repo_dir: &Path, scan_dir: &Path) -> Result<(), String> {
  if scan_dir.is_symlink()
    || !scan_dir
      .canonicalize()
      .map_err(|error| error.to_string())?
      .starts_with(repo_dir.canonicalize().map_err(|error| error.to_string())?)
  {
    return Err("Git managed root must remain inside the captured repository".into());
  }
  Ok(())
}

fn walk_working_tree_single_pass(
  repo_dir: &Path,
  root_path: &str,
  scope: &GitSyncWriterScope,
) -> Result<RawWorktreeWalk, String> {
  let scan_dir = repo_dir.join(root_path);
  let mut out = RawWorktreeWalk {
    markdown_files: Vec::new(),
    non_md_paths: Vec::new(),
    observed_paths: BTreeSet::new(),
    quarantined_md_paths: HashSet::new(),
    md_denied_count: 0,
    md_diagnostics: Vec::new(),
  };
  if !scan_dir.try_exists().map_err(|error| error.to_string())? {
    return Ok(out);
  }
  verify_managed_root_inside_repo(repo_dir, &scan_dir)?;
  let prefix = root_path.trim_end_matches('/');
  walk_dir_recursive(&scan_dir, prefix, 0, scope, &mut out)?;
  out.markdown_files.sort_by(|a, b| a.0.cmp(&b.0));
  out.non_md_paths.sort();
  Ok(out)
}

fn walk_dir_recursive(
  dir: &Path,
  prefix: &str,
  depth: u32,
  scope: &GitSyncWriterScope,
  out: &mut RawWorktreeWalk,
) -> Result<(), String> {
  if depth > MAX_SCAN_DEPTH {
    warn!(dir = %dir.display(), depth, "working tree scan: skipping directory beyond max recursion depth");
    return Ok(());
  }

  let entries = std::fs::read_dir(dir).map_err(|e| format!("read dir failed: {e}"))?;
  for entry in entries {
    let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
    let path = entry.path();
    let file_type = entry.file_type().map_err(|e| format!("entry file_type error: {e}"))?;

    if file_type.is_symlink() {
      trace!(path = %path.display(), "skipping symlink in working-tree scan");
      continue;
    }

    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
      continue;
    };
    if name.starts_with('.') {
      continue;
    }

    let rel_path = if prefix.is_empty() {
      name.to_string()
    } else {
      format!("{prefix}/{name}")
    };

    if scope.excludes(&rel_path).map_err(|error| error.to_string())? {
      continue;
    }

    if file_type.is_dir() {
      walk_dir_recursive(&path, &rel_path, depth + 1, scope, out)?;
    } else if file_type.is_file() {
      out.observed_paths.insert(rel_path.clone());
      let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
      if ext.eq_ignore_ascii_case("md") {
        let size = match entry.metadata() {
          Ok(meta) => meta.len(),
          Err(e) => {
            warn!(path = %rel_path, error = %e, "skipping unreadable markdown file in working-tree scan");
            out.md_denied_count += 1;
            out.quarantined_md_paths.insert(rel_path.clone());
            push_bounded_diagnostic(
              &mut out.md_diagnostics,
              rel_path,
              GitSyncFileDiagnosticKind::ConversionFailed,
              Some("text/markdown".to_string()),
              "Markdown file metadata could not be read from working tree",
            );
            continue;
          }
        };
        if size > MAX_FILE_SIZE_BYTES {
          warn!(
            path = %rel_path,
            size,
            limit = MAX_FILE_SIZE_BYTES,
            "skipping oversized markdown file in working-tree scan"
          );
          out.md_denied_count += 1;
          out.quarantined_md_paths.insert(rel_path.clone());
          push_bounded_diagnostic(
            &mut out.md_diagnostics,
            rel_path,
            GitSyncFileDiagnosticKind::SizeLimitExceeded,
            Some("text/markdown".to_string()),
            format!("File exceeds maximum size limit ({MAX_FILE_SIZE_BYTES} bytes)"),
          );
        } else {
          match std::fs::read_to_string(&path) {
            Ok(content) => out.markdown_files.push((rel_path, content)),
            Err(e) => {
              warn!(
                path = %rel_path,
                error = %e,
                "quarantining unreadable or non-UTF-8 markdown file in working-tree scan"
              );
              let reason = if e.kind() == std::io::ErrorKind::InvalidData {
                "Markdown file is not valid UTF-8"
              } else {
                "Markdown file could not be read from working tree"
              };
              out.md_denied_count += 1;
              out.quarantined_md_paths.insert(rel_path.clone());
              push_bounded_diagnostic(
                &mut out.md_diagnostics,
                rel_path,
                GitSyncFileDiagnosticKind::ConversionFailed,
                Some("text/markdown".to_string()),
                reason,
              );
            }
          }
        }
      } else {
        out.non_md_paths.push(rel_path);
      }
    }
  }
  Ok(())
}

fn validate_file_paths(files: Vec<(String, String)>) -> Vec<(String, String)> {
  let before = files.len();
  let valid: Vec<(String, String)> = files
    .into_iter()
    .filter(|(path, _)| {
      if is_git_sync_control_path(path) {
        return false;
      }
      match RepoPath::new(path.as_str()) {
        Ok(_) => true,
        Err(reason) => {
          warn!(path, reason, "skipping file with invalid repo path");
          false
        }
      }
    })
    .collect();
  let skipped = before - valid.len();
  if skipped > 0 {
    warn!(skipped, "files skipped due to invalid repo paths");
  }
  valid
}

#[cfg(test)]
fn scan_non_md_files_recursive(dir: &Path, prefix: &str) -> Result<Vec<String>, String> {
  scan_scoped_file_paths(dir, prefix, &GitSyncWriterScope::new(Vec::new()), false)
}

#[cfg(test)]
fn scan_scoped_file_paths(
  dir: &Path,
  prefix: &str,
  scope: &GitSyncWriterScope,
  include_markdown: bool,
) -> Result<Vec<String>, String> {
  let mut paths = Vec::new();
  let prefix = prefix.trim_end_matches('/');
  scan_scoped_dir(dir, prefix, &mut paths, 0, scope, include_markdown)?;
  Ok(paths)
}

#[cfg(test)]
fn scan_scoped_dir(
  dir: &Path,
  prefix: &str,
  paths: &mut Vec<String>,
  depth: u32,
  scope: &GitSyncWriterScope,
  include_markdown: bool,
) -> Result<(), String> {
  if depth > MAX_SCAN_DEPTH {
    warn!(dir = %dir.display(), depth, "scan_scoped_dir: skipping directory beyond max recursion depth");
    return Ok(());
  }

  let entries = std::fs::read_dir(dir).map_err(|e| format!("read dir failed: {e}"))?;
  for entry in entries {
    let entry = entry.map_err(|e| format!("dir entry error: {e}"))?;
    let path = entry.path();
    let file_type = entry.file_type().map_err(|e| format!("entry file_type error: {e}"))?;
    if file_type.is_symlink() {
      trace!(path = %path.display(), "skipping symlink in path-only scan");
      continue;
    }
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
      continue;
    };
    if name.starts_with('.') {
      continue;
    }
    let rel_path = if prefix.is_empty() {
      name.to_string()
    } else {
      format!("{prefix}/{name}")
    };
    if scope.excludes(&rel_path).map_err(|error| error.to_string())? {
      continue;
    }
    if file_type.is_dir() {
      scan_scoped_dir(&path, &rel_path, paths, depth + 1, scope, include_markdown)?;
    } else if file_type.is_file() {
      if !include_markdown {
        let ext = path.extension().and_then(|e| e.to_str()).unwrap_or("");
        if ext.eq_ignore_ascii_case("md") {
          continue;
        }
      }
      paths.push(rel_path);
    }
  }
  Ok(())
}

/// Read file bytes, run MIME detection + policy ONCE per non-Markdown file,
/// and collect accurate `denied_count`, `warned_count`, and bounded scrubbed
/// diagnostics.
async fn evaluate_non_md_files(
  repo_dir: &Path,
  paths: &[String],
  mime_policy_config: &MimePolicyConfig,
) -> Result<FileLoadResult, String> {
  let total_scanned = paths.len();
  let mut items = Vec::with_capacity(paths.len());
  let mut quarantined_paths = HashSet::new();
  let mut denied_count: usize = 0;
  let mut warned_count: usize = 0;
  let mut diagnostics: Vec<GitSyncFileDiagnostic> = Vec::new();

  for rel_path in paths {
    let full_path = repo_dir.join(rel_path);

    match tokio::fs::metadata(&full_path).await {
      Ok(meta) if meta.len() > MAX_FILE_SIZE_BYTES => {
        warn!(
          path = %rel_path,
          size_bytes = meta.len(),
          max_bytes = MAX_FILE_SIZE_BYTES,
          "skipping file exceeding size limit"
        );
        denied_count += 1;
        quarantined_paths.insert(rel_path.clone());
        push_bounded_diagnostic(
          &mut diagnostics,
          rel_path.clone(),
          GitSyncFileDiagnosticKind::SizeLimitExceeded,
          None,
          format!(
            "file size {} bytes exceeds limit of {} bytes",
            meta.len(),
            MAX_FILE_SIZE_BYTES
          ),
        );
        continue;
      }
      Err(e) => {
        warn!(path = %rel_path, error = %e, "non-md file metadata not readable, quarantining");
        denied_count += 1;
        quarantined_paths.insert(rel_path.clone());
        push_bounded_diagnostic(
          &mut diagnostics,
          rel_path.clone(),
          GitSyncFileDiagnosticKind::ConversionFailed,
          None,
          "File metadata could not be read from working tree",
        );
        continue;
      }
      _ => {}
    }

    let bytes = match tokio::fs::read(&full_path).await {
      Ok(b) => b,
      Err(e) => {
        warn!(path = %rel_path, error = %e, "non-md file not readable, quarantining");
        denied_count += 1;
        quarantined_paths.insert(rel_path.clone());
        push_bounded_diagnostic(
          &mut diagnostics,
          rel_path.clone(),
          GitSyncFileDiagnosticKind::ConversionFailed,
          None,
          "File could not be read from working tree",
        );
        continue;
      }
    };

    if std::str::from_utf8(&bytes).is_ok_and(myoxus_application::git_sync::overview::is_git_overview_marked) {
      return Err(format!(
        "unknown read-only overview `{rel_path}` cannot be imported as a file object"
      ));
    }

    let file_name = Path::new(rel_path)
      .file_name()
      .and_then(|n| n.to_str())
      .unwrap_or(rel_path);

    let mime_result = mime_policy::detect_mime(&bytes, file_name, "");
    let policy_decision = mime_policy::evaluate_policy(&mime_result, mime_policy_config);

    trace!(
      path = %rel_path,
      effective_mime = %mime_result.effective_mime,
      confidence = %mime_result.confidence,
      decision = ?policy_decision,
      "classified non-md file MIME policy"
    );

    match &policy_decision {
      MimePolicyDecision::Deny { reason } => {
        warn!(
          path = %rel_path,
          effective_mime = %mime_result.effective_mime,
          reason = %reason,
          "file denied by MIME policy, skipping"
        );
        denied_count += 1;
        quarantined_paths.insert(rel_path.clone());
        push_bounded_diagnostic(
          &mut diagnostics,
          rel_path.clone(),
          GitSyncFileDiagnosticKind::MimeDenied,
          Some(mime_result.effective_mime.clone()),
          reason,
        );
        continue;
      }
      MimePolicyDecision::Warn { reason } => {
        warn!(
          path = %rel_path,
          effective_mime = %mime_result.effective_mime,
          reason = %reason,
          "file allowed with MIME policy warning"
        );
        warned_count += 1;
        push_bounded_diagnostic(
          &mut diagnostics,
          rel_path.clone(),
          GitSyncFileDiagnosticKind::MimeWarned,
          Some(mime_result.effective_mime.clone()),
          reason,
        );
      }
      MimePolicyDecision::Allow => {}
    }

    let mut hasher = Sha256::new();
    hasher.update(&bytes);
    let content_hash = hex::encode(hasher.finalize());

    items.push(LoadedFileItem {
      repo_path: rel_path.clone(),
      content_hash,
      bytes,
      mime_result,
      policy_decision,
    });
  }

  info!(
    total_scanned,
    accepted = items.len(),
    denied = denied_count,
    warned = warned_count,
    diagnostics = diagnostics.len(),
    "file object MIME evaluation complete"
  );

  Ok(FileLoadResult {
    items,
    quarantined_paths,
    denied_count,
    warned_count,
    total_scanned,
    diagnostics,
  })
}

#[cfg(test)]
mod tests {
  use super::*;
  use myoxus_application::mime_policy::MimeValidationMode;

  #[test]
  fn non_md_scan_normalizes_trailing_prefix_slash() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("content");
    std::fs::create_dir_all(root.join("assets")).expect("create assets dir");
    std::fs::write(root.join("assets/check.png"), b"png").expect("write file");

    let paths = scan_non_md_files_recursive(&root, "content/").expect("scan non-md files");

    assert_eq!(paths, vec!["content/assets/check.png"]);
  }

  #[tokio::test]
  async fn single_pass_scan_reports_strict_denied_and_warn_diagnostics_accurately() {
    let dir = tempfile::tempdir().expect("tempdir");
    let root = dir.path().join("content");
    std::fs::create_dir_all(root.join("assets")).expect("create assets dir");
    std::fs::write(root.join("note.md"), b"# Hello\n\n![ok](assets/ok.png)\n").expect("write md");
    std::fs::write(root.join("assets/ok.png"), b"\x89PNG\r\n\x1a\npng-data").expect("write png");
    std::fs::write(root.join("blocked.exe"), b"MZ\x90\x00exe-payload").expect("write exe");

    let scope = GitSyncWriterScope::new(Vec::new());
    let strict_cfg = MimePolicyConfig {
      allowlist: vec!["image/png".to_string()],
      blocklist: vec![],
      mode: MimeValidationMode::Strict,
    };
    let strict_scan = scan_git_working_tree(GitWorkingTreeScanInput {
      repo_dir: dir.path(),
      root_path: "content/",
      previous_manifest: None,
      workspace_id: Uuid::new_v4(),
      document_bindings: &[],
      file_bindings: &[],
      mime_policy_config: &strict_cfg,
      effective_office_sync_mode: OfficeSyncMode::ConvertDocumentsOnly,
      effective_standalone_file_mode: StandaloneFileMode::AttachmentPages,
      scope: &scope,
    })
    .await
    .expect("strict scan");
    assert_eq!(strict_scan.markdown_files.len(), 1);
    assert_eq!(strict_scan.file_items.len(), 1);
    assert_eq!(strict_scan.denied_count, 1);
    assert_eq!(strict_scan.warned_count, 0);
    assert_eq!(strict_scan.diagnostics.len(), 1);
    assert_eq!(strict_scan.diagnostics[0].kind, GitSyncFileDiagnosticKind::MimeDenied);
    assert!(strict_scan.observed_paths.contains("content/blocked.exe"));

    let warn_cfg = MimePolicyConfig {
      allowlist: vec!["image/png".to_string()],
      blocklist: vec![],
      mode: MimeValidationMode::Warn,
    };
    let warn_scan = scan_git_working_tree(GitWorkingTreeScanInput {
      repo_dir: dir.path(),
      root_path: "content/",
      previous_manifest: None,
      workspace_id: Uuid::new_v4(),
      document_bindings: &[],
      file_bindings: &[],
      mime_policy_config: &warn_cfg,
      effective_office_sync_mode: OfficeSyncMode::ConvertDocumentsOnly,
      effective_standalone_file_mode: StandaloneFileMode::AttachmentPages,
      scope: &scope,
    })
    .await
    .expect("warn scan");
    assert_eq!(warn_scan.denied_count, 0);
    assert_eq!(warn_scan.warned_count, 1);
    assert_eq!(warn_scan.diagnostics.len(), 1);
    assert_eq!(warn_scan.diagnostics[0].kind, GitSyncFileDiagnosticKind::MimeWarned);
    assert_eq!(warn_scan.non_markdown_documents.len(), 1);
    assert_eq!(
      warn_scan.non_markdown_documents[0].source_format,
      GitSyncSourceFormat::BinaryDocument
    );
  }
}
