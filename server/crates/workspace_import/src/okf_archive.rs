// SPDX-License-Identifier: AGPL-3.0-or-later
//! Strictly archive-only decoder for OKF v0.3 `.zip` and `.tar.gz`/`.tgz`
//! bundles.
//!
//! This module intentionally has **no** dependency on `myoxus-okf`. It owns
//! safe container inspection, dot-path stripping, single top-level wrapper
//! directory unwrapping, UTF-8 Markdown extraction, and single-pass asset
//! hashing/extraction. Semantic OKF v0.3 validation, `index.md` prose
//! extraction, `log.md` filtering, and frontmatter projection belong to
//! `myoxus-application`.

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::archive::{
  ArchiveContainerKind, ArchiveEntry, ArchiveError, ExtractedArchiveAsset, detect_archive_container,
  extract_validated_assets_from_archive, inspect_zip_archive, is_dot_or_ignored_archive_entry,
  is_ignored_archive_entry, normalize_bundle_entries, stream_tar_gz,
};
use crate::{
  DecodedAsset, DecodedDocument, DecodedDocumentContent, DecodedOmittedObjectCounts, DecodedWorkspace,
  WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportFormat, WorkspaceImportLimits,
};

fn title_from_path(path: &str) -> String {
  path
    .rsplit('/')
    .next()
    .unwrap_or(path)
    .strip_suffix(".md")
    .or_else(|| path.rsplit('/').next().unwrap_or(path).strip_suffix(".MD"))
    .unwrap_or(path)
    .to_string()
}

fn is_markdown_path(path: &str) -> bool {
  path.to_ascii_lowercase().ends_with(".md")
}

pub(crate) fn decode_bundle(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let container = detect_archive_container(path).map_err(|error| error.diagnostic())?;
  match container {
    ArchiveContainerKind::Zip => decode_zip_bundle(path, limits),
    ArchiveContainerKind::TarGz => decode_tar_gz_bundle(path, limits),
  }
}

fn decode_zip_bundle(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let file = File::open(path).map_err(|_| invalid("OKF bundle ZIP source cannot be opened"))?;
  let mut archive = zip::ZipArchive::new(file).map_err(|_| invalid("OKF bundle source is not a valid ZIP archive"))?;
  let index = inspect_zip_archive(&mut archive, limits.archive()).map_err(|error| error.diagnostic())?;
  let (entries, unwrapped_root_dir, excluded_entries) =
    normalize_bundle_entries(index.entries).map_err(|error| error.diagnostic())?;

  let mut documents = Vec::new();
  let mut assets = Vec::new();
  let mut directories = Vec::new();
  let mut total_asset_bytes = 0_u64;

  for entry in entries {
    if entry.directory {
      directories.push(entry.name);
      continue;
    }
    let mut source = archive
      .by_name(&entry.archive_name)
      .map_err(|_| invalid("OKF bundle ZIP entry cannot be opened"))?;
    if is_markdown_path(&entry.name) {
      if documents.len() >= limits.max_documents {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured document limit",
        ));
      }
      if entry.size_bytes > limits.max_document_bytes {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle Markdown document exceeds the global document byte limit",
        ));
      }
      let cap = limits.max_document_bytes.min(limits.max_entry_bytes).saturating_add(1);
      let mut bytes = Vec::with_capacity(usize::try_from(entry.size_bytes.min(1024 * 1024)).unwrap_or(0));
      (&mut source)
        .take(cap)
        .read_to_end(&mut bytes)
        .map_err(|_| invalid("OKF bundle Markdown document cannot be read"))?;
      if bytes.len() as u64 > limits.max_document_bytes || bytes.len() as u64 > limits.max_entry_bytes {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle Markdown document exceeds the global document byte limit",
        ));
      }
      std::str::from_utf8(&bytes).map_err(|_| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle Markdown document is not valid UTF-8",
        )
      })?;
      documents.push(DecodedDocument {
        title: title_from_path(&entry.name),
        order: entry.name.clone(),
        source_id: entry.name,
        mode: "page".to_string(),
        parent_source_id: None,
        created_at_ms: None,
        is_trashed: false,
        tags: Vec::new(),
        content: DecodedDocumentContent::MarkdownUtf8(bytes),
      });
    } else {
      if assets.len() >= limits.max_assets {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured asset count limit",
        ));
      }
      let cap = limits.max_entry_bytes.saturating_add(1);
      let mut limited = (&mut source).take(cap);
      let mut hasher = Sha256::new();
      let mut buffer = [0_u8; 64 * 1024];
      let mut actual_size = 0_u64;
      loop {
        let read = limited
          .read(&mut buffer)
          .map_err(|_| invalid("OKF bundle asset cannot be read"))?;
        if read == 0 {
          break;
        }
        actual_size = actual_size.saturating_add(read as u64);
        if actual_size > limits.max_entry_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "OKF bundle asset exceeds the configured entry byte limit",
          ));
        }
        hasher.update(&buffer[..read]);
      }
      total_asset_bytes = total_asset_bytes.saturating_add(actual_size);
      if total_asset_bytes > limits.max_asset_bytes {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured total asset byte limit",
        ));
      }
      assets.push(DecodedAsset {
        source_key: entry.name,
        size_bytes: actual_size,
        content_hash: hex::encode(hasher.finalize()),
        alias_keys: Vec::new(),
      });
    }
  }

  finalize_decoded_bundle(documents, assets, directories, unwrapped_root_dir, excluded_entries)
}

fn decode_tar_gz_bundle(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let file = File::open(path).map_err(|_| invalid("OKF bundle TAR.GZ source cannot be opened"))?;
  let mut raw_entries = Vec::new();
  let mut raw_markdown: HashMap<String, Vec<u8>> = HashMap::new();
  let mut raw_assets: HashMap<String, (u64, String)> = HashMap::new();
  let mut doc_count = 0_usize;
  let mut asset_count = 0_usize;
  let mut total_asset_bytes = 0_u64;
  let mut diagnostic_error: Option<WorkspaceImportDiagnostic> = None;

  let stream_result = stream_tar_gz(file, limits.archive(), |canonical, is_dir, size_bytes, entry_reader| {
    let ignored = is_ignored_archive_entry(canonical);
    raw_entries.push(ArchiveEntry {
      ignored,
      name: canonical.to_string(),
      size_bytes,
      compressed_size_bytes: 0,
      directory: is_dir,
      archive_name: canonical.to_string(),
    });
    if is_dir || ignored || is_dot_or_ignored_archive_entry(canonical) {
      return Ok(());
    }
    if is_markdown_path(canonical) {
      if doc_count >= limits.max_documents {
        diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured document limit",
        ));
        return Err(ArchiveError::Limit("OKF bundle exceeds document limit".to_string()));
      }
      if size_bytes > limits.max_document_bytes {
        diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle Markdown document exceeds the global document byte limit",
        ));
        return Err(ArchiveError::Limit(
          "OKF bundle Markdown document too large".to_string(),
        ));
      }
      let max_md = limits.max_document_bytes.min(limits.max_entry_bytes);
      let mut bytes = Vec::with_capacity(usize::try_from(size_bytes.min(1024 * 1024)).unwrap_or(0));
      let mut buf = [0_u8; 32 * 1024];
      loop {
        let read = entry_reader
          .read(&mut buf)
          .map_err(|_| ArchiveError::Invalid("TAR_ENTRY_INVALID: OKF Markdown document cannot be read".to_string()))?;
        if read == 0 {
          break;
        }
        if (bytes.len() as u64).saturating_add(read as u64) > max_md {
          diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "OKF bundle Markdown document exceeds the global document byte limit",
          ));
          return Err(ArchiveError::Limit(
            "OKF bundle Markdown document too large".to_string(),
          ));
        }
        bytes.extend_from_slice(&buf[..read]);
      }
      if std::str::from_utf8(&bytes).is_err() {
        diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
          "OKF bundle Markdown document is not valid UTF-8",
        ));
        return Err(ArchiveError::Invalid("OKF Markdown document is not UTF-8".to_string()));
      }
      doc_count += 1;
      raw_markdown.insert(canonical.to_string(), bytes);
    } else {
      if asset_count >= limits.max_assets {
        diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured asset count limit",
        ));
        return Err(ArchiveError::Limit("OKF bundle exceeds asset count limit".to_string()));
      }
      let mut hasher = Sha256::new();
      let mut buf = [0_u8; 64 * 1024];
      let mut actual_size = 0_u64;
      loop {
        let read = entry_reader
          .read(&mut buf)
          .map_err(|_| ArchiveError::Invalid("TAR_ENTRY_INVALID: OKF asset cannot be read".to_string()))?;
        if read == 0 {
          break;
        }
        actual_size = actual_size.saturating_add(read as u64);
        if actual_size > limits.max_entry_bytes {
          return Err(ArchiveError::Limit(
            "TAR_LIMIT_FILE_SIZE: OKF bundle asset exceeds the configured byte limit".to_string(),
          ));
        }
        hasher.update(&buf[..read]);
      }
      total_asset_bytes = total_asset_bytes.saturating_add(actual_size);
      if total_asset_bytes > limits.max_asset_bytes {
        diagnostic_error = Some(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
          "OKF bundle exceeds the configured total asset byte limit",
        ));
        return Err(ArchiveError::Limit("OKF bundle exceeds asset byte limit".to_string()));
      }
      asset_count += 1;
      raw_assets.insert(canonical.to_string(), (actual_size, hex::encode(hasher.finalize())));
    }
    Ok(())
  });

  if let Err(err) = stream_result {
    if let Some(diag) = diagnostic_error {
      return Err(diag);
    }
    return Err(err.diagnostic());
  }

  let (entries, unwrapped_root_dir, excluded_entries) =
    normalize_bundle_entries(raw_entries).map_err(|error| error.diagnostic())?;

  let mut documents = Vec::with_capacity(raw_markdown.len());
  let mut assets = Vec::with_capacity(raw_assets.len());
  let mut directories = Vec::new();
  for entry in entries {
    if entry.directory {
      directories.push(entry.name);
      continue;
    }
    if let Some(bytes) = raw_markdown.remove(&entry.archive_name) {
      documents.push(DecodedDocument {
        title: title_from_path(&entry.name),
        order: entry.name.clone(),
        source_id: entry.name,
        mode: "page".to_string(),
        parent_source_id: None,
        created_at_ms: None,
        is_trashed: false,
        tags: Vec::new(),
        content: DecodedDocumentContent::MarkdownUtf8(bytes),
      });
    } else if let Some((size_bytes, content_hash)) = raw_assets.remove(&entry.archive_name) {
      assets.push(DecodedAsset {
        source_key: entry.name,
        size_bytes,
        content_hash,
        alias_keys: Vec::new(),
      });
    }
  }

  finalize_decoded_bundle(documents, assets, directories, unwrapped_root_dir, excluded_entries)
}

fn finalize_decoded_bundle(
  mut documents: Vec<DecodedDocument>,
  mut assets: Vec<DecodedAsset>,
  mut directories: Vec<String>,
  unwrapped_root_dir: Option<String>,
  excluded_entries: usize,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  if documents.is_empty() {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "OKF bundle archive must contain at least one Markdown document",
    ));
  }
  documents.sort_by(|left, right| left.source_id.cmp(&right.source_id));
  assets.sort_by(|left, right| left.source_key.cmp(&right.source_key));
  directories.sort();
  directories.dedup();
  let title = unwrapped_root_dir
    .clone()
    .filter(|name| !name.trim().is_empty())
    .unwrap_or_else(|| "OKF bundle".to_string());
  Ok(DecodedWorkspace {
    format: WorkspaceImportFormat::OkfBundle,
    title,
    workspace_tags: Vec::new(),
    documents,
    assets,
    directories,
    unwrapped_root_dir,
    homepage_source_id: None,
    space_key: None,
    omitted_counts: DecodedOmittedObjectCounts {
      excluded_entries,
      ..DecodedOmittedObjectCounts::default()
    },
    diagnostics: Vec::new(),
  })
}

pub(crate) fn extract_validated_assets(
  path: &Path,
  dest_dir: &Path,
  requested_keys: &HashSet<String>,
  limits: WorkspaceImportLimits,
) -> Result<Vec<ExtractedArchiveAsset>, WorkspaceImportDiagnostic> {
  extract_validated_assets_from_archive(path, dest_dir, requested_keys, true, limits.archive())
    .map_err(|error| error.diagnostic())
}

fn invalid(message: &'static str) -> WorkspaceImportDiagnostic {
  WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid, message)
}
