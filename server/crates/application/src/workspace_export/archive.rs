// SPDX-License-Identifier: AGPL-3.0-or-later
//! Streaming ZIP archive assembly backed by a `tempfile::NamedTempFile`.
//!
//! Writes compressed entries directly to a buffered temp file rather than
//! holding duplicate uncompressed + compressed buffers in memory, while
//! enforcing [`MAX_EXPORT_UNCOMPRESSED_BYTES`] and case-insensitive path
//! uniqueness.

use std::collections::{BTreeMap, HashSet};
use std::io::{BufWriter, Cursor, Read, Seek, SeekFrom, Write};

use tempfile::NamedTempFile;

use super::{MAX_EXPORT_UNCOMPRESSED_BYTES, WorkspaceExportError};
use crate::workspace_path::WorkspacePathPlanError;

/// Completed ZIP archive stored on disk in a temporary file, rewound to byte 0
/// and ready to stream over HTTP or copy to a CLI destination.
#[derive(Debug)]
pub struct FinishedZipTempFile {
  pub file: NamedTempFile,
  pub size_bytes: u64,
}

/// Bounded streaming ZIP writer writing directly into a `NamedTempFile`.
pub struct StreamingZipBuilder {
  writer: zip::ZipWriter<BufWriter<NamedTempFile>>,
  options: zip::write::SimpleFileOptions,
  uncompressed_bytes: usize,
  seen_paths_lower: HashSet<String>,
}

impl StreamingZipBuilder {
  pub fn new() -> Result<Self, WorkspaceExportError> {
    let temp = NamedTempFile::new().map_err(|_| WorkspaceExportError::Archive)?;
    let writer = zip::ZipWriter::new(BufWriter::new(temp));
    let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
    Ok(Self {
      writer,
      options,
      uncompressed_bytes: 0,
      seen_paths_lower: HashSet::new(),
    })
  }

  /// Record an explicit empty directory entry (`<path>/`).
  pub fn add_directory(&mut self, folder: &str) -> Result<(), WorkspaceExportError> {
    let normalized = format!("{}/", folder.trim_end_matches('/'));
    self
      .writer
      .add_directory(normalized, self.options)
      .map_err(|_| WorkspaceExportError::Archive)
  }

  /// Stream one file entry into the archive, enforcing the global uncompressed
  /// byte ceiling and case-insensitive entry uniqueness.
  pub fn add_file(&mut self, path: &str, bytes: &[u8]) -> Result<(), WorkspaceExportError> {
    let next_total = self
      .uncompressed_bytes
      .checked_add(bytes.len())
      .ok_or(WorkspaceExportError::OutputLimit)?;
    if next_total > MAX_EXPORT_UNCOMPRESSED_BYTES {
      return Err(WorkspaceExportError::OutputLimit);
    }
    let key_lower = path.to_ascii_lowercase();
    if !self.seen_paths_lower.insert(key_lower) {
      return Err(WorkspaceExportError::Path(WorkspacePathPlanError::PathAlreadyOwned {
        path: path.to_string(),
        owner: "another archive entry".to_string(),
      }));
    }
    self
      .writer
      .start_file(path, self.options)
      .map_err(|_| WorkspaceExportError::Archive)?;
    self
      .writer
      .write_all(bytes)
      .map_err(|_| WorkspaceExportError::Archive)?;
    self.uncompressed_bytes = next_total;
    Ok(())
  }

  /// Finalize the ZIP central directory, flush to the temp file, and rewind to
  /// offset 0 for streaming.
  pub fn finish(self) -> Result<FinishedZipTempFile, WorkspaceExportError> {
    let mut buffered = self.writer.finish().map_err(|_| WorkspaceExportError::Archive)?;
    buffered.flush().map_err(|_| WorkspaceExportError::Archive)?;
    let mut temp = buffered.into_inner().map_err(|_| WorkspaceExportError::Archive)?;
    let size_bytes = temp
      .as_file()
      .metadata()
      .map_err(|_| WorkspaceExportError::Archive)?
      .len();
    temp
      .as_file_mut()
      .seek(SeekFrom::Start(0))
      .map_err(|_| WorkspaceExportError::Archive)?;
    Ok(FinishedZipTempFile { file: temp, size_bytes })
  }
}

/// Write a map of entries + optional empty folders into a `NamedTempFile` ZIP.
pub fn write_zip_to_tempfile(
  entries: &BTreeMap<String, Vec<u8>>,
  empty_folders: &[String],
) -> Result<FinishedZipTempFile, WorkspaceExportError> {
  let mut builder = StreamingZipBuilder::new()?;
  for folder in empty_folders {
    builder.add_directory(folder)?;
  }
  for (path, bytes) in entries {
    builder.add_file(path, bytes)?;
  }
  builder.finish()
}

/// Write a bounded ZIP directly into an in-memory `Vec<u8>` (used by nested
/// Obsidian recovery archives and legacy callers requiring `Vec<u8>`).
pub fn write_zip_bytes(
  entries: &BTreeMap<String, Vec<u8>>,
  empty_folders: &[String],
) -> Result<Vec<u8>, WorkspaceExportError> {
  let cursor = Cursor::new(Vec::new());
  let mut writer = zip::ZipWriter::new(cursor);
  let options = zip::write::SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
  for folder in empty_folders {
    writer
      .add_directory(format!("{}/", folder.trim_end_matches('/')), options)
      .map_err(|_| WorkspaceExportError::Archive)?;
  }
  for (path, bytes) in entries {
    writer
      .start_file(path.as_str(), options)
      .map_err(|_| WorkspaceExportError::Archive)?;
    writer.write_all(bytes).map_err(|_| WorkspaceExportError::Archive)?;
  }
  Ok(writer.finish().map_err(|_| WorkspaceExportError::Archive)?.into_inner())
}

/// Read the complete bytes of a finished temp-file ZIP (used when adapting
/// temp-file output for callers expecting `Vec<u8>`).
pub fn read_tempfile_bytes(mut finished: FinishedZipTempFile) -> Result<Vec<u8>, WorkspaceExportError> {
  let mut bytes = Vec::with_capacity(finished.size_bytes.min(MAX_EXPORT_UNCOMPRESSED_BYTES as u64) as usize);
  finished
    .file
    .as_file_mut()
    .read_to_end(&mut bytes)
    .map_err(|_| WorkspaceExportError::Archive)?;
  Ok(bytes)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn streaming_zip_builder_writes_valid_archive_to_tempfile_and_rejects_case_collisions() {
    let mut builder = StreamingZipBuilder::new().expect("builder");
    builder.add_file("index.md", b"root").expect("add root");
    builder.add_file("guides/doc.md", b"concept").expect("add concept");
    assert!(
      matches!(
        builder.add_file("GUIDES/DOC.MD", b"dup"),
        Err(WorkspaceExportError::Path(
          WorkspacePathPlanError::PathAlreadyOwned { .. }
        ))
      ),
      "case-folded duplicate archive path must be rejected"
    );
    let finished = builder.finish().expect("finish");
    assert!(finished.size_bytes > 0);

    let mut archive = zip::ZipArchive::new(finished.file.as_file()).expect("open zip");
    let mut names = Vec::new();
    for i in 0..archive.len() {
      let name = archive.by_index(i).unwrap().name().unwrap().into_owned();
      names.push(name);
    }
    assert_eq!(names, vec!["index.md", "guides/doc.md"]);
  }
}
