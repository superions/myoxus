// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure single-pass working-tree classification for Git Sync.
//!
//! Partitions every repository path under a profile's `root_path` into its
//! authoritative pipeline owner using the run's live effective
//! `(OfficeSyncMode, StandaloneFileMode)`, Markdown asset references, managed
//! `<root_path>/assets/**` placement, and existing document/file bindings.
//!
//! ## Ownership Invariants
//!
//! 1. Active `git_sync_document_bindings` and `git_sync_file_bindings` must
//!    never overlap on the same path (enforcing `git_sync_active_path`).
//! 2. Already bound documents preserve their established [`GitSyncSourceFormat`]
//!    even if Admin defaults or workspace overrides change later.
//! 3. Any non-Markdown path referenced by an inbound `.md` file or residing
//!    under `<root_path>/assets/**` stays in `FilePipeline` (`ReferencedAsset`).
//! 4. When an unreferenced legacy `git_sync_file_bindings` row outside
//!    `assets/` is promoted to an Office or Binary document binding under the
//!    effective modes, its path and binding ID are returned in
//!    `superseded_file_bindings` for atomic tombstoning prior to document
//!    binding upsert inside `commit_post_push`.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::Cursor;

use myoxus_domain::git_sync::{
  GitSyncBinding, GitSyncFileBinding, GitSyncSourceFormat, OfficeSyncMode, StandaloneFileMode,
};
use uuid::Uuid;

use super::export;
use crate::docx::OfficeImportFormat;
use crate::markdown::{markdown_relative_asset_destinations, resolve_relative_markdown_asset_path};
use crate::pptx;

/// Convertible standalone Office container formats.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum OfficeSyncFormat {
  Docx,
  Odt,
  Pptx,
}

impl OfficeSyncFormat {
  pub const fn as_source_format(self) -> GitSyncSourceFormat {
    match self {
      Self::Docx => GitSyncSourceFormat::Docx,
      Self::Odt => GitSyncSourceFormat::Odt,
      Self::Pptx => GitSyncSourceFormat::Pptx,
    }
  }

  pub fn from_source_format(format: GitSyncSourceFormat) -> Option<Self> {
    match format {
      GitSyncSourceFormat::Docx => Some(Self::Docx),
      GitSyncSourceFormat::Odt => Some(Self::Odt),
      GitSyncSourceFormat::Pptx => Some(Self::Pptx),
      GitSyncSourceFormat::Markdown | GitSyncSourceFormat::BinaryDocument => None,
    }
  }
}

/// Partition target assigned to each path under `root_path`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum ClassifiedWorkingTreeItem {
  /// Ordinary Markdown document (`.md`).
  MarkdownDocument,
  /// Non-Markdown asset referenced by an inbound `.md` or located under
  /// `<root_path>/assets/**` → handled by `FilePipeline`.
  ReferencedAsset,
  /// Standalone `.docx`, `.odt`, or `.pptx` routed for bidirectional conversion.
  OfficeDocument(OfficeSyncFormat),
  /// Standalone non-Markdown file routed as a lossless Attachment Page
  /// (`source_format = 'binary_document'`).
  BinaryDocument,
  /// Standalone non-Markdown file kept in `FilePipeline` (`git_sync_file_bindings`).
  FilePipeline,
}

/// Preflight quarantine rejection detected during Office magic-byte inspection
/// (e.g. a `.pptx` ZIP bomb exceeding archive safety limits).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OfficePreflightRejection {
  pub message: String,
  pub size_limit_exceeded: bool,
}

/// Pure metadata for one non-Markdown working-tree file supplied to the classifier.
#[derive(Debug, Clone, Copy)]
pub struct NonMarkdownCandidate<'a> {
  pub repo_path: &'a str,
  pub effective_mime: &'a str,
  pub content_hash: &'a str,
  pub bytes: &'a [u8],
}

/// Complete deterministic classification result for one Git working tree.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct WorkingTreeClassification {
  /// Partition assignment per observed working-tree path (Markdown + non-Markdown).
  pub items: BTreeMap<String, ClassifiedWorkingTreeItem>,
  /// Legacy active `git_sync_file_bindings` rows promoted to document bindings
  /// under the effective modes (`repo_path -> file_binding_id`).
  pub superseded_file_bindings: BTreeMap<String, Uuid>,
  /// Per-file Office preflight rejections (e.g. ZIP-bomb `.pptx` archives)
  /// quarantined instead of silently downgrading to raw files.
  pub preflight_rejections: BTreeMap<String, OfficePreflightRejection>,
}

/// Returns `true` when `repo_path` resides inside the profile's managed
/// `<root_path>/assets/**` directory.
pub fn is_managed_asset_path(root_path: &str, repo_path: &str) -> bool {
  let trimmed_root = root_path.trim_matches('/');
  let relative = if trimmed_root.is_empty() {
    repo_path
  } else {
    match repo_path
      .strip_prefix(trimmed_root)
      .and_then(|rest| rest.strip_prefix('/'))
    {
      Some(rest) => rest,
      None => return false,
    }
  };
  relative.starts_with("assets/")
}

/// Collect all normalized repository paths of non-Markdown assets referenced by
/// image embeds or attachment links inside `markdown_files`.
pub fn collect_referenced_markdown_asset_paths(markdown_files: &[(String, String)]) -> HashSet<String> {
  let mut referenced = HashSet::new();
  for (md_path, raw_content) in markdown_files {
    let (_, body) = export::split_markdown_file(raw_content);
    for destination in markdown_relative_asset_destinations(&body) {
      if let Some(resolved) = resolve_relative_markdown_asset_path(md_path, &destination)
        && !resolved.to_ascii_lowercase().ends_with(".md")
      {
        referenced.insert(resolved);
      }
    }
  }
  referenced
}

/// Verify convertible Office container magic bytes (`.docx`, `.odt`, `.pptx`).
///
/// - ZIP-based `.docx`, `.odt`, and `.pptx` files run bounded ZIP preflight
///   ([`pptx::preflight_ooxml_zip`]) *before* container detection so ZIP bombs
///   are quarantined as [`OfficePreflightRejection`] rather than silently
///   downgraded to [`ClassifiedWorkingTreeItem::BinaryDocument`].
/// - `.docx` and `.odt` are validated via [`OfficeImportFormat::detect`].
/// - `.pptx` is validated via exact `[Content_Types].xml` and
///   `ppt/presentation.xml` presence (rejecting macro-enabled `.pptm`/VBA
///   archives), plus structurally verified OLE CFB encrypted OOXML detection
///   so password-protected `.docx`/`.pptx` files reach the Office codec
///   quarantine.
pub fn detect_office_sync_format(
  bytes: &[u8],
  file_name: &str,
) -> Result<Option<OfficeSyncFormat>, OfficePreflightRejection> {
  const OLE_CFB_MAGIC: &[u8; 8] = &[0xD0, 0xCF, 0x11, 0xE0, 0xA1, 0xB1, 0x1A, 0xE1];

  let base = file_name.rsplit(['/', '\\']).next().unwrap_or(file_name).trim();
  let ext_lower = base.rsplit_once('.').map(|(_, ext)| ext.to_ascii_lowercase());

  // Preflight ZIP-based Office archives (including extensionless ZIP files
  // that `OfficeImportFormat::detect` could sniff as `.docx`/`.odt`) before
  // container format sniffing so ZIP bombs / forged central directories are
  // quarantined explicitly instead of falling through as `BinaryDocument`.
  if bytes.starts_with(b"PK\x03\x04")
    && matches!(ext_lower.as_deref(), None | Some("docx" | "odt" | "pptx"))
    && let Err(error) = pptx::preflight_ooxml_zip(bytes)
  {
    let message = error.to_string();
    let size_limit_exceeded = matches!(error, myoxus_workspace_import::ArchiveError::Limit(_));
    return Err(OfficePreflightRejection {
      message,
      size_limit_exceeded,
    });
  }

  // Encrypted OOXML containers (OLE CFB with valid `EncryptionInfo` +
  // `EncryptedPackage`) route to the matching Office codec so they are
  // cleanly quarantined with `PasswordProtected` rather than silently imported.
  if bytes.starts_with(OLE_CFB_MAGIC) && crate::mime_policy::is_valid_encrypted_ooxml_cfb(bytes) {
    return match ext_lower.as_deref() {
      Some("docx") => Ok(Some(OfficeSyncFormat::Docx)),
      Some("pptx") => Ok(Some(OfficeSyncFormat::Pptx)),
      _ => Ok(None),
    };
  }

  match OfficeImportFormat::detect(bytes, file_name) {
    Some(OfficeImportFormat::Docx) => return Ok(Some(OfficeSyncFormat::Docx)),
    Some(OfficeImportFormat::Odt) => return Ok(Some(OfficeSyncFormat::Odt)),
    Some(OfficeImportFormat::Doc | OfficeImportFormat::Fodt | OfficeImportFormat::Rtf) => return Ok(None),
    None => {}
  }

  if ext_lower.as_deref() != Some("pptx") {
    return Ok(None);
  }

  if !bytes.starts_with(b"PK\x03\x04") {
    return Ok(None);
  }

  let Ok(archive) = zip::ZipArchive::new(Cursor::new(bytes)) else {
    return Ok(None);
  };
  let mut has_content_types = false;
  let mut has_ppt_presentation = false;
  let mut has_vba_macro = false;
  for name in archive.file_names().take(4096).flatten() {
    let lower = name.as_ref().to_ascii_lowercase();
    if lower == "[content_types].xml" {
      has_content_types = true;
    } else if lower == "ppt/presentation.xml" {
      has_ppt_presentation = true;
    } else if lower == "vbaproject.bin" || lower.ends_with("/vbaproject.bin") {
      has_vba_macro = true;
    }
  }
  if has_content_types && has_ppt_presentation && !has_vba_macro {
    Ok(Some(OfficeSyncFormat::Pptx))
  } else {
    Ok(None)
  }
}

/// Returns `true` for standalone `.pdf`, Office, spreadsheet, and legacy-slide
/// files eligible for Attachment Pages under [`StandaloneFileMode::DocumentsOnly`].
pub fn is_standalone_document_file(repo_path: &str, effective_mime: &str) -> bool {
  let mime = effective_mime.trim().to_ascii_lowercase();
  if matches!(
    mime.as_str(),
    "application/pdf"
      | "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
      | "application/vnd.openxmlformats-officedocument.presentationml.presentation"
      | "application/vnd.openxmlformats-officedocument.spreadsheetml.sheet"
      | "application/vnd.oasis.opendocument.text"
      | "application/vnd.oasis.opendocument.text-flat-xml"
      | "application/vnd.oasis.opendocument.spreadsheet"
      | "application/vnd.oasis.opendocument.presentation"
      | "application/msword"
      | "application/vnd.ms-excel"
      | "application/vnd.ms-powerpoint"
      | "application/rtf"
      | "text/rtf"
  ) {
    return true;
  }

  let ext = repo_path
    .rsplit('/')
    .next()
    .and_then(|name| name.rsplit_once('.'))
    .map(|(_, ext)| ext.to_ascii_lowercase());
  matches!(
    ext.as_deref(),
    Some("pdf" | "docx" | "odt" | "fodt" | "doc" | "rtf" | "xlsx" | "xls" | "ods" | "pptx" | "ppt" | "odp")
  )
}

/// Route a newly discovered standalone non-Markdown file (outside `assets/` and
/// unreferenced by any `.md`) according to the effective policy modes.
fn route_standalone_non_markdown(
  repo_path: &str,
  effective_mime: &str,
  office_format: Option<OfficeSyncFormat>,
  office_sync_mode: OfficeSyncMode,
  standalone_file_mode: StandaloneFileMode,
) -> ClassifiedWorkingTreeItem {
  if let Some(office) = office_format {
    let convert = match (office_sync_mode, office) {
      (OfficeSyncMode::ConvertDocumentsOnly, OfficeSyncFormat::Docx | OfficeSyncFormat::Odt) => true,
      (OfficeSyncMode::ConvertDocumentsOnly, OfficeSyncFormat::Pptx) => false,
      (OfficeSyncMode::ConvertAll, _) => true,
      (OfficeSyncMode::AttachmentPage, _) => false,
    };
    if convert {
      return ClassifiedWorkingTreeItem::OfficeDocument(office);
    }
  }

  match standalone_file_mode {
    StandaloneFileMode::AttachmentPages => ClassifiedWorkingTreeItem::BinaryDocument,
    StandaloneFileMode::DocumentsOnly => {
      if is_standalone_document_file(repo_path, effective_mime) {
        ClassifiedWorkingTreeItem::BinaryDocument
      } else {
        ClassifiedWorkingTreeItem::FilePipeline
      }
    }
    StandaloneFileMode::RawFiles => ClassifiedWorkingTreeItem::FilePipeline,
  }
}

/// Deterministically classify every Markdown and MIME-admitted non-Markdown
/// working-tree file under `root_path` in one pure pass.
///
/// Precedence order (strictly evaluated top-to-bottom per non-Markdown file):
/// 1. Active document binding at the same `repo_path` preserves its established
///    `source_format` across policy changes.
/// 2. Files under `<root_path>/assets/**` or referenced by any `.md` document
///    always route to `FilePipeline` (`git_sync_file_bindings`).
///    2b. Unbound path matching a unique SHA-256 of a missing active non-Markdown
///    document binding preserves that binding's `source_format` across moves.
/// 3. Remaining standalone files route by effective `office_sync_mode`
///    (`.docx`/`.odt`/`.pptx`) and `standalone_file_mode` (`AttachmentPages`,
///    `DocumentsOnly`, `RawFiles`).
/// 4. Any active `git_sync_file_bindings` row whose path is promoted to a
///    document binding is recorded in `superseded_file_bindings` for atomic
///    tombstoning before active path upserts.
///
/// Fails closed if active document bindings and active file bindings already
/// double-own any identical repository path.
#[allow(clippy::too_many_arguments)]
pub fn classify_working_tree(
  root_path: &str,
  markdown_paths: &[String],
  non_markdown_candidates: &[NonMarkdownCandidate<'_>],
  referenced_markdown_assets: &HashSet<String>,
  document_bindings: &[GitSyncBinding],
  file_bindings: &[GitSyncFileBinding],
  effective_office_sync_mode: OfficeSyncMode,
  effective_standalone_file_mode: StandaloneFileMode,
) -> Result<WorkingTreeClassification, String> {
  let mut active_doc_by_path: HashMap<&str, GitSyncSourceFormat> = HashMap::new();
  for binding in document_bindings.iter().filter(|b| !b.tombstone) {
    if active_doc_by_path
      .insert(binding.repo_path.as_str(), binding.source_format)
      .is_some()
    {
      return Err(format!(
        "duplicate active document binding at repository path `{}`",
        binding.repo_path
      ));
    }
  }

  let mut active_file_by_path: HashMap<&str, Uuid> = HashMap::new();
  for binding in file_bindings.iter().filter(|b| !b.tombstoned) {
    if active_doc_by_path.contains_key(binding.repo_path.as_str()) {
      return Err(format!(
        "ambiguous double-ownership: repository path `{}` belongs to both document and file bindings",
        binding.repo_path
      ));
    }
    if active_file_by_path
      .insert(binding.repo_path.as_str(), binding.id)
      .is_some()
    {
      return Err(format!(
        "duplicate active file binding at repository path `{}`",
        binding.repo_path
      ));
    }
  }

  let mut result = WorkingTreeClassification::default();

  for md_path in markdown_paths {
    result
      .items
      .insert(md_path.clone(), ClassifiedWorkingTreeItem::MarkdownDocument);
  }

  // Detect unique 1-to-1 content-hash moves of already-bound non-Markdown
  // documents whose previous repo_path disappeared from the current worktree.
  // Preserving their established `source_format` prevents policy mode changes
  // (e.g. switching to `RawFiles` or `AttachmentPage`) from dropping the moved
  // document into `FilePipeline` and causing `DeleteInMyoxus`.
  let scanned_non_md_paths: HashSet<&str> = non_markdown_candidates.iter().map(|c| c.repo_path).collect();
  let mut missing_bound_by_hash: HashMap<&str, Vec<GitSyncSourceFormat>> = HashMap::new();
  for binding in document_bindings
    .iter()
    .filter(|b| !b.tombstone && !b.source_format.is_markdown())
  {
    if !scanned_non_md_paths.contains(binding.repo_path.as_str())
      && let Some(hash) = binding.content_hash.as_deref().filter(|h| !h.is_empty())
    {
      missing_bound_by_hash
        .entry(hash)
        .or_default()
        .push(binding.source_format);
    }
  }
  let mut all_non_md_hash_counts: HashMap<&str, usize> = HashMap::new();
  for candidate in non_markdown_candidates {
    if !candidate.content_hash.is_empty() {
      *all_non_md_hash_counts.entry(candidate.content_hash).or_default() += 1;
    }
  }

  for candidate in non_markdown_candidates {
    let repo_path = candidate.repo_path;

    // 1. Preserve established document-binding source_format even if modes
    //    changed since the document was originally imported.
    if let Some(&existing_format) = active_doc_by_path.get(repo_path) {
      let kind = match existing_format {
        GitSyncSourceFormat::Markdown => ClassifiedWorkingTreeItem::MarkdownDocument,
        GitSyncSourceFormat::Docx => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        GitSyncSourceFormat::Odt => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        GitSyncSourceFormat::Pptx => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Pptx),
        GitSyncSourceFormat::BinaryDocument => ClassifiedWorkingTreeItem::BinaryDocument,
      };
      result.items.insert(repo_path.to_string(), kind);
      continue;
    }

    // 2. Managed `<root_path>/assets/**` and any path referenced by an inbound
    //    `.md` image/attachment link stay in `FilePipeline`.
    if is_managed_asset_path(root_path, repo_path) || referenced_markdown_assets.contains(repo_path) {
      result
        .items
        .insert(repo_path.to_string(), ClassifiedWorkingTreeItem::ReferencedAsset);
      continue;
    }

    // 2b. Preserve established document-binding source_format across Git moves
    //     when a missing active non-Markdown binding uniquely matches this
    //     standalone file's SHA-256 content hash 1-to-1.
    if !candidate.content_hash.is_empty()
      && !active_file_by_path.contains_key(repo_path)
      && all_non_md_hash_counts.get(candidate.content_hash) == Some(&1)
      && let Some(formats) = missing_bound_by_hash.get(candidate.content_hash)
      && formats.len() == 1
    {
      let kind = match formats[0] {
        GitSyncSourceFormat::Markdown => ClassifiedWorkingTreeItem::MarkdownDocument,
        GitSyncSourceFormat::Docx => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        GitSyncSourceFormat::Odt => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        GitSyncSourceFormat::Pptx => ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Pptx),
        GitSyncSourceFormat::BinaryDocument => ClassifiedWorkingTreeItem::BinaryDocument,
      };
      result.items.insert(repo_path.to_string(), kind);
      continue;
    }

    // 3. Standalone non-Markdown file: detect convertible Office magic bytes
    //    and apply `(effective_office_sync_mode, effective_standalone_file_mode)`.
    let file_name = repo_path.rsplit('/').next().unwrap_or(repo_path);
    let office_format = match detect_office_sync_format(candidate.bytes, file_name) {
      Ok(format) => format,
      Err(rejection) => {
        result.preflight_rejections.insert(repo_path.to_string(), rejection);
        continue;
      }
    };

    let kind = route_standalone_non_markdown(
      repo_path,
      candidate.effective_mime,
      office_format,
      effective_office_sync_mode,
      effective_standalone_file_mode,
    );

    // 4. Record legacy active file-binding promotion so `commit_post_push`
    //    atomically tombstones the old file binding before inserting the new
    //    document binding (respecting `git_sync_active_path`).
    if matches!(
      kind,
      ClassifiedWorkingTreeItem::OfficeDocument(_) | ClassifiedWorkingTreeItem::BinaryDocument
    ) && let Some(&legacy_file_binding_id) = active_file_by_path.get(repo_path)
    {
      result
        .superseded_file_bindings
        .insert(repo_path.to_string(), legacy_file_binding_id);
    }

    result.items.insert(repo_path.to_string(), kind);
  }

  Ok(result)
}

#[cfg(test)]
mod tests {
  use std::io::Write;

  use chrono::Utc;
  use zip::write::SimpleFileOptions;

  use super::*;

  fn make_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
      for (name, data) in entries {
        writer.start_file(*name, opts).expect("start zip entry");
        writer.write_all(data).expect("write zip entry");
      }
      writer.finish().expect("finish zip");
    }
    cursor.into_inner()
  }

  fn sample_docx() -> Vec<u8> {
    make_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("word/document.xml", b"<w:document/>"),
    ])
  }

  fn sample_odt() -> Vec<u8> {
    make_zip(&[
      ("mimetype", b"application/vnd.oasis.opendocument.text"),
      ("content.xml", b"<office:document-content/>"),
    ])
  }

  fn sample_pptx() -> Vec<u8> {
    make_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("ppt/presentation.xml", b"<p:presentation/>"),
    ])
  }

  fn sample_doc_binding(path: &str, format: GitSyncSourceFormat) -> GitSyncBinding {
    let now = Utc::now();
    GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      doc_id: Uuid::new_v4(),
      sync_id: Uuid::new_v4(),
      repo_path: path.to_string(),
      last_commit_oid: None,
      content_hash: None,
      structure_hash: None,
      baseline_repo_path: None,
      baseline_myoxus_path: None,
      source_format: format,
      source_blob_key: None,
      tombstone: false,
      created_at: now,
      updated_at: now,
    }
  }

  fn sample_file_binding(path: &str) -> GitSyncFileBinding {
    let now = Utc::now();
    GitSyncFileBinding {
      id: Uuid::new_v4(),
      profile_id: Uuid::new_v4(),
      workspace_id: Uuid::new_v4(),
      blob_key: "git-sync/blob".to_string(),
      repo_path: path.to_string(),
      content_hash: "abc".to_string(),
      mime_type: "application/pdf".to_string(),
      file_size: 16,
      tombstoned: false,
      created_at: now,
      updated_at: now,
    }
  }

  #[test]
  fn classifies_all_office_and_standalone_mode_combinations() {
    let docx = sample_docx();
    let odt = sample_odt();
    let pptx = sample_pptx();
    let pdf = b"%PDF-1.7\n";
    let png = b"\x89PNG\r\n\x1a\n";
    let mp3 = b"ID3\x03\x00";
    let csv = b"a,b\n1,2\n";
    let md_files = vec![(
      "content/Notes/Overview.md".to_string(),
      "---\nsync_id: 00000000-0000-0000-0000-000000000000\n---\n![diagram](diagram.png)\n\n[Spec](../shared/spec.pdf \"myoxus-attachment\")\n".to_string(),
    )];
    let referenced = collect_referenced_markdown_asset_paths(&md_files);
    assert!(referenced.contains("content/Notes/diagram.png"));
    assert!(referenced.contains("content/shared/spec.pdf"));

    let candidates = vec![
      NonMarkdownCandidate {
        repo_path: "content/assets/logo.png",
        effective_mime: "image/png",
        content_hash: "h-logo",
        bytes: png,
      },
      NonMarkdownCandidate {
        repo_path: "content/Notes/diagram.png",
        effective_mime: "image/png",
        content_hash: "h-diagram",
        bytes: png,
      },
      NonMarkdownCandidate {
        repo_path: "content/shared/spec.pdf",
        effective_mime: "application/pdf",
        content_hash: "h-spec",
        bytes: pdf,
      },
      NonMarkdownCandidate {
        repo_path: "content/Docs/Proposal.docx",
        effective_mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        content_hash: "h-docx",
        bytes: &docx,
      },
      NonMarkdownCandidate {
        repo_path: "content/Docs/Letter.odt",
        effective_mime: "application/vnd.oasis.opendocument.text",
        content_hash: "h-odt",
        bytes: &odt,
      },
      NonMarkdownCandidate {
        repo_path: "content/Slides/Deck.pptx",
        effective_mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation",
        content_hash: "h-pptx",
        bytes: &pptx,
      },
      NonMarkdownCandidate {
        repo_path: "content/Reports/Q4.pdf",
        effective_mime: "application/pdf",
        content_hash: "h-q4",
        bytes: pdf,
      },
      NonMarkdownCandidate {
        repo_path: "content/Media/Podcast.mp3",
        effective_mime: "audio/mpeg",
        content_hash: "h-mp3",
        bytes: mp3,
      },
      NonMarkdownCandidate {
        repo_path: "content/Data/metrics.csv",
        effective_mime: "text/csv",
        content_hash: "h-csv",
        bytes: csv,
      },
    ];
    let md_paths = vec!["content/Notes/Overview.md".to_string()];

    // Matrix check over all 9 (OfficeSyncMode x StandaloneFileMode) cells.
    let cases = [
      (
        OfficeSyncMode::ConvertDocumentsOnly,
        StandaloneFileMode::AttachmentPages,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::BinaryDocument, // pptx delegated to AttachmentPages
        ClassifiedWorkingTreeItem::BinaryDocument, // pdf
        ClassifiedWorkingTreeItem::BinaryDocument, // mp3
        ClassifiedWorkingTreeItem::BinaryDocument, // csv
      ),
      (
        OfficeSyncMode::ConvertDocumentsOnly,
        StandaloneFileMode::DocumentsOnly,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::BinaryDocument, // pptx is a document/slide format
        ClassifiedWorkingTreeItem::BinaryDocument, // pdf
        ClassifiedWorkingTreeItem::FilePipeline,   // mp3 stays raw
        ClassifiedWorkingTreeItem::FilePipeline,   // csv stays raw
      ),
      (
        OfficeSyncMode::ConvertDocumentsOnly,
        StandaloneFileMode::RawFiles,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::FilePipeline, // pptx delegated to RawFiles
        ClassifiedWorkingTreeItem::FilePipeline, // pdf
        ClassifiedWorkingTreeItem::FilePipeline, // mp3
        ClassifiedWorkingTreeItem::FilePipeline, // csv
      ),
      (
        OfficeSyncMode::ConvertAll,
        StandaloneFileMode::AttachmentPages,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Pptx),
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
      ),
      (
        OfficeSyncMode::ConvertAll,
        StandaloneFileMode::DocumentsOnly,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Pptx),
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
      ),
      (
        OfficeSyncMode::ConvertAll,
        StandaloneFileMode::RawFiles,
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Odt),
        ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Pptx),
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
      ),
      (
        OfficeSyncMode::AttachmentPage,
        StandaloneFileMode::AttachmentPages,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
      ),
      (
        OfficeSyncMode::AttachmentPage,
        StandaloneFileMode::DocumentsOnly,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::BinaryDocument,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
      ),
      (
        OfficeSyncMode::AttachmentPage,
        StandaloneFileMode::RawFiles,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
        ClassifiedWorkingTreeItem::FilePipeline,
      ),
    ];

    for (office_mode, standalone_mode, exp_docx, exp_odt, exp_pptx, exp_pdf, exp_mp3, exp_csv) in cases {
      let out = classify_working_tree(
        "content/",
        &md_paths,
        &candidates,
        &referenced,
        &[],
        &[],
        office_mode,
        standalone_mode,
      )
      .expect("classification succeeds");

      assert_eq!(
        out.items["content/Notes/Overview.md"],
        ClassifiedWorkingTreeItem::MarkdownDocument
      );
      assert_eq!(
        out.items["content/assets/logo.png"],
        ClassifiedWorkingTreeItem::ReferencedAsset
      );
      assert_eq!(
        out.items["content/Notes/diagram.png"],
        ClassifiedWorkingTreeItem::ReferencedAsset
      );
      assert_eq!(
        out.items["content/shared/spec.pdf"],
        ClassifiedWorkingTreeItem::ReferencedAsset
      );
      assert_eq!(
        out.items["content/Docs/Proposal.docx"], exp_docx,
        "docx mismatch for ({office_mode}, {standalone_mode})"
      );
      assert_eq!(
        out.items["content/Docs/Letter.odt"], exp_odt,
        "odt mismatch for ({office_mode}, {standalone_mode})"
      );
      assert_eq!(
        out.items["content/Slides/Deck.pptx"], exp_pptx,
        "pptx mismatch for ({office_mode}, {standalone_mode})"
      );
      assert_eq!(
        out.items["content/Reports/Q4.pdf"], exp_pdf,
        "pdf mismatch for ({office_mode}, {standalone_mode})"
      );
      assert_eq!(
        out.items["content/Media/Podcast.mp3"], exp_mp3,
        "mp3 mismatch for ({office_mode}, {standalone_mode})"
      );
      assert_eq!(
        out.items["content/Data/metrics.csv"], exp_csv,
        "csv mismatch for ({office_mode}, {standalone_mode})"
      );
      assert!(out.superseded_file_bindings.is_empty());
      assert!(out.preflight_rejections.is_empty());
    }
  }

  #[test]
  fn preserves_existing_document_binding_format_and_marks_promoted_legacy_file_bindings() {
    let docx = sample_docx();
    let pdf = b"%PDF-1.7\n";
    let existing_docx_binding = sample_doc_binding("content/Docs/Legacy.docx", GitSyncSourceFormat::Docx);
    let existing_binary_binding = sample_doc_binding("content/Docs/Pinned.docx", GitSyncSourceFormat::BinaryDocument);
    let legacy_file = sample_file_binding("content/Reports/Old.pdf");
    let legacy_file_id = legacy_file.id;
    let assets_file = sample_file_binding("content/assets/kept.pdf");

    let candidates = vec![
      NonMarkdownCandidate {
        repo_path: "content/Docs/Legacy.docx",
        effective_mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        content_hash: "h-legacy",
        bytes: &docx,
      },
      NonMarkdownCandidate {
        repo_path: "content/Docs/Pinned.docx",
        effective_mime: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        content_hash: "h-pinned",
        bytes: &docx,
      },
      NonMarkdownCandidate {
        repo_path: "content/Reports/Old.pdf",
        effective_mime: "application/pdf",
        content_hash: "h-old",
        bytes: pdf,
      },
      NonMarkdownCandidate {
        repo_path: "content/assets/kept.pdf",
        effective_mime: "application/pdf",
        content_hash: "h-kept",
        bytes: pdf,
      },
    ];

    // Even when modes switch to AttachmentPage + RawFiles, established doc
    // bindings keep their original source_format.
    let kept = classify_working_tree(
      "content/",
      &[],
      &candidates,
      &HashSet::new(),
      &[existing_docx_binding.clone(), existing_binary_binding.clone()],
      &[legacy_file.clone(), assets_file.clone()],
      OfficeSyncMode::AttachmentPage,
      StandaloneFileMode::RawFiles,
    )
    .expect("classify under RawFiles");
    assert_eq!(
      kept.items["content/Docs/Legacy.docx"],
      ClassifiedWorkingTreeItem::OfficeDocument(OfficeSyncFormat::Docx)
    );
    assert_eq!(
      kept.items["content/Docs/Pinned.docx"],
      ClassifiedWorkingTreeItem::BinaryDocument
    );
    assert_eq!(
      kept.items["content/Reports/Old.pdf"],
      ClassifiedWorkingTreeItem::FilePipeline
    );
    assert!(kept.superseded_file_bindings.is_empty());

    // Under AttachmentPages, unreferenced legacy file outside assets/ is promoted
    // and marked for atomic tombstoning, while assets/kept.pdf stays untouched.
    let promoted = classify_working_tree(
      "content/",
      &[],
      &candidates,
      &HashSet::new(),
      &[existing_docx_binding, existing_binary_binding],
      &[legacy_file, assets_file],
      OfficeSyncMode::ConvertDocumentsOnly,
      StandaloneFileMode::AttachmentPages,
    )
    .expect("classify under AttachmentPages");
    assert_eq!(
      promoted.items["content/Reports/Old.pdf"],
      ClassifiedWorkingTreeItem::BinaryDocument
    );
    assert_eq!(
      promoted.superseded_file_bindings.get("content/Reports/Old.pdf"),
      Some(&legacy_file_id)
    );
    assert!(
      !promoted
        .superseded_file_bindings
        .contains_key("content/assets/kept.pdf")
    );
  }

  #[test]
  fn rejects_double_ownership_between_active_doc_and_file_bindings() {
    let doc = sample_doc_binding("content/overlap.pdf", GitSyncSourceFormat::BinaryDocument);
    let file = sample_file_binding("content/overlap.pdf");
    let err = classify_working_tree(
      "content/",
      &[],
      &[],
      &HashSet::new(),
      &[doc],
      &[file],
      OfficeSyncMode::ConvertDocumentsOnly,
      StandaloneFileMode::AttachmentPages,
    )
    .expect_err("double-owned path must fail closed");
    assert!(err.contains("double-ownership"));
  }

  #[test]
  fn macro_enabled_pptx_is_not_classified_as_convertible_office_document() {
    let macro_pptx = make_zip(&[
      ("[Content_Types].xml", b"<Types/>"),
      ("ppt/presentation.xml", b"<p:presentation/>"),
      ("ppt/vbaProject.bin", b"macro-bytes"),
    ]);
    assert_eq!(
      detect_office_sync_format(&macro_pptx, "Deck.pptx").expect("preflight succeeds"),
      None
    );
  }

  #[test]
  fn docx_zip_bomb_is_quarantined_with_size_limit_exceeded() {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      writer.start_file("[Content_Types].xml", opts).expect("start ct");
      writer.write_all(b"<Types/>").expect("write ct");
      writer.start_file("word/document.xml", opts).expect("start doc");
      // 2 MiB of zeros compresses > 100x, tripping max_compression_ratio (100).
      writer.write_all(&vec![0u8; 2 * 1024 * 1024]).expect("write bomb");
      writer.finish().expect("finish zip");
    }
    let bomb = cursor.into_inner();
    let err = detect_office_sync_format(&bomb, "Bomb.docx").expect_err("ZIP bomb must be rejected");
    assert!(err.size_limit_exceeded, "expected size_limit_exceeded, got: {err:?}");
  }

  #[test]
  fn moved_bound_non_markdown_doc_preserves_format_even_under_raw_files_mode() {
    let pdf = b"%PDF-1.7\n";
    let mut binding = sample_doc_binding("content/Old/Report.pdf", GitSyncSourceFormat::BinaryDocument);
    binding.content_hash = Some("sha256-report".to_string());
    let moved_candidate = NonMarkdownCandidate {
      repo_path: "content/New/Report.pdf",
      effective_mime: "application/pdf",
      content_hash: "sha256-report",
      bytes: pdf,
    };

    let out = classify_working_tree(
      "content/",
      &[],
      &[moved_candidate],
      &HashSet::new(),
      &[binding],
      &[],
      OfficeSyncMode::AttachmentPage,
      StandaloneFileMode::RawFiles,
    )
    .expect("classification succeeds");
    assert_eq!(
      out.items["content/New/Report.pdf"],
      ClassifiedWorkingTreeItem::BinaryDocument,
      "1-to-1 moved non-Markdown document must keep its established binding format instead of dropping to FilePipeline"
    );
  }
}
