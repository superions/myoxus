// SPDX-License-Identifier: AGPL-3.0-or-later

use std::collections::{HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufReader, Cursor, Read, Seek, Write};
use std::path::{Component, Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use flate2::bufread::GzDecoder;
use serde_json::Value;
use sha2::{Digest, Sha256};
use tar::EntryType;
use thiserror::Error;
use zip::ZipArchive;

use crate::{DecodedAsset, WorkspaceImportDiagnostic, WorkspaceImportDiagnosticCode};

const ZIP_UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const ZIP_UNIX_SYMLINK: u32 = 0o120000;
const ZIP_MAGIC: &[u8; 4] = b"PK\x03\x04";
const GZIP_MAGIC: &[u8; 2] = b"\x1f\x8b";
/// Small grace window so legitimate tiny `.tar.gz` archives (whose mandatory
/// 512-byte tar header + 1024-byte zero EOF blocks expand to ~2–4 KiB) never
/// trip strict compression-ratio caps, while actual bombs abort immediately.
const TAR_RATIO_MIN_EXPANDED_BYTES: u64 = 8 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ArchiveContainerKind {
  Zip,
  TarGz,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtractedArchiveAsset {
  pub source_key: String,
  pub path: PathBuf,
  pub size_bytes: u64,
  pub content_hash: String,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ArchiveLimits {
  pub max_entries: usize,
  pub max_entry_bytes: u64,
  pub max_expanded_bytes: u64,
  pub max_compression_ratio: u64,
  pub max_path_bytes: usize,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveEntry {
  pub name: String,
  pub size_bytes: u64,
  pub compressed_size_bytes: u64,
  pub ignored: bool,
  pub directory: bool,
  pub(crate) archive_name: String,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArchiveIndex {
  pub entries: Vec<ArchiveEntry>,
  pub expanded_bytes: u64,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PortableArchiveKind {
  Snapshot,
  RawWorkspace,
  SnapshotIncomplete,
  Unknown,
}

impl ArchiveIndex {
  pub fn entry_names(&self) -> Vec<String> {
    self.entries.iter().map(|entry| entry.name.clone()).collect()
  }

  pub fn ignored_entry_names(&self) -> Vec<String> {
    self
      .entries
      .iter()
      .filter(|entry| entry.ignored)
      .map(|entry| entry.name.clone())
      .collect()
  }
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotArchive {
  pub index: ArchiveIndex,
  pub info: Option<Value>,
  pub workspace_tags: Vec<crate::DecodedWorkspaceTag>,
  pub documents: Vec<SnapshotDocument>,
  pub assets: Vec<DecodedAsset>,
}

#[derive(Debug, Clone, PartialEq)]
pub struct SnapshotDocument {
  pub value: Value,
  pub size_bytes: u64,
}

#[derive(Debug, Error)]
pub enum ArchiveError {
  #[error("{0}")]
  Invalid(String),
  #[error("{0}")]
  Limit(String),
  #[error("{0}")]
  MissingAsset(String),
  #[error("{0}")]
  InvalidSnapshot(String),
}

impl ArchiveError {
  pub fn diagnostic(&self) -> WorkspaceImportDiagnostic {
    match self {
      Self::Invalid(message) => {
        WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveInvalid, message)
      }
      Self::Limit(message) => {
        WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportArchiveLimit, message)
      }
      Self::MissingAsset(message) => {
        WorkspaceImportDiagnostic::blocking(WorkspaceImportDiagnosticCode::MixWorkspaceImportAssetMissing, message)
      }
      Self::InvalidSnapshot(message) => WorkspaceImportDiagnostic::blocking(
        WorkspaceImportDiagnosticCode::MixWorkspaceImportSnapshotInvalid,
        message,
      ),
    }
  }
}

fn open_zip(bytes: &[u8]) -> Result<ZipArchive<Cursor<&[u8]>>, ArchiveError> {
  ZipArchive::new(Cursor::new(bytes))
    .map_err(|_| ArchiveError::Invalid("ZIP_INVALID: invalid ZIP archive for workspace import".to_string()))
}

/// Normalize one archive entry path with strict UTF-8 / non-NUL / byte-length /
/// anti-traversal checks. When `allow_root_dot` is true (directory entries such
/// as `./` or `.` produced by `tar -czf bundle.tar.gz .`), returns `Ok(None)`
/// so callers skip the synthetic archive-root marker cleanly.
pub(crate) fn canonical_entry_name_with_root_dot(
  name: &str,
  allow_root_dot: bool,
  max_path_bytes: usize,
) -> Result<Option<String>, ArchiveError> {
  if name.len() > max_path_bytes {
    return Err(ArchiveError::Limit(
      "ZIP_LIMIT_PATH_LENGTH: workspace archive entry path exceeds the configured byte limit".to_string(),
    ));
  }
  if name.as_bytes().contains(&0) {
    return Err(ArchiveError::Invalid(
      "ARCHIVE_INVALID_PATH: workspace archive entry path contains a NUL byte".to_string(),
    ));
  }
  if name.is_empty() || name.starts_with('/') || name.starts_with('\\') {
    return Err(ArchiveError::Invalid(
      "ZIP_SLIP_PATH: workspace archive contains an invalid entry path".to_string(),
    ));
  }
  let bytes = name.as_bytes();
  if bytes.len() >= 3 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' && bytes[2] == b'/' {
    return Err(ArchiveError::Invalid(
      "ZIP_SLIP_PATH: workspace archive contains an absolute drive path".to_string(),
    ));
  }
  if name.contains('\\') {
    return Err(ArchiveError::Invalid(
      "ZIP_SLIP_PATH: workspace archive paths must use forward slashes".to_string(),
    ));
  }

  let mut segments = Vec::new();
  for component in Path::new(name.trim_end_matches('/')).components() {
    match component {
      Component::Normal(segment) => {
        let segment = segment.to_string_lossy();
        if segment.is_empty() || segment == "." {
          continue;
        }
        segments.push(segment.into_owned());
      }
      Component::CurDir => {}
      Component::ParentDir | Component::RootDir | Component::Prefix(_) => {
        return Err(ArchiveError::Invalid(
          "ZIP_SLIP_PATH: workspace archive contains a traversal path".to_string(),
        ));
      }
    }
  }
  if segments.is_empty() {
    if allow_root_dot && (name == "." || name == "./") {
      return Ok(None);
    }
    return Err(ArchiveError::Invalid(
      "ZIP_SLIP_PATH: workspace archive contains an empty canonical path".to_string(),
    ));
  }
  Ok(Some(segments.join("/")))
}

pub fn is_ignored_archive_entry(name: &str) -> bool {
  let trimmed = name.trim_end_matches('/');
  trimmed == ".DS_Store"
    || trimmed.starts_with("__MACOSX/")
    || trimmed
      .rsplit('/')
      .next()
      .map(|segment| segment == ".DS_Store" || segment.starts_with("._"))
      .unwrap_or(false)
}

/// Returns true for OS metadata entries (`__MACOSX`, `.DS_Store`, `._*`) and
/// hidden dot-paths (any segment starting with `.`, e.g. `.git`, `.obsidian`,
/// `.env`). Stripped before single-wrapper directory detection so dotfiles at
/// archive root never disable wrapper unwrapping.
pub fn is_dot_or_ignored_archive_entry(name: &str) -> bool {
  is_ignored_archive_entry(name)
    || name
      .trim_end_matches('/')
      .split('/')
      .any(|segment| segment == "__MACOSX" || segment.starts_with('.'))
}

/// Detect whether a staged file begins with ZIP or GZIP magic bytes.
/// File extensions are deliberately ignored.
pub fn detect_archive_container(path: &Path) -> Result<ArchiveContainerKind, ArchiveError> {
  let mut file =
    File::open(path).map_err(|_| ArchiveError::Invalid("workspace archive cannot be opened".to_string()))?;
  let mut header = [0_u8; 4];
  let read = file
    .read(&mut header)
    .map_err(|_| ArchiveError::Invalid("workspace archive header cannot be read".to_string()))?;
  if read >= ZIP_MAGIC.len() && &header[..ZIP_MAGIC.len()] == ZIP_MAGIC {
    return Ok(ArchiveContainerKind::Zip);
  }
  if read >= GZIP_MAGIC.len() && &header[..GZIP_MAGIC.len()] == GZIP_MAGIC {
    return Ok(ArchiveContainerKind::TarGz);
  }
  Err(ArchiveError::Invalid(
    "ARCHIVE_FORMAT_UNSUPPORTED: workspace archive must be a ZIP or gzip-compressed TAR archive".to_string(),
  ))
}

/// Strip dot-paths/OS metadata first, unwrap a single common top-level wrapper
/// directory when present, and enforce post-unwrap case-folded uniqueness.
pub(crate) fn normalize_bundle_entries(
  entries: Vec<ArchiveEntry>,
) -> Result<(Vec<ArchiveEntry>, Option<String>, usize), ArchiveError> {
  let mut excluded_entries = 0_usize;
  let mut kept = Vec::with_capacity(entries.len());
  for entry in entries {
    if entry.ignored || is_dot_or_ignored_archive_entry(&entry.name) {
      excluded_entries += 1;
      continue;
    }
    kept.push(entry);
  }

  let wrapper = detect_single_wrapper_dir(&kept);
  let mut unwrapped = Vec::with_capacity(kept.len());
  let mut seen_lower = HashSet::with_capacity(kept.len());
  for mut entry in kept {
    if let Some(ref prefix) = wrapper {
      if entry.name == *prefix && entry.directory {
        continue;
      }
      let stripped = entry
        .name
        .strip_prefix(prefix)
        .and_then(|rest| rest.strip_prefix('/'))
        .ok_or_else(|| {
          ArchiveError::Invalid("ARCHIVE_WRAPPER_INVALID: failed to unwrap single root directory".to_string())
        })?;
      if stripped.is_empty() {
        continue;
      }
      entry.name = stripped.to_string();
    }
    let lower = entry.name.to_ascii_lowercase();
    if !seen_lower.insert(lower) {
      return Err(ArchiveError::Invalid(
        "ARCHIVE_DUPLICATE_ENTRY: workspace archive contains duplicate canonical entries after root normalization"
          .to_string(),
      ));
    }
    unwrapped.push(entry);
  }
  unwrapped.sort_by(|left, right| left.name.cmp(&right.name));
  Ok((unwrapped, wrapper, excluded_entries))
}

fn detect_single_wrapper_dir(entries: &[ArchiveEntry]) -> Option<String> {
  let mut common_first: Option<&str> = None;
  let mut has_nested = false;
  for entry in entries {
    let first = entry.name.split('/').next()?;
    if entry.name.contains('/') {
      has_nested = true;
    } else if !entry.directory {
      // A top-level file (e.g. root `index.md`) means the archive is already rooted.
      return None;
    }
    match common_first {
      None => common_first = Some(first),
      Some(existing) if existing == first => {}
      Some(_) => return None,
    }
  }
  has_nested.then(|| common_first.map(str::to_owned)).flatten()
}

/// Counts compressed bytes pulled from the underlying reader so
/// [`BoundedCountingReader`] can enforce streaming compression-ratio caps.
struct CountingSource<R> {
  inner: R,
  compressed_bytes: Arc<AtomicU64>,
}

impl<R> CountingSource<R> {
  fn new(inner: R, compressed_bytes: Arc<AtomicU64>) -> Self {
    Self {
      inner,
      compressed_bytes,
    }
  }
}

impl<R: Read> Read for CountingSource<R> {
  fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
    let read = self.inner.read(buf)?;
    self.compressed_bytes.fetch_add(read as u64, Ordering::Relaxed);
    Ok(read)
  }
}

/// Streaming reader wrapping a gzip decoder that enforces `max_expanded_bytes`
/// and `max_compression_ratio` incrementally during decompression.
pub(crate) struct BoundedCountingReader<R> {
  inner: R,
  compressed_bytes: Arc<AtomicU64>,
  expanded_bytes: u64,
  limits: ArchiveLimits,
  limit_error: Arc<Mutex<Option<ArchiveError>>>,
}

impl<R: Read> BoundedCountingReader<R> {
  fn new(
    inner: R,
    compressed_bytes: Arc<AtomicU64>,
    limits: ArchiveLimits,
    limit_error: Arc<Mutex<Option<ArchiveError>>>,
  ) -> Self {
    Self {
      inner,
      compressed_bytes,
      expanded_bytes: 0,
      limits,
      limit_error,
    }
  }

  fn into_inner(self) -> R {
    self.inner
  }

  fn expanded_bytes(&self) -> u64 {
    self.expanded_bytes
  }

  fn record_error(&self, error: ArchiveError) -> io::Error {
    if let Ok(mut slot) = self.limit_error.lock()
      && slot.is_none()
    {
      *slot = Some(error);
    }
    io::Error::other("archive streaming limit exceeded")
  }
}

impl<R: Read> Read for BoundedCountingReader<R> {
  fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
    let read = self.inner.read(buf)?;
    if read == 0 {
      return Ok(0);
    }
    self.expanded_bytes = match self.expanded_bytes.checked_add(read as u64) {
      Some(total) => total,
      None => {
        return Err(self.record_error(ArchiveError::Limit(
          "TAR_LIMIT_TOTAL_SIZE: workspace archive expanded size overflow".to_string(),
        )));
      }
    };
    if self.expanded_bytes > self.limits.max_expanded_bytes {
      return Err(self.record_error(ArchiveError::Limit(
        "TAR_LIMIT_TOTAL_SIZE: workspace archive exceeds the configured expanded byte limit".to_string(),
      )));
    }
    let compressed = self.compressed_bytes.load(Ordering::Relaxed);
    if self.expanded_bytes > TAR_RATIO_MIN_EXPANDED_BYTES
      && self.expanded_bytes > compressed.max(1).saturating_mul(self.limits.max_compression_ratio)
    {
      return Err(self.record_error(ArchiveError::Limit(
        "TAR_LIMIT_COMPRESSION_RATIO: workspace archive exceeds the configured compression ratio".to_string(),
      )));
    }
    Ok(read)
  }
}

fn take_streaming_error(slot: &Arc<Mutex<Option<ArchiveError>>>, fallback: ArchiveError) -> ArchiveError {
  slot.lock().ok().and_then(|mut guard| guard.take()).unwrap_or(fallback)
}

/// Validate a tar entry's type, PAX sparse headers, raw path (UTF-8, non-NUL,
/// max 1024 B), and header size before reading any bytes from it.
fn validate_tar_entry_header<R: Read>(
  entry: &mut tar::Entry<'_, R>,
  limits: ArchiveLimits,
) -> Result<Option<(String, bool, u64)>, ArchiveError> {
  let entry_type = entry.header().entry_type();
  let is_dir = match entry_type {
    EntryType::Regular => false,
    EntryType::Directory => true,
    EntryType::Symlink | EntryType::Link => {
      return Err(ArchiveError::Invalid(
        "TAR_LINK_ENTRY: workspace archive contains a symlink or hardlink entry".to_string(),
      ));
    }
    EntryType::Char | EntryType::Block | EntryType::Fifo => {
      return Err(ArchiveError::Invalid(
        "TAR_SPECIAL_ENTRY: workspace archive contains a device or FIFO entry".to_string(),
      ));
    }
    EntryType::GNUSparse => {
      return Err(ArchiveError::Invalid(
        "TAR_SPARSE_ENTRY: workspace archive contains a GNU sparse entry".to_string(),
      ));
    }
    _ => {
      return Err(ArchiveError::Invalid(
        "TAR_ENTRY_UNSUPPORTED: workspace archive contains an unsupported tar entry type".to_string(),
      ));
    }
  };

  if let Some(extensions) = entry
    .pax_extensions()
    .map_err(|_| ArchiveError::Invalid("TAR_PAX_INVALID: workspace archive PAX headers are invalid".to_string()))?
  {
    for ext in extensions {
      let ext = ext.map_err(|_| {
        ArchiveError::Invalid("TAR_PAX_INVALID: workspace archive PAX header entry is invalid".to_string())
      })?;
      if ext.key_bytes().starts_with(b"GNU.sparse.") {
        return Err(ArchiveError::Invalid(
          "TAR_SPARSE_ENTRY: workspace archive contains a PAX GNU.sparse entry".to_string(),
        ));
      }
    }
  }

  let raw_path = entry.path_bytes();
  if raw_path.len() > limits.max_path_bytes {
    return Err(ArchiveError::Limit(
      "TAR_LIMIT_PATH_LENGTH: workspace archive entry path exceeds the configured byte limit".to_string(),
    ));
  }
  if raw_path.contains(&0) {
    return Err(ArchiveError::Invalid(
      "TAR_INVALID_PATH: workspace archive entry path contains a NUL byte".to_string(),
    ));
  }
  let raw_str = std::str::from_utf8(&raw_path).map_err(|_| {
    ArchiveError::Invalid("TAR_INVALID_PATH: workspace archive entry path is not valid UTF-8".to_string())
  })?;
  let Some(canonical) = canonical_entry_name_with_root_dot(raw_str, is_dir, limits.max_path_bytes)? else {
    return Ok(None);
  };

  let size_bytes = entry.size();
  if !is_dir && size_bytes > limits.max_entry_bytes {
    return Err(ArchiveError::Limit(
      "TAR_LIMIT_FILE_SIZE: workspace archive entry exceeds the configured byte limit".to_string(),
    ));
  }
  Ok(Some((canonical, is_dir, size_bytes)))
}

/// Stream a `.tar.gz` reader in one single pass, enforcing every tar/gzip
/// hardening invariant and verifying single-member gzip EOF at stream end.
pub(crate) fn stream_tar_gz<R: Read, F>(reader: R, limits: ArchiveLimits, mut on_entry: F) -> Result<u64, ArchiveError>
where
  F: FnMut(&str, bool, u64, &mut dyn Read) -> Result<(), ArchiveError>,
{
  let compressed_bytes = Arc::new(AtomicU64::new(0));
  let limit_error = Arc::new(Mutex::new(None));
  let counting = CountingSource::new(reader, compressed_bytes.clone());
  let buf_reader = BufReader::new(counting);
  let gz = GzDecoder::new(buf_reader);
  let bounded = BoundedCountingReader::new(gz, compressed_bytes, limits, limit_error.clone());
  let mut archive = tar::Archive::new(bounded);

  let mut entry_count = 0_usize;
  let mut seen_names = HashSet::new();
  let mut declared_expanded = 0_u64;

  {
    let entries = archive.entries().map_err(|_| {
      take_streaming_error(
        &limit_error,
        ArchiveError::Invalid("TAR_INVALID: workspace archive is not a valid gzip-compressed TAR".to_string()),
      )
    })?;
    for entry_result in entries {
      let mut entry = entry_result.map_err(|_| {
        take_streaming_error(
          &limit_error,
          ArchiveError::Invalid("TAR_ENTRY_INVALID: workspace archive entry cannot be read".to_string()),
        )
      })?;
      entry_count += 1;
      if entry_count > limits.max_entries {
        return Err(ArchiveError::Limit(
          "TAR_LIMIT_ENTRIES: workspace archive contains too many entries".to_string(),
        ));
      }
      let Some((canonical, is_dir, size_bytes)) = validate_tar_entry_header(&mut entry, limits)? else {
        continue;
      };
      if !seen_names.insert(canonical.to_ascii_lowercase()) {
        return Err(ArchiveError::Invalid(
          "TAR_DUPLICATE_ENTRY: workspace archive contains duplicate canonical entries".to_string(),
        ));
      }
      if !is_dir {
        declared_expanded = declared_expanded.checked_add(size_bytes).ok_or_else(|| {
          ArchiveError::Limit("TAR_LIMIT_TOTAL_SIZE: workspace archive expanded size overflow".to_string())
        })?;
        if declared_expanded > limits.max_expanded_bytes {
          return Err(ArchiveError::Limit(
            "TAR_LIMIT_TOTAL_SIZE: workspace archive exceeds the configured expanded byte limit".to_string(),
          ));
        }
      }
      let cap = limits.max_entry_bytes.saturating_add(1);
      let mut limited_entry = (&mut entry).take(cap);
      let result = on_entry(&canonical, is_dir, size_bytes, &mut limited_entry);
      if let Err(err) = result {
        return Err(take_streaming_error(&limit_error, err));
      }
      // Drain any unread bytes within this entry if the callback skipped it,
      // while enforcing the per-entry and overall streaming limits.
      if !is_dir {
        let mut sink = [0_u8; 8 * 1024];
        loop {
          let read = limited_entry.read(&mut sink).map_err(|_| {
            take_streaming_error(
              &limit_error,
              ArchiveError::Invalid("TAR_ENTRY_INVALID: workspace archive entry payload is corrupted".to_string()),
            )
          })?;
          if read == 0 {
            break;
          }
        }
        if limited_entry.limit() == 0 {
          return Err(ArchiveError::Limit(
            "TAR_LIMIT_FILE_SIZE: workspace archive entry exceeds the configured byte limit".to_string(),
          ));
        }
      }
    }
  }

  // Drain any trailing zero EOF blocks belonging to the first gzip member while
  // keeping `BoundedCountingReader` active, then verify single-member gzip EOF
  // (no concatenated second gzip member or trailing garbage bytes).
  let mut bounded = archive.into_inner();
  let mut tail_buf = [0_u8; 8 * 1024];
  loop {
    let read = bounded.read(&mut tail_buf).map_err(|_| {
      take_streaming_error(
        &limit_error,
        ArchiveError::Invalid("TAR_GZIP_CORRUPT: workspace gzip stream is corrupted".to_string()),
      )
    })?;
    if read == 0 {
      break;
    }
  }
  let expanded_bytes = bounded.expanded_bytes();
  let mut buf_reader = bounded.into_inner().into_inner();
  let mut trailing = [0_u8; 1];
  let trailing_read = buf_reader.read(&mut trailing).map_err(|_| {
    ArchiveError::Invalid("TAR_GZIP_CORRUPT: workspace gzip stream cannot be verified at EOF".to_string())
  })?;
  if trailing_read > 0 {
    return Err(ArchiveError::Invalid(
      "TAR_GZIP_TRAILING_DATA: workspace archive contains concatenated gzip members or trailing data".to_string(),
    ));
  }
  Ok(expanded_bytes)
}

/// Inspect a `.tar.gz`/`.tgz` archive from disk with all hardening guards.
pub fn inspect_tar_gz_path(path: &Path, limits: ArchiveLimits) -> Result<ArchiveIndex, ArchiveError> {
  let file = File::open(path)
    .map_err(|_| ArchiveError::Invalid("TAR_INVALID: workspace archive cannot be opened".to_string()))?;
  inspect_tar_gz_reader(file, limits)
}

/// Inspect a `.tar.gz`/`.tgz` archive from an in-memory byte slice.
pub fn inspect_tar_gz_bytes(bytes: &[u8], limits: ArchiveLimits) -> Result<ArchiveIndex, ArchiveError> {
  inspect_tar_gz_reader(Cursor::new(bytes), limits)
}

fn inspect_tar_gz_reader<R: Read>(reader: R, limits: ArchiveLimits) -> Result<ArchiveIndex, ArchiveError> {
  let mut entries = Vec::new();
  let mut total_payload = 0_u64;
  stream_tar_gz(reader, limits, |canonical, is_dir, size_bytes, entry_reader| {
    let mut actual_size = 0_u64;
    if !is_dir {
      let mut buf = [0_u8; 16 * 1024];
      loop {
        let read = entry_reader.read(&mut buf).map_err(|_| {
          ArchiveError::Invalid("TAR_ENTRY_INVALID: workspace archive entry cannot be read".to_string())
        })?;
        if read == 0 {
          break;
        }
        actual_size = actual_size.saturating_add(read as u64);
        if actual_size > limits.max_entry_bytes {
          return Err(ArchiveError::Limit(
            "TAR_LIMIT_FILE_SIZE: workspace archive entry exceeds the configured byte limit".to_string(),
          ));
        }
      }
      total_payload = total_payload.saturating_add(actual_size);
    }
    entries.push(ArchiveEntry {
      ignored: is_ignored_archive_entry(canonical),
      name: canonical.to_string(),
      size_bytes: if is_dir { size_bytes } else { actual_size },
      compressed_size_bytes: 0,
      directory: is_dir,
      archive_name: canonical.to_string(),
    });
    Ok(())
  })?;
  entries.sort_by(|left, right| left.name.cmp(&right.name));
  Ok(ArchiveIndex {
    entries,
    expanded_bytes: total_payload,
  })
}

/// Extract all requested asset keys from a ZIP or `.tar.gz` archive into
/// `dest_dir` in **one single streaming pass**, eliminating O(N²) archive
/// decompression. Every written file is hashed with SHA-256 while streaming and
/// capped at `limits.max_entry_bytes`.
pub fn extract_validated_assets_from_archive(
  path: &Path,
  dest_dir: &Path,
  requested_keys: &HashSet<String>,
  unwrap_single_root: bool,
  limits: ArchiveLimits,
) -> Result<Vec<ExtractedArchiveAsset>, ArchiveError> {
  if requested_keys.is_empty() {
    return Ok(Vec::new());
  }
  match detect_archive_container(path)? {
    ArchiveContainerKind::Zip => {
      let file = File::open(path)
        .map_err(|_| ArchiveError::Invalid("ZIP_INVALID: workspace archive cannot be opened".to_string()))?;
      let mut archive = ZipArchive::new(file)
        .map_err(|_| ArchiveError::Invalid("ZIP_INVALID: invalid ZIP archive for workspace import".to_string()))?;
      let index = inspect_zip_archive(&mut archive, limits)?;
      let entries = if unwrap_single_root {
        normalize_bundle_entries(index.entries)?.0
      } else {
        index.entries
      };
      let mut extracted = Vec::with_capacity(requested_keys.len());
      let mut found_keys = HashSet::with_capacity(requested_keys.len());
      for (idx, entry) in entries.iter().enumerate() {
        if entry.directory || entry.ignored || !requested_keys.contains(&entry.name) {
          continue;
        }
        let mut source = archive
          .by_name(&entry.archive_name)
          .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be opened".to_string()))?;
        let out_path = dest_dir.join(format!("asset-{idx:06}.bin"));
        let (size_bytes, content_hash) = stream_reader_to_file(
          (&mut source).take(limits.max_entry_bytes.saturating_add(1)),
          &out_path,
          limits.max_entry_bytes,
        )?;
        found_keys.insert(entry.name.clone());
        extracted.push(ExtractedArchiveAsset {
          source_key: entry.name.clone(),
          path: out_path,
          size_bytes,
          content_hash,
        });
      }
      if found_keys.len() != requested_keys.len() {
        return Err(ArchiveError::MissingAsset(
          "ARCHIVE_ASSET_MISSING: requested archive asset is missing".to_string(),
        ));
      }
      Ok(extracted)
    }
    ArchiveContainerKind::TarGz => {
      // For single-pass extraction on `.tar.gz`, when `unwrap_single_root` is
      // requested, we may not know whether a wrapper exists until the archive
      // ends if we only checked at the end; however, we know the expected
      // normalized `requested_keys` up front, so we first check whether the
      // archive has a wrapper by tracking candidate prefix or extracting any
      // entry whose normalized name OR single-segment-stripped name is in
      // `requested_keys`, then verifying the final wrapper and dropping any
      // false-positive temp file! That guarantees strictly ONE single gzip pass!
      let mut all_entries = Vec::new();
      let mut extracted_candidates: Vec<(String, PathBuf, u64, String)> = Vec::new();
      let mut file_counter = 0_usize;

      let file = File::open(path)
        .map_err(|_| ArchiveError::Invalid("TAR_INVALID: workspace archive cannot be opened".to_string()))?;
      stream_tar_gz(file, limits, |canonical, is_dir, size_bytes, entry_reader| {
        let ignored = is_ignored_archive_entry(canonical);
        all_entries.push(ArchiveEntry {
          ignored,
          name: canonical.to_string(),
          size_bytes,
          compressed_size_bytes: 0,
          directory: is_dir,
          archive_name: canonical.to_string(),
        });
        if is_dir || ignored || (unwrap_single_root && is_dot_or_ignored_archive_entry(canonical)) {
          return Ok(());
        }
        let matches_direct = requested_keys.contains(canonical);
        let matches_unwrapped = unwrap_single_root
          && canonical
            .split_once('/')
            .is_some_and(|(_, rest)| requested_keys.contains(rest));
        if matches_direct || matches_unwrapped {
          let out_path = dest_dir.join(format!("tar-asset-{file_counter:06}.bin"));
          file_counter += 1;
          let (actual_size, content_hash) = stream_reader_to_file(entry_reader, &out_path, limits.max_entry_bytes)?;
          extracted_candidates.push((canonical.to_string(), out_path, actual_size, content_hash));
        }
        Ok(())
      })?;

      let (normalized_entries, wrapper, _) = if unwrap_single_root {
        normalize_bundle_entries(all_entries)?
      } else {
        (all_entries, None, 0)
      };
      let valid_raw_to_normalized: HashMap<String, String> = normalized_entries
        .into_iter()
        .filter(|entry| !entry.directory && !entry.ignored)
        .map(|entry| (entry.archive_name, entry.name))
        .collect();

      let mut extracted = Vec::with_capacity(requested_keys.len());
      let mut found_keys = HashSet::with_capacity(requested_keys.len());
      for (raw_name, out_path, size_bytes, content_hash) in extracted_candidates {
        let normalized_name = valid_raw_to_normalized.get(&raw_name).cloned().or_else(|| {
          wrapper
            .as_deref()
            .and_then(|prefix| raw_name.strip_prefix(prefix))
            .and_then(|rest| rest.strip_prefix('/'))
            .map(str::to_owned)
        });
        match normalized_name {
          Some(source_key) if requested_keys.contains(&source_key) => {
            found_keys.insert(source_key.clone());
            extracted.push(ExtractedArchiveAsset {
              source_key,
              path: out_path,
              size_bytes,
              content_hash,
            });
          }
          _ => {
            let _ = std::fs::remove_file(&out_path);
          }
        }
      }
      if found_keys.len() != requested_keys.len() {
        for asset in &extracted {
          let _ = std::fs::remove_file(&asset.path);
        }
        return Err(ArchiveError::MissingAsset(
          "ARCHIVE_ASSET_MISSING: requested archive asset is missing".to_string(),
        ));
      }
      extracted.sort_by(|left, right| left.source_key.cmp(&right.source_key));
      Ok(extracted)
    }
  }
}

fn stream_reader_to_file<R: Read>(
  mut reader: R,
  out_path: &Path,
  max_entry_bytes: u64,
) -> Result<(u64, String), ArchiveError> {
  let mut out = File::create(out_path)
    .map_err(|_| ArchiveError::Invalid("workspace archive asset temp file cannot be created".to_string()))?;
  let mut hasher = Sha256::new();
  let mut total = 0_u64;
  let mut buffer = [0_u8; 64 * 1024];
  loop {
    let read = reader
      .read(&mut buffer)
      .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be read".to_string()))?;
    if read == 0 {
      break;
    }
    total = total.saturating_add(read as u64);
    if total > max_entry_bytes {
      let _ = std::fs::remove_file(out_path);
      return Err(ArchiveError::Limit(
        "ARCHIVE_LIMIT_FILE_SIZE: workspace archive entry exceeds the configured byte limit".to_string(),
      ));
    }
    hasher.update(&buffer[..read]);
    out
      .write_all(&buffer[..read])
      .map_err(|_| ArchiveError::Invalid("workspace archive asset temp file cannot be written".to_string()))?;
  }
  out
    .flush()
    .map_err(|_| ArchiveError::Invalid("workspace archive asset temp file cannot be flushed".to_string()))?;
  Ok((total, hex::encode(hasher.finalize())))
}

pub fn is_snapshot_json_path(name: &str) -> bool {
  let base = name.trim_end_matches('/').rsplit('/').next().unwrap_or_default();
  base.ends_with(".snapshot.json") && base != ".snapshot.json"
}

/// Classify portable workspace structure from canonical archive entry names.
/// Transport filenames and extensions are intentionally absent from this API.
pub fn detect_portable_archive_kind(entry_names: &[String]) -> PortableArchiveKind {
  let mut has_snapshot = false;
  let mut has_workspace_marker = false;
  let mut has_snapshot_hint = false;
  for name in entry_names {
    if is_ignored_archive_entry(name) {
      continue;
    }
    let lower = name.to_ascii_lowercase();
    let base = lower.rsplit('/').next().unwrap_or_default();
    has_snapshot |= is_snapshot_json_path(&lower);
    has_snapshot_hint |= base == "info.json" || lower.starts_with("assets/") || lower.contains("/assets/");
    has_workspace_marker |= lower.contains("/doc-data/")
      || lower.starts_with("doc-data/")
      || lower.contains("workspace")
      || base.ends_with(".snapshot")
      || base.ends_with(".yjs");
  }
  if has_snapshot {
    PortableArchiveKind::Snapshot
  } else if has_snapshot_hint {
    PortableArchiveKind::SnapshotIncomplete
  } else if has_workspace_marker {
    PortableArchiveKind::RawWorkspace
  } else {
    PortableArchiveKind::Unknown
  }
}

pub(crate) fn inspect_zip_archive<R: Read + Seek>(
  archive: &mut ZipArchive<R>,
  limits: ArchiveLimits,
) -> Result<ArchiveIndex, ArchiveError> {
  if archive.len() > limits.max_entries {
    return Err(ArchiveError::Limit(
      "ZIP_LIMIT_ENTRIES: workspace archive contains too many entries".to_string(),
    ));
  }

  let mut names = HashSet::new();
  let mut entries = Vec::with_capacity(archive.len());
  let mut expanded_bytes = 0_u64;
  for index in 0..archive.len() {
    let file = archive.by_index(index).map_err(|_| {
      ArchiveError::Invalid("ZIP_ENTRY_INVALID: workspace archive entry cannot be inspected".to_string())
    })?;
    let directory = file.is_dir();
    let name = file.name().map_err(|_| {
      ArchiveError::Invalid("ZIP_ENTRY_INVALID: workspace archive entry name cannot be decoded".to_string())
    })?;
    let Some(canonical) = canonical_entry_name_with_root_dot(&name, directory, limits.max_path_bytes)? else {
      continue;
    };
    let duplicate_key = canonical.to_ascii_lowercase();
    if !names.insert(duplicate_key) {
      return Err(ArchiveError::Invalid(
        "ZIP_DUPLICATE_ENTRY: workspace archive contains duplicate canonical entries".to_string(),
      ));
    }
    if file
      .unix_mode()
      .is_some_and(|mode| mode & ZIP_UNIX_FILE_TYPE_MASK == ZIP_UNIX_SYMLINK)
    {
      return Err(ArchiveError::Invalid(
        "ZIP_SYMLINK_ENTRY: workspace archive contains a symlink-like entry".to_string(),
      ));
    }
    if file.size() > limits.max_entry_bytes {
      return Err(ArchiveError::Limit(
        "ZIP_LIMIT_FILE_SIZE: workspace archive entry exceeds the configured byte limit".to_string(),
      ));
    }
    if file.compressed_size() == 0 && file.size() > 0 {
      return Err(ArchiveError::Limit(
        "ZIP_LIMIT_COMPRESSION_RATIO: workspace archive entry has an invalid compression ratio".to_string(),
      ));
    }
    if file.compressed_size() > 0 && file.size() > file.compressed_size().saturating_mul(limits.max_compression_ratio) {
      return Err(ArchiveError::Limit(
        "ZIP_LIMIT_COMPRESSION_RATIO: workspace archive entry exceeds the configured compression ratio".to_string(),
      ));
    }
    expanded_bytes = expanded_bytes.checked_add(file.size()).ok_or_else(|| {
      ArchiveError::Limit("ZIP_LIMIT_TOTAL_SIZE: workspace archive expanded size overflow".to_string())
    })?;
    if expanded_bytes > limits.max_expanded_bytes {
      return Err(ArchiveError::Limit(
        "ZIP_LIMIT_TOTAL_SIZE: workspace archive exceeds the configured expanded byte limit".to_string(),
      ));
    }
    entries.push(ArchiveEntry {
      ignored: is_ignored_archive_entry(&canonical),
      name: canonical,
      size_bytes: file.size(),
      compressed_size_bytes: file.compressed_size(),
      directory,
      archive_name: name.into_owned(),
    });
  }
  entries.sort_by(|left, right| left.name.cmp(&right.name));
  Ok(ArchiveIndex {
    entries,
    expanded_bytes,
  })
}

pub fn inspect_zip_bytes(bytes: &[u8], limits: ArchiveLimits) -> Result<ArchiveIndex, ArchiveError> {
  open_inspected_zip(bytes, limits).map(|(_, index)| index)
}

/// Keep the reader and the index together when a consumer also needs the admitted bytes.
pub fn open_inspected_zip(
  bytes: &[u8],
  limits: ArchiveLimits,
) -> Result<(ZipArchive<Cursor<&[u8]>>, ArchiveIndex), ArchiveError> {
  let mut archive = open_zip(bytes)?;
  let index = inspect_zip_archive(&mut archive, limits)?;
  Ok((archive, index))
}

fn hash_entry<R: Read + Seek>(archive: &mut ZipArchive<R>, name: &str, limit: u64) -> Result<String, ArchiveError> {
  let mut entry = archive
    .by_name(name)
    .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be opened".to_string()))?;
  if entry.size() > limit {
    return Err(ArchiveError::Limit(
      "workspace archive entry exceeds the configured byte limit".to_string(),
    ));
  }
  let mut hasher = Sha256::new();
  let mut total = 0_u64;
  let mut buffer = [0_u8; 64 * 1024];
  loop {
    let read = entry
      .read(&mut buffer)
      .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be read".to_string()))?;
    if read == 0 {
      break;
    }
    total = total.saturating_add(read as u64);
    if total > limit {
      return Err(ArchiveError::Limit(
        "workspace archive entry exceeds the configured byte limit".to_string(),
      ));
    }
    hasher.update(&buffer[..read]);
  }
  Ok(hex::encode(hasher.finalize()))
}

pub(crate) fn normalize_asset_key(name: &str) -> Option<String> {
  let trimmed = name.trim_end_matches('/');
  if let Some(key) = trimmed.strip_prefix("assets/") {
    return (!key.is_empty()).then(|| format!("assets/{key}"));
  }
  trimmed.find("/assets/").map(|index| trimmed[index + 1..].to_string())
}

pub fn asset_aliases(key: &str) -> Vec<String> {
  let mut aliases = vec![key.to_string()];
  if let Some(value) = key.strip_prefix("assets/") {
    aliases.push(value.to_string());
  }
  aliases.extend(
    aliases
      .clone()
      .into_iter()
      .filter_map(|alias| strip_last_extension(&alias).map(str::to_string)),
  );
  aliases.sort();
  aliases.dedup();
  aliases
}

fn strip_last_extension(value: &str) -> Option<&str> {
  let (stem, extension) = value.rsplit_once('.')?;
  (!extension.contains('/') && !extension.is_empty()).then_some(stem)
}

fn collect_asset_references(value: &Value, references: &mut Vec<String>) {
  match value {
    Value::Object(map) => {
      for (key, value) in map {
        if matches!(key.as_str(), "sourceId" | "source_id")
          && let Some(value) = value.as_str()
          && !value.trim().is_empty()
        {
          references.push(value.trim().trim_start_matches('/').to_string());
        }
        collect_asset_references(value, references);
      }
    }
    Value::Array(values) => {
      for value in values {
        collect_asset_references(value, references);
      }
    }
    _ => {}
  }
}

fn asset_reference_candidates(reference: &str) -> Vec<String> {
  let normalized = reference.trim_start_matches('/');
  let mut values = vec![normalized.to_string()];
  if !normalized.starts_with("assets/") {
    values.push(format!("assets/{normalized}"));
  }
  if let Some(value) = normalized.strip_prefix("workspace/") {
    values.push(value.to_string());
    if !value.starts_with("assets/") {
      values.push(format!("assets/{value}"));
    }
  }
  values.sort();
  values.dedup();
  values
}

/// Validate and decode the neutral upstream snapshot structure. Asset bytes
/// are hashed one entry at a time and are not retained in the returned model.
pub fn validate_snapshot_archive(bytes: &[u8], limits: ArchiveLimits) -> Result<SnapshotArchive, ArchiveError> {
  validate_snapshot_archive_reader(open_zip(bytes)?, limits)
}

/// Validate a snapshot archive directly from a staged seekable reader. This is
/// the worker-facing path and avoids materializing the complete upload in RAM.
pub fn validate_snapshot_archive_reader<R: Read + Seek>(
  mut archive: ZipArchive<R>,
  limits: ArchiveLimits,
) -> Result<SnapshotArchive, ArchiveError> {
  let index = inspect_zip_archive(&mut archive, limits)?;
  if index.entries.iter().any(|entry| {
    if entry.ignored || entry.directory || is_snapshot_json_path(&entry.name) {
      return false;
    }
    let base = entry.name.rsplit('/').next().unwrap_or_default();
    !base.eq_ignore_ascii_case("info.json") && normalize_asset_key(&entry.name).is_none()
  }) {
    return Err(ArchiveError::InvalidSnapshot(
      "SNAPSHOT_ENTRY_UNSUPPORTED: workspace snapshot archive contains an unsupported entry".to_string(),
    ));
  }
  let snapshot_names = index
    .entries
    .iter()
    .filter(|entry| !entry.ignored && !entry.directory && is_snapshot_json_path(&entry.name))
    .map(|entry| (entry.name.clone(), entry.archive_name.clone()))
    .collect::<Vec<_>>();
  if snapshot_names.is_empty() {
    return Err(ArchiveError::InvalidSnapshot(
      "SNAPSHOT_ENTRY_MISSING: workspace snapshot archive has no document snapshots".to_string(),
    ));
  }

  let info_names = index
    .entries
    .iter()
    .filter(|entry| {
      !entry.ignored
        && !entry.directory
        && entry
          .name
          .rsplit('/')
          .next()
          .is_some_and(|name| name.eq_ignore_ascii_case("info.json"))
    })
    .map(|entry| (entry.name.clone(), entry.archive_name.clone()))
    .collect::<Vec<_>>();
  if info_names.len() > 1 {
    return Err(ArchiveError::InvalidSnapshot(
      "INFO_JSON_DUPLICATE: workspace snapshot archive contains multiple info records".to_string(),
    ));
  }

  let asset_names = index
    .entries
    .iter()
    .filter_map(|entry| {
      (!entry.ignored && !entry.directory)
        .then(|| normalize_asset_key(&entry.name))
        .flatten()
        .map(|key| (entry.archive_name.clone(), key, entry.size_bytes))
    })
    .collect::<Vec<_>>();
  let mut assets_by_key = HashMap::<String, DecodedAsset>::with_capacity(asset_names.len());
  let mut asset_alias_index = HashMap::<String, String>::new();
  for (entry_name, source_key, size_bytes) in asset_names {
    let content_hash = hash_entry(&mut archive, &entry_name, limits.max_entry_bytes)?;
    for alias in asset_aliases(&source_key) {
      if let Some(existing_hash) = asset_alias_index.insert(alias, content_hash.clone())
        && existing_hash != content_hash
      {
        return Err(ArchiveError::InvalidSnapshot(
          "SNAPSHOT_ASSET_ALIAS_CONFLICT: workspace snapshot archive has an ambiguous asset alias".to_string(),
        ));
      }
    }
    if let Some(existing) = assets_by_key.get(&source_key)
      && existing.content_hash != content_hash
    {
      return Err(ArchiveError::InvalidSnapshot(
        "SNAPSHOT_ASSET_ALIAS_CONFLICT: workspace snapshot archive has an ambiguous asset alias".to_string(),
      ));
    }
    assets_by_key.entry(source_key.clone()).or_insert(DecodedAsset {
      source_key,
      size_bytes,
      content_hash,
    });
  }

  let mut documents = Vec::with_capacity(snapshot_names.len());
  for (snapshot_index, (_, archive_name)) in snapshot_names.into_iter().enumerate() {
    let mut entry = archive
      .by_name(&archive_name)
      .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be opened".to_string()))?;
    let size_bytes = entry.size();
    let value: Value =
      serde_json::from_reader((&mut entry).take(limits.max_entry_bytes.saturating_add(1))).map_err(|_| {
        ArchiveError::InvalidSnapshot(format!(
          "SNAPSHOT_JSON_INVALID: workspace document snapshot at /snapshots/{snapshot_index} is not valid JSON"
        ))
      })?;
    let object = value.as_object().ok_or_else(|| {
      ArchiveError::InvalidSnapshot(format!(
        "SNAPSHOT_STRUCTURE_INVALID: workspace document snapshot at /snapshots/{snapshot_index} must be an object"
      ))
    })?;
    let has_id = object
      .get("meta")
      .and_then(Value::as_object)
      .and_then(|meta| meta.get("id"))
      .and_then(Value::as_str)
      .is_some_and(|id| !id.trim().is_empty());
    if !has_id {
      return Err(ArchiveError::InvalidSnapshot(format!(
        "SNAPSHOT_META_ID_MISSING: workspace document snapshot is missing /snapshots/{snapshot_index}/meta/id"
      )));
    }
    let Some(blocks) = object.get("blocks") else {
      return Err(ArchiveError::InvalidSnapshot(format!(
        "SNAPSHOT_BLOCKS_MISSING: workspace document snapshot is missing /snapshots/{snapshot_index}/blocks"
      )));
    };
    if !blocks.is_array() && !blocks.is_object() {
      return Err(ArchiveError::InvalidSnapshot(format!(
        "SNAPSHOT_BLOCKS_INVALID: workspace document snapshot has invalid /snapshots/{snapshot_index}/blocks"
      )));
    }
    let mut references = Vec::new();
    collect_asset_references(&value, &mut references);
    for reference in references {
      if !asset_reference_candidates(&reference)
        .iter()
        .any(|candidate| asset_alias_index.contains_key(candidate))
      {
        return Err(ArchiveError::MissingAsset(format!(
          "SNAPSHOT_ASSET_REFERENCE_MISSING: workspace document snapshot references a missing declared asset at /snapshots/{snapshot_index}"
        )));
      }
    }
    documents.push(SnapshotDocument { value, size_bytes });
  }

  let info = info_names
    .first()
    .map(|(_, archive_name)| {
      let mut entry = archive
        .by_name(archive_name)
        .map_err(|_| ArchiveError::Invalid("workspace archive entry cannot be opened".to_string()))?;
      let value: Value =
        serde_json::from_reader((&mut entry).take(limits.max_entry_bytes.saturating_add(1))).map_err(|_| {
          ArchiveError::InvalidSnapshot(
            "INFO_JSON_INVALID: workspace snapshot info record is not valid JSON".to_string(),
          )
        })?;
      value.as_object().ok_or_else(|| {
        ArchiveError::InvalidSnapshot("INFO_JSON_INVALID: workspace snapshot info record must be an object".to_string())
      })?;
      Ok(value)
    })
    .transpose()?;

  let mut assets = assets_by_key.into_values().collect::<Vec<_>>();
  assets.sort_by(|left, right| left.source_key.cmp(&right.source_key));
  let workspace_tags = serde_json::from_value(
    info
      .as_ref()
      .and_then(|info| info.get("workspaceTags"))
      .cloned()
      .unwrap_or_else(|| serde_json::json!([])),
  )
  .map_err(|_| ArchiveError::InvalidSnapshot("INFO_LABELS_INVALID: portable label catalog is invalid".into()))?;
  Ok(SnapshotArchive {
    workspace_tags,
    index,
    info,
    documents,
    assets,
  })
}
