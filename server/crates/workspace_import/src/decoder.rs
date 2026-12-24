// SPDX-License-Identifier: AGPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{Read, Write};
use std::path::Path;

use sha2::{Digest, Sha256};

use crate::{
  DecodedWorkspace, ExtractedArchiveAsset, PortableArchiveKind, WorkspaceImportDiagnostic,
  WorkspaceImportDiagnosticCode, WorkspaceImportFormat, WorkspaceImportLimits, detect_portable_archive_kind,
};

const SQLITE_MAGIC: &[u8; 16] = b"SQLite format 3\0";
const ZIP_MAGIC: &[u8; 4] = b"PK\x03\x04";
const GZIP_MAGIC: &[u8; 2] = b"\x1f\x8b";

pub fn detect_workspace_format(path: &Path) -> Result<WorkspaceImportFormat, WorkspaceImportDiagnostic> {
  detect_workspace_format_with_limits(path, WorkspaceImportLimits::default())
}

fn detect_workspace_format_with_limits(
  path: &Path,
  limits: WorkspaceImportLimits,
) -> Result<WorkspaceImportFormat, WorkspaceImportDiagnostic> {
  let mut file = File::open(path).map_err(|_| {
    WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "workspace import source cannot be opened",
    )
  })?;
  let mut header = [0_u8; 16];
  let read = file.read(&mut header).map_err(|_| {
    WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      "workspace import source cannot be inspected",
    )
  })?;
  if read >= SQLITE_MAGIC.len() && &header == SQLITE_MAGIC {
    return crate::sqlite::detect_sqlite_layout(path);
  }
  if read >= ZIP_MAGIC.len() && &header[..ZIP_MAGIC.len()] == ZIP_MAGIC {
    let file = File::open(path).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
        "workspace import archive cannot be opened",
      )
    })?;
    let mut archive = zip::ZipArchive::new(file).map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
        "workspace import source is not a valid ZIP archive",
      )
    })?;
    let index =
      crate::archive::inspect_zip_archive(&mut archive, limits.archive()).map_err(|error| error.diagnostic())?;
    return match detect_portable_archive_kind(&index.entry_names()) {
      PortableArchiveKind::Snapshot => Ok(WorkspaceImportFormat::SnapshotZip),
      PortableArchiveKind::SnapshotIncomplete => Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportSnapshotInvalid,
        "workspace snapshot archive is missing document snapshots",
      )),
      PortableArchiveKind::RawWorkspace | PortableArchiveKind::Unknown => Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
        "ZIP archive is not a supported workspace snapshot",
      )),
    };
  }
  Err(WorkspaceImportDiagnostic::blocking(
    WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
    "workspace import format is not supported",
  ))
}

/// Stateless decoder for one protected staged file. Format classification is
/// content-based; filename extensions are never consulted.
#[derive(Debug, Clone)]
pub struct WorkspaceDecoder {
  limits: WorkspaceImportLimits,
}

impl WorkspaceDecoder {
  pub const fn new(limits: WorkspaceImportLimits) -> Self {
    Self { limits }
  }

  /// Decode a bounded snapshot ZIP already loaded by a trusted blob owner.
  /// This shares file-import normalization and never materializes product data.
  pub fn decode_snapshot_bytes(&self, bytes: &[u8]) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
    if bytes.len() as u64 > self.limits.max_upload_bytes {
      return Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
        "workspace snapshot exceeds the configured upload limit",
      ));
    }
    let archive = crate::validate_snapshot_archive(bytes, self.limits.archive()).map_err(|error| error.diagnostic())?;
    let decoded = crate::snapshot::decode_archive(archive, self.limits)?;
    validate_document_index(&decoded)?;
    Ok(decoded)
  }

  pub fn decode_path(&self, path: impl AsRef<Path>) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
    self.decode_path_as(path, None)
  }

  /// Decode with an explicit source kind when content alone cannot distinguish
  /// two ZIP-based formats. Existing automatic detection remains unchanged.
  pub fn decode_path_as(
    &self,
    path: impl AsRef<Path>,
    selected_format: Option<WorkspaceImportFormat>,
  ) -> Result<DecodedWorkspace, WorkspaceImportDiagnostic> {
    let path = path.as_ref();
    let metadata = path.metadata().map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
        "workspace import source cannot be inspected",
      )
    })?;
    if metadata.len() > self.limits.max_upload_bytes {
      return Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
        "workspace import source exceeds the configured upload limit",
      ));
    }
    let format = match selected_format {
      Some(WorkspaceImportFormat::ObsidianZip) => {
        let mut header = [0_u8; 4];
        File::open(path)
          .and_then(|mut file| file.read_exact(&mut header))
          .map_err(|_| {
            WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
              "Obsidian source cannot be inspected as a ZIP archive",
            )
          })?;
        if &header != ZIP_MAGIC {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
            "selected Obsidian source is not a ZIP archive",
          ));
        }
        WorkspaceImportFormat::ObsidianZip
      }
      Some(WorkspaceImportFormat::OkfBundle) => {
        let mut header = [0_u8; 4];
        let read = File::open(path)
          .and_then(|mut file| file.read(&mut header))
          .map_err(|_| {
            WorkspaceImportDiagnostic::blocking(
              WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
              "OKF bundle source cannot be inspected as a ZIP or TAR.GZ archive",
            )
          })?;
        let is_zip = read >= ZIP_MAGIC.len() && &header[..ZIP_MAGIC.len()] == ZIP_MAGIC;
        let is_gzip = read >= GZIP_MAGIC.len() && &header[..GZIP_MAGIC.len()] == GZIP_MAGIC;
        if !is_zip && !is_gzip {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
            "selected OKF bundle source is neither a ZIP nor a gzip-compressed TAR archive",
          ));
        }
        WorkspaceImportFormat::OkfBundle
      }
      Some(WorkspaceImportFormat::NotionZip) => {
        ensure_zip_header(path, "Notion workspace")?;
        WorkspaceImportFormat::NotionZip
      }
      Some(WorkspaceImportFormat::ConfluenceZip) => {
        ensure_zip_header(path, "Confluence space")?;
        WorkspaceImportFormat::ConfluenceZip
      }
      Some(_) => {
        return Err(WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
          "explicit source selection is not supported for this workspace format",
        ));
      }
      None => detect_workspace_format_with_limits(path, self.limits)?,
    };
    let decoded = match format {
      WorkspaceImportFormat::SqliteV1 | WorkspaceImportFormat::SqliteDocStorage => {
        if metadata.len() > self.limits.max_sqlite_bytes {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportUploadLimit,
            "workspace SQLite source exceeds the configured byte limit",
          ));
        }
        crate::sqlite::decode_sqlite(path, self.limits)
      }
      WorkspaceImportFormat::SnapshotZip => crate::snapshot::decode_snapshot(path, self.limits),
      WorkspaceImportFormat::ObsidianZip => crate::obsidian::decode_vault(path, self.limits),
      WorkspaceImportFormat::OkfBundle => crate::okf_archive::decode_bundle(path, self.limits),
      WorkspaceImportFormat::NotionZip => crate::notion::decode_notion_zip(path, self.limits),
      WorkspaceImportFormat::ConfluenceZip => crate::confluence::decode_confluence_zip(path, self.limits),
    }?;
    validate_document_index(&decoded)?;
    Ok(decoded)
  }

  /// Stream one previously validated asset from the immutable source into an
  /// application-owned sink. The complete asset is never retained by the
  /// decoder or worker in one allocation.
  pub fn copy_asset_to<W: Write>(
    &self,
    path: impl AsRef<Path>,
    source_key: &str,
    writer: &mut W,
  ) -> Result<u64, WorkspaceImportDiagnostic> {
    let path = path.as_ref();
    match detect_workspace_format_with_limits(path, self.limits)? {
      WorkspaceImportFormat::SqliteV1 | WorkspaceImportFormat::SqliteDocStorage => {
        crate::sqlite::copy_asset_to(path, source_key, writer)
      }
      WorkspaceImportFormat::SnapshotZip => crate::snapshot::copy_asset_to(path, source_key, writer, self.limits),
      WorkspaceImportFormat::ObsidianZip
      | WorkspaceImportFormat::OkfBundle
      | WorkspaceImportFormat::NotionZip
      | WorkspaceImportFormat::ConfluenceZip => {
        unreachable!("automatic detection never selects explicit archive formats")
      }
    }
  }

  pub fn copy_asset_to_as<W: Write>(
    &self,
    path: impl AsRef<Path>,
    source_key: &str,
    selected_format: Option<WorkspaceImportFormat>,
    writer: &mut W,
  ) -> Result<u64, WorkspaceImportDiagnostic> {
    if selected_format == Some(WorkspaceImportFormat::ObsidianZip) {
      return crate::obsidian::copy_asset_to(path.as_ref(), source_key, writer, self.limits);
    }
    if matches!(
      selected_format,
      Some(WorkspaceImportFormat::NotionZip | WorkspaceImportFormat::ConfluenceZip)
    ) {
      return crate::archive::copy_validated_asset_from_depth1_zip(
        path.as_ref(),
        source_key,
        true,
        self.limits.archive(),
        writer,
      )
      .map_err(|error| error.diagnostic());
    }
    if selected_format == Some(WorkspaceImportFormat::OkfBundle) {
      let temp_dir = tempfile::tempdir().map_err(|_| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
          "OKF bundle asset staging directory cannot be created",
        )
      })?;
      let requested = HashSet::from([source_key.to_string()]);
      let extracted =
        crate::okf_archive::extract_validated_assets(path.as_ref(), temp_dir.path(), &requested, self.limits)?;
      let asset = extracted.into_iter().next().ok_or_else(|| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportAssetMissing,
          "OKF bundle asset is missing from the validated archive",
        )
      })?;
      let mut file = File::open(&asset.path).map_err(|_| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
          "OKF bundle asset cannot be read",
        )
      })?;
      return std::io::copy(&mut file, writer).map_err(|_| {
        WorkspaceImportDiagnostic::blocking(
          WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
          "OKF bundle asset cannot be copied",
        )
      });
    }
    self.copy_asset_to(path, source_key, writer)
  }

  /// Extract all requested assets in **one single streaming pass** into
  /// `dest_dir`, avoiding O(N²) re-decompression on `.tar.gz` archives.
  pub fn extract_validated_assets_as(
    &self,
    path: impl AsRef<Path>,
    selected_format: Option<WorkspaceImportFormat>,
    dest_dir: &Path,
    requested_keys: &HashSet<String>,
  ) -> Result<Vec<ExtractedArchiveAsset>, WorkspaceImportDiagnostic> {
    if requested_keys.is_empty() {
      return Ok(Vec::new());
    }
    let path = path.as_ref();
    match selected_format {
      Some(WorkspaceImportFormat::OkfBundle) => {
        crate::okf_archive::extract_validated_assets(path, dest_dir, requested_keys, self.limits)
      }
      Some(WorkspaceImportFormat::ObsidianZip) => crate::archive::extract_validated_assets_from_archive(
        path,
        dest_dir,
        requested_keys,
        false,
        self.limits.archive(),
      )
      .map_err(|error| error.diagnostic()),
      Some(WorkspaceImportFormat::NotionZip | WorkspaceImportFormat::ConfluenceZip) => {
        crate::archive::extract_validated_assets_from_depth1_zip(
          path,
          dest_dir,
          requested_keys,
          true,
          self.limits.archive(),
        )
        .map_err(|error| error.diagnostic())
      }
      Some(_) => Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
        "explicit source selection is not supported for this workspace format",
      )),
      None => match detect_workspace_format_with_limits(path, self.limits)? {
        WorkspaceImportFormat::SnapshotZip => crate::archive::extract_validated_assets_from_archive(
          path,
          dest_dir,
          requested_keys,
          false,
          self.limits.archive(),
        )
        .map_err(|error| error.diagnostic()),
        WorkspaceImportFormat::SqliteV1 | WorkspaceImportFormat::SqliteDocStorage => {
          let mut sorted_keys: Vec<&String> = requested_keys.iter().collect();
          sorted_keys.sort();
          let mut extracted = Vec::with_capacity(sorted_keys.len());
          for (idx, source_key) in sorted_keys.into_iter().enumerate() {
            let out_path = dest_dir.join(format!("sqlite-asset-{idx:06}.bin"));
            let mut out = File::create(&out_path).map_err(|_| {
              WorkspaceImportDiagnostic::blocking(
                WorkspaceImportDiagnosticCode::MixWorkspaceImportSqliteInvalid,
                "workspace SQLite asset temp file cannot be created",
              )
            })?;
            let size_bytes = crate::sqlite::copy_asset_to(path, source_key, &mut out)?;
            out.flush().map_err(|_| {
              WorkspaceImportDiagnostic::blocking(
                WorkspaceImportDiagnosticCode::MixWorkspaceImportSqliteInvalid,
                "workspace SQLite asset temp file cannot be flushed",
              )
            })?;
            let mut file = File::open(&out_path).map_err(|_| {
              WorkspaceImportDiagnostic::blocking(
                WorkspaceImportDiagnosticCode::MixWorkspaceImportSqliteInvalid,
                "workspace SQLite asset temp file cannot be hashed",
              )
            })?;
            let mut hasher = Sha256::new();
            let mut buf = [0_u8; 64 * 1024];
            loop {
              let read = file.read(&mut buf).map_err(|_| {
                WorkspaceImportDiagnostic::blocking(
                  WorkspaceImportDiagnosticCode::MixWorkspaceImportSqliteInvalid,
                  "workspace SQLite asset temp file cannot be hashed",
                )
              })?;
              if read == 0 {
                break;
              }
              hasher.update(&buf[..read]);
            }
            extracted.push(ExtractedArchiveAsset {
              source_key: source_key.clone(),
              path: out_path,
              size_bytes,
              content_hash: hex::encode(hasher.finalize()),
            });
          }
          Ok(extracted)
        }
        WorkspaceImportFormat::ObsidianZip
        | WorkspaceImportFormat::OkfBundle
        | WorkspaceImportFormat::NotionZip
        | WorkspaceImportFormat::ConfluenceZip => {
          unreachable!("automatic detection never selects explicit archive formats")
        }
      },
    }
  }
}

fn ensure_zip_header(path: &Path, label: &str) -> Result<(), WorkspaceImportDiagnostic> {
  let mut header = [0_u8; 4];
  File::open(path)
    .and_then(|mut file| file.read_exact(&mut header))
    .map_err(|_| {
      WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid,
        format!("{label} source cannot be inspected as a ZIP archive"),
      )
    })?;
  if &header != ZIP_MAGIC {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported,
      format!("selected {label} source is not a ZIP archive"),
    ));
  }
  Ok(())
}

fn validate_document_index(decoded: &DecodedWorkspace) -> Result<(), WorkspaceImportDiagnostic> {
  let ids = decoded
    .documents
    .iter()
    .map(|document| document.source_id.as_str())
    .collect::<HashSet<_>>();
  if ids.len() != decoded.documents.len() {
    return Err(WorkspaceImportDiagnostic::blocking(
      WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
      "workspace import contains duplicate document identities",
    ));
  }
  let parents = decoded
    .documents
    .iter()
    .map(|document| (document.source_id.as_str(), document.parent_source_id.as_deref()))
    .collect::<HashMap<_, _>>();
  // O(N) 3-state parent-chain cycle check (0 = unvisited, 1 = visiting, 2 = verified).
  let mut visit_state: HashMap<&str, u8> = HashMap::with_capacity(decoded.documents.len());
  let mut chain: Vec<&str> = Vec::new();
  for document in &decoded.documents {
    if !matches!(document.mode.as_str(), "page" | "edgeless" | "presentation") {
      return Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "workspace import document uses an unsupported mode",
      ));
    }
    validate_document_table_of_contents(&document.content)?;
    if let Some(parent_id) = document.parent_source_id.as_deref()
      && !ids.contains(parent_id)
    {
      return Err(WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
        "workspace import document hierarchy references a missing parent",
      ));
    }
    if visit_state.get(document.source_id.as_str()) == Some(&2) {
      continue;
    }
    chain.clear();
    let mut current = Some(document.source_id.as_str());
    while let Some(source_id) = current {
      match visit_state.get(source_id).copied().unwrap_or(0) {
        2 => break,
        1 => {
          return Err(WorkspaceImportDiagnostic::blocking(
            WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid,
            "workspace import document hierarchy contains a cycle",
          ));
        }
        _ => {
          visit_state.insert(source_id, 1);
          chain.push(source_id);
          current = parents.get(source_id).copied().flatten();
        }
      }
    }
    for node in &chain {
      visit_state.insert(*node, 2);
    }
  }
  Ok(())
}

fn validate_document_table_of_contents(
  content: &crate::DecodedDocumentContent,
) -> Result<(), WorkspaceImportDiagnostic> {
  let invalid = |reason: &str| {
    WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportDocumentInvalid, reason)
  };
  match content {
    crate::DecodedDocumentContent::YjsV1(bytes) => {
      yjs::table_of_contents::validate_snapshot(bytes)
        .map_err(|_| invalid("workspace import contains an invalid table-of-contents block"))?;
    }
    crate::DecodedDocumentContent::SnapshotBlocks(blocks) => {
      for block in blocks {
        if yjs::resolve_flavour(&block.flavour) != "myoxus:table-of-contents" {
          continue;
        }
        if !block.children.is_empty() {
          return Err(invalid(
            "workspace import table-of-contents block must not contain children",
          ));
        }
        if let Some(title) = block.props.get("title")
          && !title.is_string()
          && !title.is_null()
        {
          return Err(invalid("workspace import table-of-contents block has an invalid title"));
        }
        let read_level = |key: &str, default: u8| -> Result<u8, WorkspaceImportDiagnostic> {
          match block.props.get(key) {
            None | Some(serde_json::Value::Null) => Ok(default),
            Some(serde_json::Value::Number(n)) => {
              let value = n.as_i64().or_else(|| {
                n.as_f64()
                  .filter(|f| f.is_finite() && f.fract() == 0.0)
                  .map(|f| f as i64)
              });
              match value {
                Some(v) if (1..=6).contains(&v) => Ok(v as u8),
                _ => Err(invalid("workspace import table-of-contents level is out of range")),
              }
            }
            _ => Err(invalid("workspace import table-of-contents level is invalid")),
          }
        };
        let min_level = read_level("minLevel", 1)?;
        let max_level = read_level("maxLevel", 3)?;
        if min_level > max_level {
          return Err(invalid("workspace import table-of-contents minLevel exceeds maxLevel"));
        }
      }
    }
    crate::DecodedDocumentContent::MarkdownUtf8(_)
    | crate::DecodedDocumentContent::HtmlUtf8(_)
    | crate::DecodedDocumentContent::CsvUtf8(_)
    | crate::DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => {}
  }
  Ok(())
}

#[cfg(test)]
mod depth1_decoder_tests {
  use std::collections::HashSet;
  use std::io::{Cursor, Write};
  use zip::write::SimpleFileOptions;

  use super::*;

  fn write_zip(entries: &[(&str, &[u8])]) -> Vec<u8> {
    let mut cursor = Cursor::new(Vec::new());
    {
      let mut writer = zip::ZipWriter::new(&mut cursor);
      for (name, bytes) in entries {
        writer
          .start_file(*name, SimpleFileOptions::default())
          .expect("start entry");
        writer.write_all(bytes).expect("write entry");
      }
      writer.finish().expect("finish zip");
    }
    cursor.into_inner()
  }

  #[test]
  fn explicit_notion_and_confluence_formats_enforce_zip_header_and_depth1_asset_streaming() {
    let decoder = WorkspaceDecoder::new(WorkspaceImportLimits::default());

    // Non-ZIP payload fails closed with FormatUnsupported.
    let mut non_zip = tempfile::NamedTempFile::new().expect("temp non-zip");
    non_zip.write_all(b"not a zip").expect("write non-zip");
    for format in [WorkspaceImportFormat::NotionZip, WorkspaceImportFormat::ConfluenceZip] {
      let err = decoder
        .decode_path_as(non_zip.path(), Some(format))
        .expect_err("non-ZIP must fail");
      assert_eq!(
        err.code,
        WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported
      );
    }

    // Valid depth-1 nested ZIP works across both extract_validated_assets_as and copy_asset_to_as.
    let inner = write_zip(&[
      ("Space/Page.html", b"<h1>Page</h1>"),
      ("Space/assets/chart.png", b"\x89PNG\r\n\x1a\nchart"),
    ]);
    let outer = write_zip(&[("Export-nested.zip", &inner)]);
    let mut nested = tempfile::NamedTempFile::new().expect("temp nested zip");
    nested.write_all(&outer).expect("write nested zip");
    nested.flush().expect("flush nested zip");

    let decoded_notion = decoder
      .decode_path_as(nested.path(), Some(WorkspaceImportFormat::NotionZip))
      .expect("NotionZip decodes depth-1 nested HTML ZIP");
    assert_eq!(decoded_notion.documents.len(), 1);
    assert_eq!(decoded_notion.assets.len(), 1);

    let confluence_err = decoder
      .decode_path_as(nested.path(), Some(WorkspaceImportFormat::ConfluenceZip))
      .expect_err("generic HTML ZIP without index.html or entities.xml fails ConfluenceZip decoding");
    assert_eq!(
      confluence_err.code,
      WorkspaceImportDiagnosticCode::MixWorkspaceImportFormatUnsupported
    );

    for format in [WorkspaceImportFormat::NotionZip, WorkspaceImportFormat::ConfluenceZip] {
      let dest = tempfile::tempdir().expect("dest dir");
      let requested = HashSet::from(["assets/chart.png".to_string()]);
      let extracted = decoder
        .extract_validated_assets_as(nested.path(), Some(format), dest.path(), &requested)
        .expect("depth-1 asset extraction succeeds");
      assert_eq!(extracted.len(), 1);
      assert_eq!(std::fs::read(&extracted[0].path).unwrap(), b"\x89PNG\r\n\x1a\nchart");

      let mut copied = Vec::new();
      let len = decoder
        .copy_asset_to_as(nested.path(), "assets/chart.png", Some(format), &mut copied)
        .expect("depth-1 copy_asset_to_as succeeds");
      assert_eq!(len, b"\x89PNG\r\n\x1a\nchart".len() as u64);
      assert_eq!(copied, b"\x89PNG\r\n\x1a\nchart");
    }
  }
}
