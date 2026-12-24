// SPDX-License-Identifier: AGPL-3.0-or-later
//! Pure streaming decoder for Notion Workspace ZIP exports.
//!
//! Supports both official Notion export flavors without loading whole archives
//! or binary assets into RAM:
//! - **HTML ZIP:** `.html`/`.htm` pages (including database pages carrying
//!   `<table class="collection-content">`) plus companion asset directories.
//! - **Markdown & CSV ZIP:** `.md`/`.markdown` pages, `.csv` database tables
//!   (deduplicating Notion's paired `<Name> <id>.csv` vs `<Name> <id>_all.csv`
//!   files in favor of the complete `_all.csv` table), and per-row `.md`
//!   bodies inside matching subfolders.
//!
//! Handles both flat Notion ZIPs and Notion's default double-zipped wrapper
//! (`Export-<uuid>.zip` inside an outer ZIP) through
//! [`crate::archive::open_or_unwrap_depth1_zip`] under one shared archive budget.
//! Semantic HTML/CSV/Markdown conversion and Database projection stay in
//! `myoxus-application`.

use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::archive::{normalize_bundle_entries, open_or_unwrap_depth1_zip, percent_decode_utf8_fallback};
use crate::{
  DecodedAsset, DecodedDocument, DecodedDocumentContent, DecodedOmittedObjectCounts, DecodedWorkspace,
  WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode, WorkspaceImportFormat, WorkspaceImportLimits,
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NotionEntryKind {
  Html,
  Markdown,
  Csv,
  Asset,
}

fn classify_entry_kind(path: &str) -> NotionEntryKind {
  let lower = path.to_ascii_lowercase();
  if lower.ends_with(".html") || lower.ends_with(".htm") {
    NotionEntryKind::Html
  } else if lower.ends_with(".md") || lower.ends_with(".markdown") {
    NotionEntryKind::Markdown
  } else if lower.ends_with(".csv") {
    NotionEntryKind::Csv
  } else {
    NotionEntryKind::Asset
  }
}

fn parent_directory(path: &str) -> &str {
  path.rsplit_once('/').map_or("", |(dir, _)| dir)
}

fn leaf_name(path: &str) -> &str {
  path.rsplit('/').next().unwrap_or(path)
}

/// Strip a known Notion document extension (`.html`, `.htm`, `.md`,
/// `.markdown`, `.csv`) from `leaf`, preserving case of the remaining stem.
fn strip_document_extension(leaf: &str) -> &str {
  let lower = leaf.to_ascii_lowercase();
  for ext in [".markdown", ".html", ".htm", ".csv", ".md"] {
    if lower.ends_with(ext) {
      return &leaf[..leaf.len() - ext.len()];
    }
  }
  leaf
}

/// Split a Notion stem into `(display_prefix, Some(notion_id))` when the
/// stem ends with Notion's standard 32-character hexadecimal page/database
/// identifier (or hyphenated 36-char UUID) preceded by a space or `%20`.
///
/// Guards every slice with `is_char_boundary` so multi-byte UTF-8 filenames
/// never panic, and preserves standalone hex-only filenames with no preceding
/// title prefix so display titles never collapse to an empty string.
pub(crate) fn strip_notion_id_suffix(stem: &str) -> (&str, Option<&str>) {
  let trimmed = stem.trim_end();
  for id_len in [32_usize, 36_usize] {
    if trimmed.len() <= id_len {
      continue;
    }
    let split_at = trimmed.len() - id_len;
    if !trimmed.is_char_boundary(split_at) {
      continue;
    }
    let id_candidate = &trimmed[split_at..];
    let valid_id = if id_len == 32 {
      id_candidate.bytes().all(|b| b.is_ascii_hexdigit())
    } else {
      is_hyphenated_uuid(id_candidate)
    };
    if !valid_id {
      continue;
    }
    let before = &trimmed[..split_at];
    let stripped_before = if let Some(prefix) = before.strip_suffix(' ') {
      Some(prefix.trim_end())
    } else if before.len() >= 3 && before.as_bytes()[before.len() - 3..].eq_ignore_ascii_case(b"%20") {
      Some(before[..before.len() - 3].trim_end())
    } else {
      None
    };
    if let Some(prefix) = stripped_before
      && !prefix.is_empty()
    {
      return (prefix, Some(id_candidate));
    }
  }
  (trimmed, None)
}

fn is_hyphenated_uuid(value: &str) -> bool {
  let bytes = value.as_bytes();
  if bytes.len() != 36 {
    return false;
  }
  for (idx, &b) in bytes.iter().enumerate() {
    if matches!(idx, 8 | 13 | 18 | 23) {
      if b != b'-' {
        return false;
      }
    } else if !b.is_ascii_hexdigit() {
      return false;
    }
  }
  true
}

/// Canonical stem for a Notion document entry: strips the extension and, for
/// Notion's complete database tables (`*_all.csv`), strips the trailing `_all`
/// marker so titles and companion folder names match `<Name> <id>/`.
fn canonical_document_stem(path: &str, kind: NotionEntryKind) -> &str {
  let stem = strip_document_extension(leaf_name(path));
  if kind == NotionEntryKind::Csv && stem.len() > 4 && stem.as_bytes()[stem.len() - 4..].eq_ignore_ascii_case(b"_all") {
    return &stem[..stem.len() - 4];
  }
  stem
}

fn display_title_from_path(path: &str, kind: NotionEntryKind) -> String {
  let stem = canonical_document_stem(path, kind);
  let decoded = percent_decode_utf8_fallback(stem);
  let (stripped, _) = strip_notion_id_suffix(&decoded);
  let trimmed = stripped.trim();
  if trimmed.is_empty() {
    "Untitled".to_string()
  } else {
    trimmed.to_string()
  }
}

fn workspace_title_from_root(unwrapped_root_dir: Option<&str>) -> String {
  let Some(root) = unwrapped_root_dir else {
    return "Notion workspace".to_string();
  };
  let decoded = percent_decode_utf8_fallback(root);
  let trimmed = decoded.trim();
  if trimmed.is_empty()
    || trimmed.eq_ignore_ascii_case("export")
    || trimmed.eq_ignore_ascii_case("private & shared")
    || is_synthetic_export_dir(trimmed)
  {
    return "Notion workspace".to_string();
  }
  let (stripped, _) = strip_notion_id_suffix(trimmed);
  let title = stripped.trim();
  if title.is_empty() || is_synthetic_export_dir(title) {
    "Notion workspace".to_string()
  } else {
    title.to_string()
  }
}

fn is_synthetic_export_dir(name: &str) -> bool {
  let lower = name.to_ascii_lowercase();
  let Some(rest) = lower
    .strip_prefix("exportblock-")
    .or_else(|| lower.strip_prefix("export-"))
  else {
    return false;
  };
  let core = match rest.rsplit_once("-part-") {
    Some((prefix, part)) if !part.is_empty() && part.bytes().all(|b| b.is_ascii_digit()) => prefix,
    _ => rest,
  };
  !core.is_empty() && core.bytes().all(|b| b.is_ascii_hexdigit() || b == b'-')
}

/// Identify filtered Notion `.csv` view files superseded by a sibling
/// `*_all.csv` complete table in the exact same directory.
fn superseded_csv_paths(entries: &[crate::archive::ArchiveEntry]) -> HashSet<String> {
  let mut superseded = HashSet::new();
  for entry in entries {
    if entry.directory {
      continue;
    }
    let lower = entry.name.to_ascii_lowercase();
    if let Some(prefix) = lower.strip_suffix("_all.csv") {
      if !prefix.is_empty() && !prefix.ends_with('/') {
        superseded.insert(format!("{prefix}.csv"));
      }
    }
  }
  superseded
}

/// Resolve deterministic `parent_source_id` links for documents stored inside
/// Notion companion folders (`<Page> <id>/Child.html`, `<Page>/Child.md`, or
/// `<Database> <id>/Row.md`).
///
/// Parent lookups strictly cross one directory level upward, so parent-child
/// graphs are guaranteed acyclic. Ambiguous folder names (two sibling pages
/// sharing the same stripped title) remain unlinked rather than guessing.
fn assign_parent_hierarchy(documents: &mut [DecodedDocument], kinds: &[NotionEntryKind]) {
  let mut exact_stem_owners: HashMap<(String, String), Vec<usize>> = HashMap::new();
  let mut notion_id_owners: HashMap<(String, String), Vec<usize>> = HashMap::new();
  let mut stripped_title_owners: HashMap<(String, String), Vec<usize>> = HashMap::new();

  for (idx, (doc, &kind)) in documents.iter().zip(kinds.iter()).enumerate() {
    let dir_key = parent_directory(&doc.source_id).to_ascii_lowercase();
    let stem = canonical_document_stem(&doc.source_id, kind);
    let stem_lower = stem.to_ascii_lowercase();
    exact_stem_owners
      .entry((dir_key.clone(), stem_lower.clone()))
      .or_default()
      .push(idx);
    let decoded_stem = percent_decode_utf8_fallback(stem);
    let decoded_stem_lower = decoded_stem.to_ascii_lowercase();
    if decoded_stem_lower != stem_lower {
      exact_stem_owners
        .entry((dir_key.clone(), decoded_stem_lower))
        .or_default()
        .push(idx);
    }

    let (stripped, maybe_id) = strip_notion_id_suffix(&decoded_stem);
    if let Some(id) = maybe_id {
      let compact_id = id.replace('-', "").to_ascii_lowercase();
      notion_id_owners
        .entry((dir_key.clone(), compact_id))
        .or_default()
        .push(idx);
    }
    let stripped_lower = stripped.trim().to_ascii_lowercase();
    if !stripped_lower.is_empty() {
      stripped_title_owners
        .entry((dir_key, stripped_lower))
        .or_default()
        .push(idx);
    }
  }

  let source_ids: Vec<String> = documents.iter().map(|d| d.source_id.clone()).collect();
  for doc in documents.iter_mut() {
    let doc_dir = parent_directory(&doc.source_id);
    if doc_dir.is_empty() {
      continue;
    }
    let grandparent_key = parent_directory(doc_dir).to_ascii_lowercase();
    let folder_leaf = leaf_name(doc_dir);
    let folder_lower = folder_leaf.to_ascii_lowercase();
    let folder_decoded = percent_decode_utf8_fallback(folder_leaf);
    let folder_decoded_lower = folder_decoded.to_ascii_lowercase();
    let (folder_stripped, folder_id) = strip_notion_id_suffix(&folder_decoded);

    let resolved_owner = pick_unique_owner(exact_stem_owners.get(&(grandparent_key.clone(), folder_lower)))
      .or_else(|| pick_unique_owner(exact_stem_owners.get(&(grandparent_key.clone(), folder_decoded_lower))))
      .or_else(|| {
        if let Some(id) = folder_id {
          // A folder carrying an explicit Notion ID must match that exact ID
          // and never fall back to a different sibling sharing the title.
          let compact = id.replace('-', "").to_ascii_lowercase();
          pick_unique_owner(notion_id_owners.get(&(grandparent_key.clone(), compact)))
        } else {
          let key = folder_stripped.trim().to_ascii_lowercase();
          pick_unique_owner(stripped_title_owners.get(&(grandparent_key, key)))
        }
      });

    if let Some(owner_idx) = resolved_owner {
      let parent_id = &source_ids[owner_idx];
      if parent_id != &doc.source_id {
        doc.parent_source_id = Some(parent_id.clone());
      }
    }
  }
}

fn pick_unique_owner(candidates: Option<&Vec<usize>>) -> Option<usize> {
  let list = candidates?;
  if list.len() == 1 { Some(list[0]) } else { None }
}

pub(crate) fn decode_notion_zip(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
  let resolved = open_or_unwrap_depth1_zip(path, limits.archive()).map_err(|error| error.diagnostic())?;
  let effective_limits = resolved.limits();
  let (entries, unwrapped_root_dir, mut excluded_entries) =
    normalize_bundle_entries(resolved.index().entries.clone()).map_err(|error| error.diagnostic())?;

  let superseded_csvs = superseded_csv_paths(&entries);
  let mut omitted_csv_duplicates = 0_usize;

  let file = File::open(resolved.path()).map_err(|_| invalid("Notion workspace ZIP source cannot be opened"))?;
  let mut archive =
    zip::ZipArchive::new(file).map_err(|_| invalid("Notion workspace source is not a valid ZIP archive"))?;

  let mut documents = Vec::new();
  const MAX_RETAINED_NOTION_BODY_BYTES: u64 = 512 * 1024 * 1024;
  let mut document_kinds = Vec::new();
  let mut assets = Vec::new();
  let mut directories = BTreeSet::new();
  let mut total_asset_bytes = 0_u64;
  let mut total_retained_doc_bytes = 0_u64;

  for entry in entries {
    if entry.directory {
      if !entry.name.is_empty() {
        directories.insert(entry.name);
      }
      continue;
    }

    let kind = classify_entry_kind(&entry.name);
    if kind == NotionEntryKind::Csv && superseded_csvs.contains(&entry.name.to_ascii_lowercase()) {
      omitted_csv_duplicates = omitted_csv_duplicates.saturating_add(1);
      excluded_entries = excluded_entries.saturating_add(1);
      continue;
    }

    record_ancestor_directories(&entry.name, &mut directories);

    let mut source = archive
      .by_name(&entry.archive_name)
      .map_err(|_| invalid("Notion workspace ZIP entry cannot be opened"))?;

    match kind {
      NotionEntryKind::Html | NotionEntryKind::Markdown | NotionEntryKind::Csv => {
        if documents.len() >= limits.max_documents {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Notion workspace archive exceeds the configured document limit",
          ));
        }
        let max_doc = limits.max_document_bytes.min(effective_limits.max_entry_bytes);
        if entry.size_bytes > max_doc {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "Notion workspace document exceeds the configured document byte limit",
          ));
        }
        if total_retained_doc_bytes.saturating_add(entry.size_bytes) > MAX_RETAINED_NOTION_BODY_BYTES {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Notion workspace archive exceeds the retained document body byte limit",
          ));
        }
        // Bound read strictly by declared `entry.size_bytes` as well as `max_doc`
        // so spoofed ZIP metadata cannot amplify deflate decompression into RAM.
        let cap = entry.size_bytes.min(max_doc).saturating_add(1);
        let mut bytes = Vec::with_capacity(usize::try_from(entry.size_bytes.min(1024 * 1024)).unwrap_or(0));
        (&mut source)
          .take(cap)
          .read_to_end(&mut bytes)
          .map_err(|_| invalid("Notion workspace document cannot be read"))?;
        if bytes.len() as u64 > max_doc {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "Notion workspace document exceeds the configured document byte limit",
          ));
        }
        if bytes.len() as u64 != entry.size_bytes {
          return Err(invalid(
            "Notion workspace document size does not match declared archive metadata",
          ));
        }
        total_retained_doc_bytes = total_retained_doc_bytes.saturating_add(bytes.len() as u64);
        if total_retained_doc_bytes > MAX_RETAINED_NOTION_BODY_BYTES {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Notion workspace archive exceeds the retained document body byte limit",
          ));
        }
        if bytes.contains(&0) {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "Notion workspace document contains NUL bytes",
          ));
        }
        std::str::from_utf8(&bytes).map_err(|_| {
          WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "Notion workspace document is not valid UTF-8",
          )
        })?;

        let content = match kind {
          NotionEntryKind::Html => DecodedDocumentContent::HtmlUtf8(bytes),
          NotionEntryKind::Markdown => DecodedDocumentContent::MarkdownUtf8(bytes),
          NotionEntryKind::Csv => DecodedDocumentContent::CsvUtf8(bytes),
          NotionEntryKind::Asset => unreachable!(),
        };
        documents.push(DecodedDocument {
          title: display_title_from_path(&entry.name, kind),
          order: entry.name.clone(),
          source_id: entry.name,
          mode: "page".to_string(),
          parent_source_id: None,
          created_at_ms: None,
          is_trashed: false,
          tags: Vec::new(),
          content,
        });
        document_kinds.push(kind);
      }
      NotionEntryKind::Asset => {
        if assets.len() >= limits.max_assets {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Notion workspace archive exceeds the configured asset count limit",
          ));
        }
        if entry.size_bytes > effective_limits.max_entry_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit,
            "Notion workspace asset exceeds the configured entry byte limit",
          ));
        }
        if total_asset_bytes.saturating_add(entry.size_bytes) > limits.max_asset_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Notion workspace archive exceeds the configured total asset byte limit",
          ));
        }
        // Cap streaming reads at `entry.size_bytes + 1` so a spoofed ZIP header
        // cannot force gigabytes of deflate expansion before failing closed.
        let max_asset = entry.size_bytes.min(effective_limits.max_entry_bytes);
        let cap = max_asset.saturating_add(1);
        let mut limited = (&mut source).take(cap);
        let mut hasher = Sha256::new();
        let mut buffer = [0_u8; 64 * 1024];
        let mut actual_size = 0_u64;
        loop {
          let read = limited
            .read(&mut buffer)
            .map_err(|_| invalid("Notion workspace asset cannot be read"))?;
          if read == 0 {
            break;
          }
          actual_size = actual_size.saturating_add(read as u64);
          if actual_size > max_asset {
            return Err(invalid(
              "Notion workspace asset size does not match declared archive metadata",
            ));
          }
          hasher.update(&buffer[..read]);
        }
        if actual_size != entry.size_bytes {
          return Err(invalid(
            "Notion workspace asset size does not match declared archive metadata",
          ));
        }
        total_asset_bytes = total_asset_bytes.saturating_add(actual_size);
        if total_asset_bytes > limits.max_asset_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "Notion workspace archive exceeds the configured total asset byte limit",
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
  }

  if documents.is_empty() {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "Notion workspace ZIP must contain at least one HTML, Markdown, or CSV document",
    ));
  }

  assign_parent_hierarchy(&mut documents, &document_kinds);
  assets.sort_by(|left, right| left.source_key.cmp(&right.source_key));

  let mut diagnostics = Vec::new();
  if omitted_csv_duplicates > 0 {
    diagnostics.push(WorkspaceImportDiagnostic::informational(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultEntriesExcluded,
      format!(
        "{omitted_csv_duplicates} filtered Notion CSV view duplicate(s) were omitted in favor of complete *_all.csv tables"
      ),
    ));
  }

  Ok(DecodedWorkspace {
    format: WorkspaceImportFormat::NotionZip,
    title: workspace_title_from_root(unwrapped_root_dir.as_deref()),
    workspace_tags: Vec::new(),
    documents,
    assets,
    directories: directories.into_iter().collect(),
    unwrapped_root_dir,
    homepage_source_id: None,
    space_key: None,
    omitted_counts: DecodedOmittedObjectCounts {
      excluded_entries,
      ..DecodedOmittedObjectCounts::default()
    },
    diagnostics,
  })
}

fn record_ancestor_directories(path: &str, directories: &mut BTreeSet<String>) {
  let mut current = parent_directory(path);
  while !current.is_empty() {
    directories.insert(current.to_string());
    current = parent_directory(current);
  }
}

fn invalid(message: &'static str) -> WorkspaceImportDiagnostic {
  WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid, message)
}

#[cfg(test)]
mod tests {
  use std::collections::HashSet;
  use std::io::{Cursor, Write};
  use std::path::{Path, PathBuf};

  use zip::write::SimpleFileOptions;

  use super::*;
  use crate::WorkspaceDecoder;

  fn build_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
      for (name, bytes) in entries {
        writer.start_file(*name, opts).expect("start zip entry");
        writer.write_all(bytes).expect("write zip bytes");
      }
      writer.finish().expect("finish zip");
    }
    cursor.into_inner()
  }

  fn write_temp(bytes: &[u8]) -> tempfile::NamedTempFile {
    let mut file = tempfile::NamedTempFile::new().expect("temp file");
    file.write_all(bytes).expect("write temp file");
    file.flush().expect("flush temp file");
    file
  }

  fn fixture(name: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures").join(name)
  }

  #[test]
  fn strips_trailing_32_hex_and_uuid_notion_ids_cleanly() {
    assert_eq!(
      strip_notion_id_suffix("Product Handbook 0123456789abcdef0123456789abcdef"),
      ("Product Handbook", Some("0123456789abcdef0123456789abcdef"))
    );
    assert_eq!(
      strip_notion_id_suffix("Roadmap 12345678-1234-4234-8234-123456789abc"),
      ("Roadmap", Some("12345678-1234-4234-8234-123456789abc"))
    );
    // Standalone 32-hex filename without preceding title prefix is preserved.
    assert_eq!(
      strip_notion_id_suffix("0123456789abcdef0123456789abcdef"),
      ("0123456789abcdef0123456789abcdef", None)
    );
    assert_eq!(
      display_title_from_path(
        "Roadmap/Tasks%20Board a1b2c3d4e5f60718293a4b5c6d7e8f90_all.csv",
        NotionEntryKind::Csv,
      ),
      "Tasks Board"
    );
  }

  #[test]
  fn decodes_html_zip_fixture_including_depth1_export_wrapper_hierarchy_and_assets() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let path = fixture("notion-workspace-html-valid.zip");
    let decoded = decoder
      .decode_path_as(&path, Some(WorkspaceImportFormat::NotionZip))
      .expect("decode synthetic Notion HTML ZIP fixture");

    assert_eq!(decoded.format, WorkspaceImportFormat::NotionZip);
    assert_eq!(decoded.title, "Notion workspace");
    assert_eq!(decoded.documents.len(), 6);
    assert_eq!(decoded.assets.len(), 2);

    let handbook = decoded
      .documents
      .iter()
      .find(|d| d.title == "Product Handbook")
      .expect("Product Handbook root page");
    assert!(matches!(handbook.content, DecodedDocumentContent::HtmlUtf8(_)));
    assert_eq!(handbook.parent_source_id, None);

    let arch = decoded
      .documents
      .iter()
      .find(|d| d.title == "Architecture Overview")
      .expect("Architecture Overview nested page");
    assert_eq!(arch.parent_source_id.as_deref(), Some(handbook.source_id.as_str()));

    let roadmap = decoded
      .documents
      .iter()
      .find(|d| d.title == "Roadmap Tasks")
      .expect("Roadmap Tasks database page");
    let row_doc = decoded
      .documents
      .iter()
      .find(|d| d.title == "Ship Importer")
      .expect("Ship Importer row page");
    assert_eq!(row_doc.parent_source_id.as_deref(), Some(roadmap.source_id.as_str()));

    // Verify single-pass asset extraction matches decoded asset keys & hashes.
    let dest = tempfile::tempdir().expect("asset dest");
    let keys: HashSet<String> = decoded.assets.iter().map(|a| a.source_key.clone()).collect();
    let extracted = decoder
      .extract_validated_assets_as(&path, Some(WorkspaceImportFormat::NotionZip), dest.path(), &keys)
      .expect("extract Notion HTML assets");
    assert_eq!(extracted.len(), 2);
    for asset in &decoded.assets {
      let item = extracted
        .iter()
        .find(|e| e.source_key == asset.source_key)
        .expect("matching extracted asset");
      assert_eq!(item.size_bytes, asset.size_bytes);
      assert_eq!(item.content_hash, asset.content_hash);
    }
  }

  #[test]
  fn decodes_markdown_csv_fixture_with_all_csv_deduplication_and_unicode_titles() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());
    let path = fixture("notion-workspace-markdown-csv-valid.zip");
    let decoded = decoder
      .decode_path_as(&path, Some(WorkspaceImportFormat::NotionZip))
      .expect("decode synthetic Notion Markdown+CSV ZIP fixture");

    assert_eq!(decoded.format, WorkspaceImportFormat::NotionZip);
    // 2 wiki markdown pages + 2 `_all.csv` databases + 2 row markdown bodies = 6 docs
    // (2 filtered `.csv` duplicates omitted!).
    assert_eq!(decoded.documents.len(), 6);
    assert_eq!(decoded.assets.len(), 1);
    assert_eq!(decoded.omitted_counts.excluded_entries, 2);
    assert!(decoded.diagnostics.iter().any(|d| {
      d.code == WorkspaceImportDiagnosticCode::MixWorkspaceImportVaultEntriesExcluded
        && d.message.contains("2 filtered Notion CSV view duplicate(s)")
    }));

    assert!(
      decoded
        .documents
        .iter()
        .filter(|d| matches!(d.content, DecodedDocumentContent::CsvUtf8(_)))
        .all(|d| d.source_id.ends_with("_all.csv")),
      "only complete *_all.csv tables should be retained when paired duplicates exist"
    );

    let sprint_csv = decoded
      .documents
      .iter()
      .find(|d| d.title == "Sprint Tracker" && matches!(d.content, DecodedDocumentContent::CsvUtf8(_)))
      .expect("Sprint Tracker _all.csv");
    let sprint_row = decoded
      .documents
      .iter()
      .find(|d| d.title == "Migrate Docs")
      .expect("Migrate Docs row body");
    assert_eq!(
      sprint_row.parent_source_id.as_deref(),
      Some(sprint_csv.source_id.as_str())
    );

    let onboarding = decoded
      .documents
      .iter()
      .find(|d| d.title == "Onboarding Guide")
      .expect("Onboarding Guide nested page");
    assert!(
      onboarding
        .parent_source_id
        .as_deref()
        .is_some_and(|p| p.starts_with("Engineering Wiki")),
      "nested markdown page links to parent page"
    );
  }

  #[test]
  fn handles_unicode_percent_encoded_names_and_rejects_corrupt_oversized_and_non_utf8_archives() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    // Unicode + percent-encoded filename + depth-1 wrapper.
    let inner = build_zip(&[
      (
        "My Team/Überblick%20%26%20Straße aabbccdd00112233445566778899aabb.md",
        "# Überblick\n\nHallo Welt.\n".as_bytes(),
      ),
      (
        "My Team/Überblick%20%26%20Straße aabbccdd00112233445566778899aabb/Unterseite 00112233445566778899aabbccddeeff.md",
        "# Unterseite\n".as_bytes(),
      ),
      ("My Team/assets/bild.png", b"\x89PNG\r\n\x1a\npngdata"),
    ]);
    let outer = build_zip(&[("Export-nested-unicode.zip", &inner)]);
    let unicode_file = write_temp(&outer);
    let decoded = decoder
      .decode_path_as(unicode_file.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect("decode unicode depth-1 archive");
    assert_eq!(decoded.title, "My Team");
    assert_eq!(decoded.documents.len(), 2);
    let root = decoded
      .documents
      .iter()
      .find(|d| d.title == "Überblick & Straße")
      .expect("decoded Unicode title");
    let child = decoded
      .documents
      .iter()
      .find(|d| d.title == "Unterseite")
      .expect("child doc");
    assert_eq!(child.parent_source_id.as_deref(), Some(root.source_id.as_str()));

    // Non-UTF-8 document fails closed.
    let bad_utf8 = write_temp(&build_zip(&[(
      "Broken 0123456789abcdef0123456789abcdef.html",
      &[0xFF, 0xFE, 0x80],
    )]));
    assert_eq!(
      decoder
        .decode_path_as(bad_utf8.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("invalid UTF-8 must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
    );

    // Assets-only archive with zero documents fails closed.
    let no_docs = write_temp(&build_zip(&[("only-image.png", b"\x89PNG\r\n\x1a\n")]));
    assert_eq!(
      decoder
        .decode_path_as(no_docs.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("zero-doc Notion ZIP must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported
    );

    // Oversized document fails closed against `max_document_bytes`.
    let big_doc = write_temp(&build_zip(&[(
      "Huge 0123456789abcdef0123456789abcdef.md",
      &vec![b'a'; 2048],
    )]));
    let tight_decoder = WorkspaceDecoder::new(WorkspaceImportLimits {
      max_document_bytes: 1024,
      ..WorkspaceImportLimits::default()
    });
    assert_eq!(
      tight_decoder
        .decode_path_as(big_doc.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("oversized document must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
    );

    // Raw NUL byte in UTF-8 Notion document fails closed before SQL persistence.
    let nul_doc = write_temp(&build_zip(&[(
      "Nul 0123456789abcdef0123456789abcdef.md",
      b"# Title\0With Nul\n",
    )]));
    assert_eq!(
      decoder
        .decode_path_as(nul_doc.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("raw NUL byte in Notion document must fail closed")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid
    );

    // Corrupt ZIP fails closed.
    let corrupt = write_temp(b"PK\x03\x04corrupt-truncated-zip");
    assert_eq!(
      decoder
        .decode_path_as(corrupt.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("corrupt ZIP must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );
  }

  #[test]
  fn handles_multibyte_utf8_boundaries_percent20_ids_nul_bytes_and_synthetic_export_roots() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    // Multi-byte UTF-8 names where `len - 4`, `len - 32`, and `len - 36` land
    // inside multi-byte characters must never panic.
    let multibyte = write_temp(&build_zip(&[
      ("Größe.csv", b"Name\nA\n"),
      ("日本語.csv", b"Name\nB\n"),
      ("€ 111111111111111111111111111111.md", b"# Euro 34 bytes\n"),
      ("€ 1111111111111111111111111111111111.md", b"# Euro 38 bytes\n"),
    ]));
    let decoded = decoder
      .decode_path_as(multibyte.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect("multibyte filenames decode without panic");
    assert_eq!(decoded.documents.len(), 4);
    assert!(decoded.documents.iter().any(|d| d.title == "Größe"));
    assert!(decoded.documents.iter().any(|d| d.title == "日本語"));

    // `%20` directly before trailing 32-hex / UUID IDs, `%00` NUL safety, and
    // `ExportBlock-<uuid>-Part-1` synthetic wrapper root fallback.
    let encoded_zip = write_temp(&build_zip(&[
      (
        "ExportBlock-a1b2c3d4-0000-4000-8000-000000000001-Part-1/Product%20Handbook%2011111111111111111111111111111111.html",
        b"<h1>Product Handbook</h1>",
      ),
      (
        "ExportBlock-a1b2c3d4-0000-4000-8000-000000000001-Part-1/Product%20Handbook/Sub%20Page%2022222222222222222222222222222222.html",
        b"<h1>Sub Page</h1>",
      ),
      (
        "ExportBlock-a1b2c3d4-0000-4000-8000-000000000001-Part-1/Tasks%20Board%20a1b2c3d4e5f60718293a4b5c6d7e8f90_all.csv",
        b"Name\nShip\n",
      ),
      (
        "ExportBlock-a1b2c3d4-0000-4000-8000-000000000001-Part-1/Safe%00Title%2033333333333333333333333333333333.md",
        b"# Safe\n",
      ),
    ]));
    let decoded = decoder
      .decode_path_as(encoded_zip.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect("percent-encoded IDs decode cleanly");
    assert_eq!(decoded.title, "Notion workspace");
    let handbook = decoded
      .documents
      .iter()
      .find(|d| d.title == "Product Handbook")
      .expect("stripped %20 32-hex ID from Product Handbook");
    let sub = decoded
      .documents
      .iter()
      .find(|d| d.title == "Sub Page")
      .expect("stripped %20 32-hex ID from Sub Page");
    assert_eq!(sub.parent_source_id.as_deref(), Some(handbook.source_id.as_str()));
    assert!(decoded.documents.iter().any(|d| d.title == "Tasks Board"));
    let safe_title = decoded
      .documents
      .iter()
      .find(|d| d.source_id.contains("Safe%00Title"))
      .expect("NUL-safe title doc");
    assert!(!safe_title.title.contains('\0'), "decoded title must never contain NUL");
    assert_eq!(safe_title.title, "Safe%00Title");
  }

  #[test]
  fn handles_all_csv_edge_cases_hierarchy_guards_metadata_exclusion_and_limits() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    // 1. `_all.csv` edge cases + OS metadata exclusion + hierarchy ambiguity/ID mismatch guards.
    let edge_zip = write_temp(&build_zip(&[
      ("_all.csv", b"Col\n1\n"),
      ("Solo_all.csv", b"Col\n2\n"),
      ("Sub/Board 11111111111111111111111111111111.CSV", b"Col\nfiltered\n"),
      ("Sub/Board 11111111111111111111111111111111_ALL.CSV", b"Col\nfull\n"),
      // Explicit folder ID `9999...` must NOT attach to sibling `Roadmap 1111...`.
      ("Roadmap 11111111111111111111111111111111.html", b"<h1>Roadmap A</h1>"),
      (
        "Roadmap 99999999999999999999999999999999/Orphan 22222222222222222222222222222222.html",
        b"<h1>Orphan</h1>",
      ),
      // Ambiguous stripped sibling titles (`Dup`) leave `Dup/Child.html` unparented.
      ("Dup aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html", b"<h1>Dup 1</h1>"),
      ("Dup bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.html", b"<h1>Dup 2</h1>"),
      ("Dup/Child cccccccccccccccccccccccccccccccc.html", b"<h1>Child</h1>"),
      // Markdown page and CSV sharing the exact same stem leave child unparented.
      ("Shared dddddddddddddddddddddddddddddddd.md", b"# Shared\n"),
      ("Shared dddddddddddddddddddddddddddddddd_all.csv", b"Name\nX\n"),
      (
        "Shared dddddddddddddddddddddddddddddddd/Item eeeeeeeeeeeeeeeeeeeeeeeeeeeeeeee.md",
        b"# Item\n",
      ),
      // OS metadata & dot-paths are excluded and counted cleanly.
      (".DS_Store", b"junk"),
      ("__MACOSX/._Page.html", b"junk"),
      (".obsidian/app.json", b"{}"),
    ]));
    let decoded = decoder
      .decode_path_as(edge_zip.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect("edge-case archive decodes");
    assert!(decoded.documents.iter().any(|d| d.source_id == "_all.csv"));
    assert!(
      decoded
        .documents
        .iter()
        .any(|d| d.source_id == "Solo_all.csv" && d.title == "Solo")
    );
    assert!(
      !decoded
        .documents
        .iter()
        .any(|d| d.source_id.ends_with(".CSV") && !d.source_id.ends_with("_ALL.CSV"))
    );
    assert!(
      decoded
        .documents
        .iter()
        .any(|d| d.source_id.ends_with("_ALL.CSV") && d.title == "Board")
    );
    for unparented in ["Orphan", "Child", "Item"] {
      let doc = decoded
        .documents
        .iter()
        .find(|d| d.title == unparented)
        .unwrap_or_else(|| panic!("missing doc {unparented}"));
      assert_eq!(doc.parent_source_id, None, "{unparented} must not misparent");
    }
    // 3 dot/OS entries + 1 superseded filtered CSV = 4 excluded entries.
    assert_eq!(decoded.omitted_counts.excluded_entries, 4);
    for diag in &decoded.diagnostics {
      assert!(!diag.message.contains("Board"), "diagnostics must stay content-free");
      assert!(diag.context.is_none());
    }

    // 2. Depth-2 nested ZIP fails closed.
    let d2 = build_zip(&[("Page.html", b"<h1>Too deep</h1>")]);
    let d1 = build_zip(&[("inner-2.zip", &d2)]);
    let d0 = write_temp(&build_zip(&[("inner-1.zip", &d1)]));
    assert_eq!(
      decoder
        .decode_path_as(d0.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("depth-2 must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );

    // 3. `max_documents`, `max_assets`, and `max_asset_bytes` limits fail closed.
    let two_docs = write_temp(&build_zip(&[("a.md", b"# A\n"), ("b.md", b"# B\n")]));
    assert_eq!(
      WorkspaceDecoder::new(WorkspaceImportLimits {
        max_documents: 1,
        ..WorkspaceImportLimits::default()
      })
      .decode_path_as(two_docs.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect_err("max_documents exceeded")
      .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit
    );

    let two_assets = write_temp(&build_zip(&[
      ("a.md", b"# A\n"),
      ("x.png", b"12345678"),
      ("y.png", b"12345678"),
    ]));
    assert_eq!(
      WorkspaceDecoder::new(WorkspaceImportLimits {
        max_assets: 1,
        ..WorkspaceImportLimits::default()
      })
      .decode_path_as(two_assets.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect_err("max_assets exceeded")
      .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit
    );
    assert_eq!(
      WorkspaceDecoder::new(WorkspaceImportLimits {
        max_asset_bytes: 10,
        ..WorkspaceImportLimits::default()
      })
      .decode_path_as(two_assets.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect_err("max_asset_bytes exceeded")
      .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit
    );

    // 4. Spoofed ZIP uncompressed size header (declaring 4 bytes on a 1024-byte
    // deflate stream) fails closed immediately without amplifying into RAM.
    let mut spoofed = build_zip(&[("Spoof.md", &vec![b'x'; 1024])]);
    let old_size = 1024_u32.to_le_bytes();
    let fake_size = 4_u32.to_le_bytes();
    let mut patched = 0;
    for i in 0..spoofed.len().saturating_sub(4) {
      if spoofed[i..i + 4] == old_size {
        spoofed[i..i + 4].copy_from_slice(&fake_size);
        patched += 1;
      }
    }
    assert!(patched >= 2, "expected local + central directory size headers");
    let spoofed_file = write_temp(&spoofed);
    assert_eq!(
      decoder
        .decode_path_as(spoofed_file.path(), Some(WorkspaceImportFormat::NotionZip))
        .expect_err("spoofed uncompressed size must fail")
        .code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid
    );
  }
}
