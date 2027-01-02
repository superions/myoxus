//! Blob storage adapter backed by opendal (local filesystem or S3).
//!
//! [`StorageAdapter`] implements [`BlobStoragePort`] and supports two storage
//! backends:
//!
//! - **Filesystem** (`StorageBackend::Fs`): writes are atomic (write-to-temp
//!   then rename with size verification) to avoid partial files.
//! - **S3** (`StorageBackend::S3`): writes, reads, and deletes are retried up
//!   to `S3_MAX_ATTEMPTS` times with exponential back-off and a per-attempt
//!   timeout of `DEFAULT_S3_IO_TIMEOUT` (configurable).
//!
//! Multipart uploads are simulated in-process using temporary part files
//! that are concatenated on completion.

use async_trait::async_trait;
use bytes::Bytes;
use chrono::{DateTime, Utc};
use futures_util::TryStreamExt;
use opendal::services::{Fs, S3};
use opendal::{Metadata, Operator};
use std::collections::{BTreeSet, HashMap};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;
use tokio::io::{AsyncReadExt, AsyncWriteExt};
use tokio::sync::RwLock;
use tracing::{debug, error, info, instrument, warn};
use uuid::Uuid;

use myoxus_application::ports::{
  BlobListPage, BlobListRequest, BlobObjectMetadata, BlobPathWriteRequest, BlobReadResponse, BlobStoragePort,
  BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest, MultipartCreateResponse, MultipartPartUrlRequest,
  MultipartPartUrlResponse, PortError, PortResult,
};

/// Which storage backend the adapter is using.
#[derive(Debug, Clone, Copy)]
enum StorageBackend {
  /// Local filesystem via opendal `Fs` service.
  Fs,
  /// Amazon S3 (or S3-compatible) via opendal `S3` service.
  S3,
}

/// Default per-attempt I/O timeout for S3 operations.
const DEFAULT_S3_IO_TIMEOUT: Duration = Duration::from_secs(15);

/// Default maximum number of attempts for each S3 operation before giving up.
const DEFAULT_S3_MAX_ATTEMPTS: usize = 3;

/// Bounded streaming chunk size (256 KiB) for path-backed object reads/writes.
///
/// Keeping reads and writes strictly chunked ensures multi-MiB backups,
/// restores, and imports never buffer full object payloads in memory.
const STREAM_CHUNK_SIZE: usize = 256 * 1024;

/// Upper bound on a single [`BlobStoragePort::list_prefix`] page to prevent
/// unbounded per-call memory growth from accidental huge limits.
const MAX_LIST_PAGE_LIMIT: usize = 10_000;

/// Maximum per-request keys requested from S3 `ListObjectsV2` (AWS/MinIO spec cap).
const S3_LIST_PAGE_CAP: usize = 1_000;

/// Reject object keys that are empty, rooted, trailing-slash directory markers,
/// contain backslashes or NUL bytes, or include `.` / `..` / empty segments.
///
/// This invariant is enforced before invoking OpenDAL so neither `Fs` nor `S3`
/// can escape the configured storage root or normalize away traversal segments.
fn validate_object_key(key: &str) -> PortResult<&str> {
  if key.is_empty() {
    return Err(PortError::InvalidInput("blob key must not be empty".to_string()));
  }
  if key.contains('\0') || key.contains('\\') {
    return Err(PortError::InvalidInput(
      "blob key contains forbidden control or backslash characters".to_string(),
    ));
  }
  if key.starts_with('/') || key.ends_with('/') {
    return Err(PortError::InvalidInput(
      "blob key must be a relative file path without leading or trailing slash".to_string(),
    ));
  }
  for segment in key.split('/') {
    if segment.is_empty() || segment == "." || segment == ".." {
      return Err(PortError::InvalidInput(
        "blob key contains invalid or traversal path segment".to_string(),
      ));
    }
  }
  Ok(key)
}

/// Reject list prefixes that could traverse outside the storage root.
///
/// Empty prefix `""` is allowed and lists from the configured root; a single
/// trailing `/` (for example `"avatars/"`) is allowed; leading `/`, `//`, `\`,
/// NUL bytes, and `.` / `..` segments are rejected fail-closed.
fn validate_list_prefix(prefix: &str) -> PortResult<&str> {
  if prefix.is_empty() {
    return Ok(prefix);
  }
  if prefix.contains('\0') || prefix.contains('\\') {
    return Err(PortError::InvalidInput(
      "list prefix contains forbidden control or backslash characters".to_string(),
    ));
  }
  if prefix.starts_with('/') || prefix.ends_with("//") {
    return Err(PortError::InvalidInput(
      "list prefix must be relative without leading or duplicate slashes".to_string(),
    ));
  }
  let trimmed = prefix.strip_suffix('/').unwrap_or(prefix);
  if trimmed.is_empty() {
    return Err(PortError::InvalidInput(
      "list prefix must use empty string rather than root slash".to_string(),
    ));
  }
  for segment in trimmed.split('/') {
    if segment.is_empty() || segment == "." || segment == ".." {
      return Err(PortError::InvalidInput(
        "list prefix contains invalid or traversal path segment".to_string(),
      ));
    }
  }
  Ok(prefix)
}

fn parse_opendal_timestamp(metadata: &Metadata) -> Option<DateTime<Utc>> {
  metadata
    .last_modified()
    .and_then(|timestamp| timestamp.to_string().parse().ok())
}

fn metadata_to_blob_object(key: String, metadata: &Metadata) -> BlobObjectMetadata {
  BlobObjectMetadata {
    key,
    size: metadata.content_length(),
    content_type: metadata.content_type().map(str::to_owned),
    last_modified: parse_opendal_timestamp(metadata),
    etag: metadata.etag().map(str::to_owned),
  }
}

/// opendal-backed blob storage adapter.
pub struct StorageAdapter {
  /// The opendal operator (configured for either Fs or S3).
  op: Operator,
  /// Which backend is active.
  backend: StorageBackend,
  /// Root directory path when using [`StorageBackend::Fs`] (used for
  /// non-destructive live readiness `stat` checks).
  fs_root: Option<PathBuf>,
  /// Per-attempt I/O timeout for S3 operations.
  io_timeout: Duration,
  /// Maximum number of attempts for each S3 operation.
  s3_max_attempts: usize,
  /// In-process multipart upload sessions keyed by upload ID.
  multipart_sessions: Arc<RwLock<HashMap<Uuid, MultipartSession>>>,
}

/// Configuration for an S3 or S3-compatible storage backend.
pub struct S3StorageConfig<'a> {
  pub bucket: &'a str,
  pub prefix: Option<&'a str>,
  pub endpoint: Option<&'a str>,
  pub region: Option<&'a str>,
  pub access_key: Option<&'a str>,
  pub secret_key: Option<&'a str>,
  pub io_timeout_seconds: Option<u64>,
  pub max_retries: Option<usize>,
}

/// State for an in-progress multipart upload.
#[derive(Debug, Clone)]
struct MultipartSession {
  /// Final destination key for the assembled object.
  key: String,
  /// Part numbers that have been registered so far.
  parts: BTreeSet<i32>,
}

impl StorageAdapter {
  /// Create a `StorageAdapter` backed by the local filesystem at `root`.
  pub fn new_fs(root: &str) -> PortResult<Self> {
    let mut builder = Fs::default();
    builder = builder.root(root);

    let op = Operator::new(builder).map_err(|e| PortError::Transport(e.to_string()))?;

    info!(root, "initialized local fs storage adapter");
    Ok(Self {
      op,
      backend: StorageBackend::Fs,
      fs_root: Some(PathBuf::from(root)),
      io_timeout: DEFAULT_S3_IO_TIMEOUT,
      s3_max_attempts: DEFAULT_S3_MAX_ATTEMPTS,
      multipart_sessions: Arc::new(RwLock::new(HashMap::new())),
    })
  }

  /// Create a `StorageAdapter` backed by an S3 (or S3-compatible) bucket.
  ///
  /// `io_timeout_seconds` sets the per-attempt I/O timeout for S3 operations.
  /// Pass `None` to use the default (15 s).
  ///
  /// `max_retries` sets the maximum number of retry attempts for each S3 operation.
  /// Pass `None` to use the default (3).
  pub fn new_s3(
    config: S3StorageConfig<'_>,
    additional_ca: Option<&crate::tls::ValidatedCaBundle>,
  ) -> PortResult<Self> {
    // OpenDAL requires explicit service registration with default features off.
    crate::tls::initialize_crypto_provider();
    // OpenDAL 0.60 requires an explicit reqsign CryptoProvider when default features are off.
    let _ = reqsign_crypto_rustcrypto::RustCryptoProvider::install_default();
    opendal::init_default_registry();
    // Each operator owns its trust. Never replace a process-global transport or
    // drop public roots when adding the immutable bootstrap bundle.
    let mut http = reqwest::Client::builder();
    if let Some(bundle) = additional_ca {
      let roots = bundle
        .certificates()
        .iter()
        .map(|der| reqwest::Certificate::from_der(der))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| PortError::Transport("invalid OpenDAL bootstrap CA roots".into()))?;
      http = http.tls_certs_merge(roots);
    }
    let http = http
      .build()
      .map_err(|_| PortError::Transport("OpenDAL TLS client initialization failed".into()))?;
    let context = opendal::OperationContext::new().with_http_transport(opendal::HttpTransporter::new(
      opendal_http_transport_reqwest::ReqwestTransport::new(http),
    ));
    let mut builder = S3::default();
    builder = builder.bucket(config.bucket);
    if let Some(p) = config.prefix {
      builder = builder.root(p);
    }
    if let Some(e) = config.endpoint {
      builder = builder.endpoint(e);
    }
    if let Some(r) = config.region {
      builder = builder.region(r);
    }
    if let Some(ak) = config.access_key {
      builder = builder.access_key_id(ak);
    }
    if let Some(sk) = config.secret_key {
      builder = builder.secret_access_key(sk);
    }

    let op = Operator::new(builder).map_err(|e| PortError::Transport(e.to_string()))?;

    let op = op.with_context(context);
    let io_timeout = config
      .io_timeout_seconds
      .map(Duration::from_secs)
      .unwrap_or(DEFAULT_S3_IO_TIMEOUT);
    let s3_max_attempts = config.max_retries.unwrap_or(DEFAULT_S3_MAX_ATTEMPTS);
    info!(
      bucket = config.bucket,
      prefix = ?config.prefix,
      endpoint = ?config.endpoint,
      io_timeout_secs = io_timeout.as_secs(),
      s3_max_attempts,
      "initialized s3 storage adapter"
    );
    Ok(Self {
      op,
      backend: StorageBackend::S3,
      fs_root: None,
      io_timeout,
      s3_max_attempts,
      multipart_sessions: Arc::new(RwLock::new(HashMap::new())),
    })
  }

  /// Borrow a clone of the underlying opendal operator.
  ///
  /// Used by typed sub-stores (e.g. [`crate::pdf_export::PdfBlobStore`],
  /// [`TextDocPackageStore`]) that want to share the same backend configuration
  /// (Fs vs. S3) but enforce their own path conventions on top of it.
  pub fn operator(&self) -> Operator {
    self.op.clone()
  }

  fn multipart_part_key(upload_id: Uuid, part_number: i32) -> String {
    format!("__multipart/{upload_id}/{part_number:05}")
  }

  #[instrument(skip_all, level = "trace")]
  async fn read_multipart_part(&self, upload_id: Uuid, part_number: i32) -> PortResult<Bytes> {
    let key = Self::multipart_part_key(upload_id, part_number);
    self
      .op
      .read(&key)
      .await
      .map(|b| b.to_bytes())
      .map_err(|e| Self::map_storage_error(&key, e))
  }

  #[instrument(skip_all, level = "trace")]
  async fn delete_multipart_part(&self, upload_id: Uuid, part_number: i32) {
    let key = Self::multipart_part_key(upload_id, part_number);
    let _ = self.op.delete(&key).await;
  }

  #[instrument(skip_all, level = "trace")]
  async fn write_blob_fs_atomic(&self, req: &BlobWriteRequest) -> PortResult<()> {
    let temp_key = format!("{}.tmp-{}", req.key, Uuid::new_v4());
    debug!(key = %req.key, temp_key, size = req.body.len(), "writing blob through fs atomic path");

    self
      .op
      .write(&temp_key, req.body.clone())
      .await
      .map_err(|e| PortError::Transport(e.to_string()))?;

    // Verify write before commit: reject partial writes early.
    let stat = self
      .op
      .stat(&temp_key)
      .await
      .map_err(|e| PortError::Transport(e.to_string()))?;
    if stat.content_length() != req.body.len() as u64 {
      warn!(
        key = %req.key,
        temp_key,
        expected_size = req.body.len(),
        actual_size = stat.content_length(),
        "atomic fs write verification failed on size check"
      );
      let _ = self.op.delete(&temp_key).await;
      return Err(PortError::Transport(
        "atomic fs write size verification failed".to_string(),
      ));
    }

    self.op.rename(&temp_key, &req.key).await.map_err(|e| {
      error!(key = %req.key, temp_key, error = %e, "failed to commit atomic fs write");
      PortError::Transport(e.to_string())
    })?;
    Ok(())
  }

  fn map_storage_error(key: &str, err: opendal::Error) -> PortError {
    if err.kind() == opendal::ErrorKind::NotFound {
      return PortError::NotFound(key.to_string());
    }
    PortError::Transport(err.to_string())
  }

  fn max_attempts(&self) -> usize {
    match self.backend {
      StorageBackend::Fs => 1,
      StorageBackend::S3 => self.s3_max_attempts.max(1),
    }
  }

  async fn run_io_with_timeout<T, F>(&self, op_label: &'static str, fut: F) -> PortResult<T>
  where
    F: std::future::Future<Output = PortResult<T>>,
  {
    match self.backend {
      StorageBackend::Fs => fut.await,
      StorageBackend::S3 => tokio::time::timeout(self.io_timeout, fut)
        .await
        .map_err(|_| PortError::Transport(format!("s3 {op_label} timeout after {}s", self.io_timeout.as_secs())))?,
    }
  }

  /// Perform one streaming upload attempt from `req.path` to `req.key`.
  ///
  /// For `Fs`, writes to a sibling temporary key and atomically renames after
  /// verifying the stored size. On any failure, aborts the writer and cleans
  /// up the temporary object so no partial data survives.
  async fn write_blob_from_path_once(&self, req: &BlobPathWriteRequest) -> PortResult<()> {
    let write_key = match self.backend {
      StorageBackend::Fs => format!("{}.tmp-{}", req.key, Uuid::new_v4()),
      StorageBackend::S3 => req.key.clone(),
    };
    let mut writer = self
      .run_io_with_timeout("writer_open", async {
        let res = if let Some(content_type) = req.content_type.as_deref() {
          self.op.writer_with(&write_key).content_type(content_type).await
        } else {
          self.op.writer(&write_key).await
        };
        res.map_err(|error| PortError::Transport(error.to_string()))
      })
      .await?;

    let mut file = tokio::fs::File::open(&req.path)
      .await
      .map_err(|error| PortError::Transport(error.to_string()))?;
    let mut buffer = vec![0_u8; STREAM_CHUNK_SIZE];
    let mut total_sent = 0_u64;
    loop {
      let read = file
        .read(&mut buffer)
        .await
        .map_err(|error| PortError::Transport(error.to_string()))?;
      if read == 0 {
        break;
      }
      total_sent = total_sent
        .checked_add(read as u64)
        .ok_or_else(|| PortError::InvalidInput("path-backed blob size overflow".to_string()))?;
      let chunk = Bytes::copy_from_slice(&buffer[..read]);
      let write_res = self
        .run_io_with_timeout("writer_chunk", async {
          writer
            .write(chunk)
            .await
            .map_err(|error| PortError::Transport(error.to_string()))
        })
        .await;
      if let Err(error) = write_res {
        let _ = writer.abort().await;
        if matches!(self.backend, StorageBackend::Fs) {
          let _ = self.op.delete(&write_key).await;
        }
        return Err(error);
      }
    }
    if total_sent != req.expected_size {
      let _ = writer.abort().await;
      if matches!(self.backend, StorageBackend::Fs) {
        let _ = self.op.delete(&write_key).await;
      }
      return Err(PortError::InvalidInput(
        "path-backed blob size changed while streaming".to_string(),
      ));
    }

    if let Err(error) = self
      .run_io_with_timeout("writer_close", async {
        writer
          .close()
          .await
          .map_err(|error| PortError::Transport(error.to_string()))
      })
      .await
    {
      if matches!(self.backend, StorageBackend::Fs) {
        let _ = self.op.delete(&write_key).await;
      }
      return Err(error);
    }

    let stat = self
      .run_io_with_timeout("writer_verify_stat", async {
        self
          .op
          .stat(&write_key)
          .await
          .map_err(|error| PortError::Transport(error.to_string()))
      })
      .await?;
    if stat.content_length() != req.expected_size {
      let _ = self.op.delete(&write_key).await;
      return Err(PortError::Transport("path-backed blob verification failed".to_string()));
    }
    if matches!(self.backend, StorageBackend::Fs)
      && let Err(error) = self.op.rename(&write_key, &req.key).await
    {
      let _ = self.op.delete(&write_key).await;
      return Err(PortError::Transport(error.to_string()));
    }
    Ok(())
  }

  /// Stream one download attempt from `key` into a sibling temporary file and
  /// atomically rename onto `dest` only after full byte-count verification.
  async fn read_blob_to_path_once(&self, key: &str, dest: &Path) -> PortResult<BlobObjectMetadata> {
    let metadata = self
      .run_io_with_timeout("stat", async {
        self
          .op
          .stat(key)
          .await
          .map_err(|error| Self::map_storage_error(key, error))
      })
      .await?;
    if !metadata.is_file() {
      return Err(PortError::NotFound(key.to_string()));
    }
    let expected_size = metadata.content_length();

    let parent = dest.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(parent_dir) = parent {
      tokio::fs::create_dir_all(parent_dir)
        .await
        .map_err(|error| PortError::Transport(format!("failed to create destination directory: {error}")))?;
    }
    let file_name = dest
      .file_name()
      .and_then(|name| name.to_str())
      .filter(|name| !name.is_empty() && *name != "." && *name != "..")
      .ok_or_else(|| PortError::InvalidInput("destination path must point to a file".to_string()))?;
    let temp_name = format!(".{file_name}.tmp-{}", Uuid::new_v4());
    let temp_path = match parent {
      Some(dir) => dir.join(temp_name),
      None => PathBuf::from(temp_name),
    };

    let stream_result: PortResult<u64> = async {
      let reader = self
        .run_io_with_timeout("reader_open", async {
          self
            .op
            .reader_with(key)
            .concurrent(1)
            .chunk(STREAM_CHUNK_SIZE)
            .await
            .map_err(|error| Self::map_storage_error(key, error))
        })
        .await?;
      let mut stream = self
        .run_io_with_timeout("reader_stream", async {
          reader
            .into_bytes_stream(..)
            .await
            .map_err(|error| Self::map_storage_error(key, error))
        })
        .await?;

      let mut file = tokio::fs::File::create(&temp_path)
        .await
        .map_err(|error| PortError::Transport(error.to_string()))?;
      let mut bytes_written = 0_u64;
      while let Some(chunk) = self
        .run_io_with_timeout("reader_chunk", async {
          stream
            .try_next()
            .await
            .map_err(|error| PortError::Transport(error.to_string()))
        })
        .await?
      {
        bytes_written = bytes_written
          .checked_add(chunk.len() as u64)
          .ok_or_else(|| PortError::Transport("blob size overflow during streaming read".to_string()))?;
        if bytes_written > expected_size {
          return Err(PortError::Transport(
            "blob grew past expected size during streaming read".to_string(),
          ));
        }
        file
          .write_all(&chunk)
          .await
          .map_err(|error| PortError::Transport(error.to_string()))?;
      }
      file
        .flush()
        .await
        .map_err(|error| PortError::Transport(error.to_string()))?;
      drop(file);

      if bytes_written != expected_size {
        return Err(PortError::Transport(format!(
          "streaming read size mismatch for {key}: expected {expected_size}, got {bytes_written}"
        )));
      }
      Ok(bytes_written)
    }
    .await;

    match stream_result {
      Ok(bytes_written) => {
        if let Err(error) = tokio::fs::rename(&temp_path, dest).await {
          let _ = tokio::fs::remove_file(&temp_path).await;
          return Err(PortError::Transport(format!(
            "failed to commit streamed blob file: {error}"
          )));
        }
        let mut obj = metadata_to_blob_object(key.to_string(), &metadata);
        obj.size = bytes_written;
        Ok(obj)
      }
      Err(error) => {
        let _ = tokio::fs::remove_file(&temp_path).await;
        Err(error)
      }
    }
  }

  /// Perform one paginated prefix-listing attempt in deterministic
  /// lexicographical key order.
  ///
  /// On `Fs`, always passing `start_after` (using `""` on page 1) activates
  /// OpenDAL's sorted directory walker so pagination order matches `S3`
  /// `ListObjectsV2` deterministically across pages.
  async fn list_prefix_once(&self, req: &BlobListRequest) -> PortResult<BlobListPage> {
    let lister_res = self
      .run_io_with_timeout("list_open", async {
        let mut builder = self.op.lister_with(&req.prefix).recursive(true);
        match self.backend {
          StorageBackend::Fs => {
            builder = builder.start_after(req.cursor.as_deref().unwrap_or(""));
          }
          StorageBackend::S3 => {
            builder = builder.limit(req.limit.saturating_add(1).min(S3_LIST_PAGE_CAP));
            if let Some(cursor) = req.cursor.as_deref() {
              builder = builder.start_after(cursor);
            }
          }
        }
        builder
          .await
          .map_err(|error| Self::map_storage_error(&req.prefix, error))
      })
      .await;

    let mut lister = match lister_res {
      Ok(lister) => lister,
      Err(PortError::NotFound(_)) => {
        return Ok(BlobListPage {
          objects: Vec::new(),
          next_cursor: None,
        });
      }
      Err(error) => return Err(error),
    };

    let mut objects = Vec::with_capacity(req.limit.min(S3_LIST_PAGE_CAP));
    let mut has_more = false;
    loop {
      let next_entry = self
        .run_io_with_timeout("list_next", async {
          lister
            .try_next()
            .await
            .map_err(|error| Self::map_storage_error(&req.prefix, error))
        })
        .await;
      let entry = match next_entry {
        Ok(Some(entry)) => entry,
        Ok(None) => break,
        Err(PortError::NotFound(_)) => break,
        Err(error) => return Err(error),
      };
      if !entry.metadata().is_file() {
        continue;
      }
      let key = entry.path().trim_start_matches('/');
      if !key.starts_with(&req.prefix) {
        continue;
      }
      if let Some(cursor) = req.cursor.as_deref()
        && key <= cursor
      {
        continue;
      }
      if objects.len() >= req.limit {
        has_more = true;
        break;
      }
      objects.push(metadata_to_blob_object(key.to_string(), entry.metadata()));
    }

    let next_cursor = if has_more {
      objects.last().map(|obj| obj.key.clone())
    } else {
      None
    };
    Ok(BlobListPage { objects, next_cursor })
  }
}

#[async_trait]
impl BlobStoragePort for StorageAdapter {
  #[instrument(skip(self, req))]
  async fn write_blob(&self, req: BlobWriteRequest) -> PortResult<()> {
    validate_object_key(&req.key)?;
    let expected_size = req.body.len();
    debug!(key = %req.key, size = expected_size, "writing blob");
    match self.backend {
      StorageBackend::Fs => self.write_blob_fs_atomic(&req).await?,
      StorageBackend::S3 => {
        let mut last_error = None;
        for attempt in 1..=self.s3_max_attempts {
          let write_fut = if let Some(ct) = req.content_type.as_deref() {
            self.op.write_with(&req.key, req.body.clone()).content_type(ct)
          } else {
            self.op.write_with(&req.key, req.body.clone())
          };
          let write_result = tokio::time::timeout(self.io_timeout, write_fut).await;
          match write_result {
            Ok(Ok(_metadata)) => {
              debug!(key = %req.key, attempt, "s3 write succeeded");
              last_error = None;
              break;
            }
            Ok(Err(err)) => {
              warn!(key = %req.key, attempt, error = %err, "s3 write failed");
              last_error = Some(Self::map_storage_error(&req.key, err));
            }
            Err(_) => {
              warn!(key = %req.key, attempt, timeout_secs = self.io_timeout.as_secs(), "s3 write timed out");
              last_error = Some(PortError::Transport(format!(
                "s3 write timeout after {}s",
                self.io_timeout.as_secs()
              )));
            }
          }
          if last_error.is_some() && attempt < self.s3_max_attempts {
            let backoff = Duration::from_millis(100 * attempt as u64);
            tokio::time::sleep(backoff).await;
          }
        }
        if let Some(err) = last_error {
          error!(key = %req.key, error = %err, "s3 write failed after retries");
          return Err(err);
        }
      }
    }

    // Verify-read contract: read metadata right after write.
    let stat = self
      .op
      .stat(&req.key)
      .await
      .map_err(|e| PortError::Transport(e.to_string()))?;
    if stat.content_length() == 0 && expected_size > 0 {
      warn!(key = %req.key, expected_size, "write verification returned empty object for non-empty payload");
      return Err(PortError::Transport(
        "write verification failed after blob write".to_string(),
      ));
    }
    Ok(())
  }

  #[instrument(skip(self, req), fields(key = %req.key, expected_size = req.expected_size))]
  async fn write_blob_from_path(&self, req: BlobPathWriteRequest) -> PortResult<()> {
    validate_object_key(&req.key)?;
    let metadata = tokio::fs::metadata(&req.path)
      .await
      .map_err(|error| PortError::Transport(error.to_string()))?;
    if metadata.len() != req.expected_size {
      return Err(PortError::InvalidInput(
        "path-backed blob size does not match the declared size".to_string(),
      ));
    }

    let attempts = self.max_attempts();
    let mut last_error = None;
    for attempt in 1..=attempts {
      match self.write_blob_from_path_once(&req).await {
        Ok(()) => return Ok(()),
        Err(err @ PortError::InvalidInput(_)) | Err(err @ PortError::NotFound(_)) => return Err(err),
        Err(err) => {
          warn!(key = %req.key, attempt, error = %err, "path-backed blob write attempt failed");
          last_error = Some(err);
          if attempt < attempts {
            tokio::time::sleep(Duration::from_millis(100 * attempt as u64)).await;
          }
        }
      }
    }
    Err(last_error.unwrap_or_else(|| PortError::Transport("path-backed blob write failed".to_string())))
  }

  #[instrument(skip(self))]
  async fn read_blob(&self, key: &str) -> PortResult<BlobReadResponse> {
    validate_object_key(key)?;
    debug!(key, "reading blob");
    let data = match self.backend {
      StorageBackend::Fs => self.op.read(key).await.map_err(|e| Self::map_storage_error(key, e))?,
      StorageBackend::S3 => {
        let mut last_error = None;
        let mut read_data = None;
        for attempt in 1..=self.s3_max_attempts {
          let read_result = tokio::time::timeout(self.io_timeout, self.op.read(key)).await;
          match read_result {
            Ok(Ok(bytes)) => {
              debug!(key, attempt, "s3 read succeeded");
              read_data = Some(bytes);
              last_error = None;
              break;
            }
            Ok(Err(err)) => {
              warn!(key, attempt, error = %err, "s3 read failed");
              last_error = Some(Self::map_storage_error(key, err));
            }
            Err(_) => {
              warn!(
                key,
                attempt,
                timeout_secs = self.io_timeout.as_secs(),
                "s3 read timed out"
              );
              last_error = Some(PortError::Transport(format!(
                "s3 read timeout after {}s",
                self.io_timeout.as_secs()
              )));
            }
          }
          if last_error.is_some() && attempt < self.s3_max_attempts {
            let backoff = Duration::from_millis(100 * attempt as u64);
            tokio::time::sleep(backoff).await;
          }
        }
        match (read_data, last_error) {
          (Some(bytes), _) => bytes,
          (None, Some(err)) => {
            error!(key, error = %err, "s3 read failed after retries");
            return Err(err);
          }
          (None, None) => return Err(PortError::Transport("s3 read failed without error".to_string())),
        }
      }
    };

    let metadata = self.op.stat(key).await.ok();

    Ok(BlobReadResponse {
      key: key.to_string(),
      content_type: metadata.as_ref().and_then(|m| m.content_type().map(|s| s.to_string())),
      data: data.to_bytes(),
      last_modified: metadata
        .as_ref()
        .and_then(|metadata| metadata.last_modified())
        .and_then(|timestamp| timestamp.to_string().parse().ok()),
      content_length: metadata.as_ref().map(|m| m.content_length()).unwrap_or(0),
    })
  }

  #[instrument(skip_all)]
  async fn read_blob_bounded(&self, key: &str, max_bytes: u64) -> PortResult<BlobReadResponse> {
    validate_object_key(key)?;
    let end = max_bytes
      .checked_add(1)
      .ok_or_else(|| PortError::InvalidInput("invalid blob read limit".into()))?;
    tokio::time::timeout(self.io_timeout, async {
      let metadata = self
        .op
        .stat(key)
        .await
        .map_err(|error| Self::map_storage_error(key, error))?;
      if metadata.content_length() > max_bytes {
        return Err(PortError::InvalidInput(
          "blob exceeds the configured input limit".into(),
        ));
      }
      // Open-ended reads may end before the limit. Fixed oversized ranges are
      // invalid on FS. Single, bounded chunks avoid full-object allocation even
      // if the object grows between the metadata check and reader creation.
      let reader = self
        .op
        .reader_with(key)
        .concurrent(1)
        .chunk(end.min(8192) as usize)
        .await
        .map_err(|error| Self::map_storage_error(key, error))?;
      let mut stream = reader
        .into_bytes_stream(..)
        .await
        .map_err(|error| Self::map_storage_error(key, error))?;
      let capacity =
        usize::try_from(metadata.content_length()).map_err(|_| PortError::InvalidInput("invalid blob size".into()))?;
      let mut data = Vec::with_capacity(capacity);
      while let Some(chunk) = stream
        .try_next()
        .await
        .map_err(|error| PortError::Transport(error.to_string()))?
      {
        let size = (data.len() as u64)
          .checked_add(chunk.len() as u64)
          .ok_or_else(|| PortError::InvalidInput("invalid blob size".into()))?;
        if size > max_bytes || size > metadata.content_length() {
          return Err(PortError::InvalidInput("blob size changed during read".into()));
        }
        data.extend_from_slice(&chunk);
      }
      let current = self
        .op
        .stat(key)
        .await
        .map_err(|error| Self::map_storage_error(key, error))?;
      if data.len() as u64 != metadata.content_length()
        || current.content_length() != metadata.content_length()
        || current.etag() != metadata.etag()
        || current.last_modified() != metadata.last_modified()
      {
        return Err(PortError::InvalidInput("blob size changed during read".into()));
      }
      Ok(BlobReadResponse {
        key: key.into(),
        content_type: metadata.content_type().map(str::to_owned),
        content_length: data.len() as u64,
        data: data.into(),
        last_modified: metadata
          .last_modified()
          .and_then(|timestamp| timestamp.to_string().parse().ok()),
      })
    })
    .await
    .map_err(|_| PortError::Transport("bounded blob read deadline exceeded".into()))?
  }

  #[instrument(skip(self, dest), fields(key))]
  async fn read_blob_to_path(&self, key: &str, dest: &Path) -> PortResult<BlobObjectMetadata> {
    validate_object_key(key)?;
    let attempts = self.max_attempts();
    let mut last_error = None;
    for attempt in 1..=attempts {
      match self.read_blob_to_path_once(key, dest).await {
        Ok(meta) => return Ok(meta),
        Err(err @ PortError::InvalidInput(_)) | Err(err @ PortError::NotFound(_)) => return Err(err),
        Err(err) => {
          warn!(key, attempt, error = %err, "streaming path-backed blob read attempt failed");
          last_error = Some(err);
          if attempt < attempts {
            tokio::time::sleep(Duration::from_millis(100 * attempt as u64)).await;
          }
        }
      }
    }
    Err(last_error.unwrap_or_else(|| PortError::Transport("streaming blob read failed".to_string())))
  }

  #[instrument(skip(self), fields(key))]
  async fn stat_object(&self, key: &str) -> PortResult<BlobObjectMetadata> {
    validate_object_key(key)?;
    let attempts = self.max_attempts();
    let mut last_error = None;
    for attempt in 1..=attempts {
      let res = self
        .run_io_with_timeout("stat", async {
          self
            .op
            .stat(key)
            .await
            .map_err(|error| Self::map_storage_error(key, error))
        })
        .await;
      match res {
        Ok(metadata) => {
          if !metadata.is_file() {
            return Err(PortError::NotFound(key.to_string()));
          }
          return Ok(metadata_to_blob_object(key.to_string(), &metadata));
        }
        Err(err @ PortError::NotFound(_)) | Err(err @ PortError::InvalidInput(_)) => return Err(err),
        Err(err) => {
          warn!(key, attempt, error = %err, "object stat attempt failed");
          last_error = Some(err);
          if attempt < attempts {
            tokio::time::sleep(Duration::from_millis(100 * attempt as u64)).await;
          }
        }
      }
    }
    Err(last_error.unwrap_or_else(|| PortError::Transport("object stat failed".to_string())))
  }

  #[instrument(skip(self, req), fields(prefix = %req.prefix, limit = req.limit))]
  async fn list_prefix(&self, req: BlobListRequest) -> PortResult<BlobListPage> {
    validate_list_prefix(&req.prefix)?;
    if req.limit == 0 || req.limit > MAX_LIST_PAGE_LIMIT {
      return Err(PortError::InvalidInput(format!(
        "list limit must be between 1 and {MAX_LIST_PAGE_LIMIT}"
      )));
    }
    if let Some(cursor) = req.cursor.as_deref() {
      validate_object_key(cursor)?;
    }

    let attempts = self.max_attempts();
    let mut last_error = None;
    for attempt in 1..=attempts {
      match self.list_prefix_once(&req).await {
        Ok(page) => return Ok(page),
        Err(err @ PortError::InvalidInput(_)) => return Err(err),
        Err(err) => {
          warn!(prefix = %req.prefix, attempt, error = %err, "prefix listing attempt failed");
          last_error = Some(err);
          if attempt < attempts {
            tokio::time::sleep(Duration::from_millis(100 * attempt as u64)).await;
          }
        }
      }
    }
    Err(last_error.unwrap_or_else(|| PortError::Transport("prefix listing failed".to_string())))
  }

  #[instrument(skip(self))]
  async fn delete_blob(&self, key: &str) -> PortResult<()> {
    validate_object_key(key)?;
    debug!(key, "deleting blob");
    match self.backend {
      StorageBackend::Fs => {
        if let Err(e) = self.op.delete(key).await {
          if e.kind() == opendal::ErrorKind::NotFound {
            debug!(key, "delete treated as idempotent because blob did not exist");
            return Ok(());
          }
          return Err(PortError::Transport(e.to_string()));
        }
      }
      StorageBackend::S3 => {
        let mut last_error = None;
        for attempt in 1..=self.s3_max_attempts {
          let delete_result = tokio::time::timeout(self.io_timeout, self.op.delete(key)).await;
          match delete_result {
            Ok(Ok(())) => {
              debug!(key, attempt, "s3 delete succeeded");
              last_error = None;
              break;
            }
            Ok(Err(err)) if err.kind() == opendal::ErrorKind::NotFound => {
              debug!(key, attempt, "s3 delete treated as idempotent for missing blob");
              last_error = None;
              break;
            }
            Ok(Err(err)) => {
              warn!(key, attempt, error = %err, "s3 delete failed");
              last_error = Some(PortError::Transport(err.to_string()));
            }
            Err(_) => {
              warn!(
                key,
                attempt,
                timeout_secs = self.io_timeout.as_secs(),
                "s3 delete timed out"
              );
              last_error = Some(PortError::Transport(format!(
                "s3 delete timeout after {}s",
                self.io_timeout.as_secs()
              )));
            }
          }
          if last_error.is_some() && attempt < self.s3_max_attempts {
            let backoff = Duration::from_millis(100 * attempt as u64);
            tokio::time::sleep(backoff).await;
          }
        }
        if let Some(err) = last_error {
          error!(key, error = %err, "s3 delete failed after retries");
          return Err(err);
        }
      }
    }
    Ok(())
  }

  #[instrument(skip_all)]
  async fn probe_readiness(&self) -> PortResult<()> {
    match self.backend {
      StorageBackend::Fs => {
        let Some(root) = &self.fs_root else {
          return Err(PortError::Transport("local storage root path is missing".to_string()));
        };
        let meta = tokio::fs::metadata(root)
          .await
          .map_err(|err| PortError::Transport(format!("local storage root stat failed: {err}")))?;
        if !meta.is_dir() {
          return Err(PortError::Transport(
            "local storage root is not a directory".to_string(),
          ));
        }
        Ok(())
      }
      StorageBackend::S3 => self
        .list_prefix(BlobListRequest {
          prefix: String::new(),
          cursor: None,
          limit: 1,
        })
        .await
        .map(|_| ()),
    }
  }

  #[instrument(skip(self, data))]
  async fn put_avatar(&self, key: &str, data: Bytes, content_type: &str) -> PortResult<String> {
    let path = format!("avatars/{}", key);
    self
      .write_blob(BlobWriteRequest {
        key: path.clone(),
        body: data,
        content_type: Some(content_type.to_string()),
      })
      .await?;
    Ok(key.to_string())
  }

  #[instrument(skip_all)]
  async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
    self.read_blob(&format!("avatars/{}", key)).await
  }

  #[instrument(skip_all)]
  async fn delete_avatar(&self, key: &str) -> PortResult<()> {
    self.delete_blob(&format!("avatars/{}", key)).await
  }

  #[instrument(skip_all)]
  async fn create_multipart_upload(&self, req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
    let upload_id = Uuid::new_v4();
    let mut sessions = self.multipart_sessions.write().await;
    sessions.insert(
      upload_id,
      MultipartSession {
        key: req.key,
        parts: BTreeSet::new(),
      },
    );
    Ok(MultipartCreateResponse {
      upload_id,
      provider_upload_id: upload_id.to_string(),
    })
  }

  #[instrument(skip_all)]
  async fn create_multipart_part_url(&self, req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
    if req.part_number <= 0 {
      return Err(PortError::InvalidInput("part_number must be > 0".to_string()));
    }
    let mut sessions = self.multipart_sessions.write().await;
    let Some(session) = sessions.get_mut(&req.upload_id) else {
      return Err(PortError::NotFound(format!(
        "multipart upload {} not found",
        req.upload_id
      )));
    };
    session.parts.insert(req.part_number);
    let key = Self::multipart_part_key(req.upload_id, req.part_number);
    Ok(MultipartPartUrlResponse {
      upload_id: req.upload_id,
      part_number: req.part_number,
      upload_url: format!("multipart://{key}"),
    })
  }

  #[instrument(skip_all)]
  async fn complete_multipart_upload(&self, req: MultipartCompleteRequest) -> PortResult<()> {
    let session = {
      let mut sessions = self.multipart_sessions.write().await;
      sessions
        .remove(&req.upload_id)
        .ok_or_else(|| PortError::NotFound(format!("multipart upload {} not found", req.upload_id)))?
    };
    if req.e_tags.is_empty() {
      return Err(PortError::InvalidInput(
        "multipart complete requires at least one part".to_string(),
      ));
    }

    // Read all parts concurrently instead of sequentially (P84-F-01).
    // Parts are independent I/O operations; concurrent reads reduce latency
    // proportional to the number of parts (especially on S3 backends).
    let part_count = req.e_tags.len();
    let read_futures: Vec<_> = (0..part_count)
      .map(|idx| {
        let part_number = idx as i32 + 1;
        self.read_multipart_part(req.upload_id, part_number)
      })
      .collect();
    let parts: Vec<Bytes> = futures_util::future::try_join_all(read_futures).await?;

    // Concatenate in order (futures were spawned in part-number order).
    let total_size: usize = parts.iter().map(|p| p.len()).sum();
    let mut combined = Vec::with_capacity(total_size);
    for part in &parts {
      combined.extend_from_slice(part);
    }

    self
      .write_blob(BlobWriteRequest {
        key: session.key,
        content_type: Some("application/octet-stream".to_string()),
        body: Bytes::from(combined),
      })
      .await?;

    // Delete part files concurrently (P84-F-01).
    let delete_futures: Vec<_> = (0..part_count)
      .map(|idx| self.delete_multipart_part(req.upload_id, idx as i32 + 1))
      .collect();
    futures_util::future::join_all(delete_futures).await;

    Ok(())
  }

  #[instrument(skip_all)]
  async fn abort_multipart_upload(&self, upload_id: Uuid) -> PortResult<()> {
    let session = {
      let mut sessions = self.multipart_sessions.write().await;
      sessions.remove(&upload_id)
    };
    if let Some(session) = session {
      // Delete part files concurrently (P84-F-01).
      let delete_futures: Vec<_> = session
        .parts
        .iter()
        .map(|&part_number| self.delete_multipart_part(upload_id, part_number))
        .collect();
      futures_util::future::join_all(delete_futures).await;
    }
    Ok(())
  }
}

/// Typed object-store adapter for immutable `TextDocument` packages under
/// `StorageObjectNamespace::TextDocPackages` (`text-doc-packages/{object_id}`).
#[derive(Clone)]
pub struct TextDocPackageStore {
  op: Operator,
}

impl TextDocPackageStore {
  /// Object key prefix owned exclusively by `TextDocPackageStore`.
  pub const NAMESPACE_PREFIX: &str = "text-doc-packages/";

  /// Construct from any configured opendal operator.
  pub fn new(op: Operator) -> Self {
    Self { op }
  }

  /// Build the canonical relative object key for `object_id`.
  pub fn object_key(object_id: Uuid) -> String {
    format!("{}{object_id}", Self::NAMESPACE_PREFIX)
  }

  /// Validate that `object_key` belongs strictly to `text-doc-packages/{id}`
  /// with no traversal or extra path segments.
  pub fn validate_package_key(object_key: &str) -> Result<&str, myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    let validated = validate_object_key(object_key)
      .map_err(|_| RepositoryError::Validation("invalid word document package key".into()))?;
    let suffix = validated
      .strip_prefix(Self::NAMESPACE_PREFIX)
      .filter(|rest| !rest.is_empty() && !rest.contains('/'))
      .ok_or_else(|| RepositoryError::Validation("invalid word document package namespace".into()))?;
    let _ = suffix;
    Ok(validated)
  }

  fn map_opendal_err(key: &str, err: opendal::Error) -> myoxus_domain::repositories::RepositoryError {
    if err.kind() == opendal::ErrorKind::NotFound {
      return myoxus_domain::repositories::RepositoryError::NotFound("text_doc_package");
    }
    error!(key, error = %err, "opendal error in word doc package store");
    myoxus_domain::repositories::RepositoryError::Storage(err.to_string())
  }

  /// Store an immutable Word package under a fresh `text-doc-packages/{object_id}`
  /// key, returning `(object_key, sha256, package_bytes)`.
  #[instrument(skip(self, bytes), fields(bytes = bytes.len()), err)]
  pub async fn put_package(
    &self,
    bytes: &[u8],
  ) -> Result<(String, [u8; 32], u64), myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    use myoxus_domain::text_doc::TEXT_DOC_MAX_PACKAGE_BYTES;
    use sha2::{Digest, Sha256};

    let size = u64::try_from(bytes.len())
      .map_err(|_| RepositoryError::Validation("word document package exceeds byte limit".into()))?;
    if size == 0 || size > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(RepositoryError::Validation(
        "word document package size must be between 1 and 104857600 bytes".into(),
      ));
    }

    let sha256: [u8; 32] = Sha256::digest(bytes).into();
    let object_key = Self::object_key(Uuid::new_v4());
    debug!(object_key, size, "writing immutable word doc package");
    self
      .op
      .write(&object_key, bytes.to_vec())
      .await
      .map_err(|e| Self::map_opendal_err(&object_key, e))?;
    Ok((object_key, sha256, size))
  }

  /// Download an immutable Word package by its `text-doc-packages/{object_id}` key,
  /// enforcing [`myoxus_domain::text_doc::TEXT_DOC_MAX_PACKAGE_BYTES`].
  #[instrument(skip(self), err)]
  pub async fn get_package(&self, object_key: &str) -> Result<Vec<u8>, myoxus_domain::repositories::RepositoryError> {
    use myoxus_domain::repositories::RepositoryError;
    use myoxus_domain::text_doc::TEXT_DOC_MAX_PACKAGE_BYTES;

    let validated = Self::validate_package_key(object_key)?;
    let stat = self
      .op
      .stat(validated)
      .await
      .map_err(|e| Self::map_opendal_err(validated, e))?;
    if stat.content_length() == 0 || stat.content_length() > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(RepositoryError::Validation(
        "word document package exceeds size limits".into(),
      ));
    }
    let data = self
      .op
      .read(validated)
      .await
      .map_err(|e| Self::map_opendal_err(validated, e))?;
    let bytes = data.to_vec();
    if bytes.is_empty() || (bytes.len() as u64) > TEXT_DOC_MAX_PACKAGE_BYTES {
      return Err(RepositoryError::Validation(
        "word document package exceeds size limits".into(),
      ));
    }
    Ok(bytes)
  }

  /// Delete an unreferenced Word package object idempotently.
  #[instrument(skip(self), err)]
  pub async fn delete(&self, object_key: &str) -> Result<(), myoxus_domain::repositories::RepositoryError> {
    let validated = Self::validate_package_key(object_key)?;
    match self.op.delete(validated).await {
      Ok(()) => Ok(()),
      Err(e) if e.kind() == opendal::ErrorKind::NotFound => Ok(()),
      Err(e) => Err(Self::map_opendal_err(validated, e)),
    }
  }
}

#[async_trait]
impl myoxus_application::ports::blob::TextDocPackageStoragePort for TextDocPackageStore {
  async fn put_package(
    &self,
    bytes: &[u8],
  ) -> Result<(String, [u8; 32], u64), myoxus_domain::repositories::RepositoryError> {
    Self::put_package(self, bytes).await
  }

  async fn get_package(&self, object_key: &str) -> Result<Vec<u8>, myoxus_domain::repositories::RepositoryError> {
    Self::get_package(self, object_key).await
  }

  async fn delete_package(&self, object_key: &str) -> Result<(), myoxus_domain::repositories::RepositoryError> {
    Self::delete(self, object_key).await
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::time::{SystemTime, UNIX_EPOCH};

  fn unique_temp_root() -> String {
    let suffix = SystemTime::now()
      .duration_since(UNIX_EPOCH)
      .expect("time should be monotonic")
      .as_nanos();
    format!("/tmp/myoxus-storage-test-{suffix}")
  }

  #[tokio::test]
  async fn bounded_storage_read_rejects_oversize_without_truncation() {
    let root = tempfile::tempdir().expect("owned temporary storage");
    let adapter = StorageAdapter::new_fs(root.path().to_str().unwrap()).unwrap();
    adapter
      .write_blob(BlobWriteRequest {
        key: "workspace/audio.wav".into(),
        content_type: Some("audio/wav".into()),
        body: Bytes::from_static(b"whole audio"),
      })
      .await
      .unwrap();
    assert!(adapter.read_blob_bounded("workspace/audio.wav", 5).await.is_err());
    let read = adapter.read_blob_bounded("workspace/audio.wav", 11).await.unwrap();
    assert_eq!(read.data.as_ref(), b"whole audio");
    assert_eq!(read.content_length, 11);
    let read = adapter.read_blob_bounded("workspace/audio.wav", 100).await.unwrap();
    assert_eq!(read.data.as_ref(), b"whole audio");
    assert!(adapter.read_blob_bounded("workspace/missing.wav", 100).await.is_err());
  }

  #[tokio::test]
  async fn fs_storage_atomic_write_and_verify_read() {
    let root = unique_temp_root();
    std::fs::create_dir_all(&root).expect("temp dir should be created");

    let adapter = StorageAdapter::new_fs(&root).expect("fs adapter must initialize");
    let data = Bytes::from_static(b"atomic blob payload");
    let req = BlobWriteRequest {
      key: "workspace/blob-a.txt".to_string(),
      content_type: Some("text/plain".to_string()),
      body: data.clone(),
    };

    adapter.write_blob(req).await.expect("write must succeed");
    let read = adapter
      .read_blob("workspace/blob-a.txt")
      .await
      .expect("read must succeed");
    assert_eq!(read.data, data);

    let _ = std::fs::remove_dir_all(root);
  }

  #[tokio::test]
  async fn fs_storage_delete_is_idempotent() {
    let root = unique_temp_root();
    std::fs::create_dir_all(&root).expect("temp dir should be created");

    let adapter = StorageAdapter::new_fs(&root).expect("fs adapter must initialize");
    adapter
      .delete_blob("workspace/non-existing.bin")
      .await
      .expect("first delete should succeed");
    adapter
      .delete_blob("workspace/non-existing.bin")
      .await
      .expect("second delete should succeed");

    let _ = std::fs::remove_dir_all(root);
  }

  #[tokio::test]
  async fn fs_storage_multipart_roundtrip_works() {
    let root = unique_temp_root();
    std::fs::create_dir_all(&root).expect("temp dir should be created");
    let adapter = StorageAdapter::new_fs(&root).expect("fs adapter must initialize");

    let created = adapter
      .create_multipart_upload(MultipartCreateRequest {
        key: "workspace/multipart-final.bin".to_string(),
        content_type: Some("application/octet-stream".to_string()),
      })
      .await
      .expect("create multipart upload");

    let p1 = adapter
      .create_multipart_part_url(MultipartPartUrlRequest {
        upload_id: created.upload_id,
        part_number: 1,
      })
      .await
      .expect("part1 url");
    let p2 = adapter
      .create_multipart_part_url(MultipartPartUrlRequest {
        upload_id: created.upload_id,
        part_number: 2,
      })
      .await
      .expect("part2 url");

    let k1 = p1.upload_url.trim_start_matches("multipart://");
    let k2 = p2.upload_url.trim_start_matches("multipart://");
    adapter
      .write_blob(BlobWriteRequest {
        key: k1.to_string(),
        content_type: Some("application/octet-stream".to_string()),
        body: Bytes::from_static(b"hello "),
      })
      .await
      .expect("write part1");
    adapter
      .write_blob(BlobWriteRequest {
        key: k2.to_string(),
        content_type: Some("application/octet-stream".to_string()),
        body: Bytes::from_static(b"world"),
      })
      .await
      .expect("write part2");

    adapter
      .complete_multipart_upload(MultipartCompleteRequest {
        upload_id: created.upload_id,
        e_tags: vec!["\"p1\"".to_string(), "\"p2\"".to_string()],
      })
      .await
      .expect("complete multipart");

    let read = adapter
      .read_blob("workspace/multipart-final.bin")
      .await
      .expect("read final blob");
    assert_eq!(read.data, Bytes::from_static(b"hello world"));

    let _ = std::fs::remove_dir_all(root);
  }

  #[tokio::test]
  async fn fs_list_prefix_is_deterministic_paginated_and_excludes_directories() {
    let root = tempfile::tempdir().expect("owned temporary storage");
    let adapter: Arc<dyn BlobStoragePort> =
      Arc::new(StorageAdapter::new_fs(root.path().to_str().unwrap()).expect("fs adapter must initialize"));

    let keys = [
      "ws-b/z.bin",
      "ws-a/nested/deep/02.bin",
      "ws-a/01.bin",
      "ws-a/nested/00.bin",
      "avatars/u1.png",
    ];
    for (idx, key) in keys.iter().enumerate() {
      adapter
        .write_blob(BlobWriteRequest {
          key: (*key).to_string(),
          content_type: Some("application/octet-stream".to_string()),
          body: Bytes::from(vec![idx as u8; idx + 1]),
        })
        .await
        .expect("write seed object");
    }

    // Paginate full root with page size 2; verify strict lexicographical order and exact sizes.
    let mut collected = Vec::new();
    let mut cursor = None;
    let mut pages = 0;
    loop {
      let page = adapter
        .list_prefix(BlobListRequest {
          prefix: String::new(),
          cursor: cursor.clone(),
          limit: 2,
        })
        .await
        .expect("list root page");
      pages += 1;
      assert!(page.objects.len() <= 2);
      for obj in &page.objects {
        assert!(obj.last_modified.is_some(), "fs listing must report last_modified");
      }
      collected.extend(page.objects.into_iter().map(|o| (o.key, o.size)));
      cursor = page.next_cursor;
      if cursor.is_none() {
        break;
      }
    }
    assert_eq!(pages, 3);
    assert_eq!(
      collected,
      vec![
        ("avatars/u1.png".to_string(), 5),
        ("ws-a/01.bin".to_string(), 3),
        ("ws-a/nested/00.bin".to_string(), 4),
        ("ws-a/nested/deep/02.bin".to_string(), 2),
        ("ws-b/z.bin".to_string(), 1),
      ]
    );

    // Scoped nested prefix listing.
    let scoped = adapter
      .list_prefix(BlobListRequest {
        prefix: "ws-a/nested/".to_string(),
        cursor: None,
        limit: 10,
      })
      .await
      .expect("scoped prefix list");
    assert_eq!(
      scoped.objects.iter().map(|o| o.key.as_str()).collect::<Vec<_>>(),
      vec!["ws-a/nested/00.bin", "ws-a/nested/deep/02.bin"]
    );
    assert!(scoped.next_cursor.is_none());

    // Missing prefix returns empty page instead of error.
    let missing = adapter
      .list_prefix(BlobListRequest {
        prefix: "nonexistent/".to_string(),
        cursor: None,
        limit: 10,
      })
      .await
      .expect("missing prefix must yield empty page");
    assert!(missing.objects.is_empty());
    assert!(missing.next_cursor.is_none());
  }

  #[tokio::test]
  async fn fs_stat_and_streaming_path_roundtrip_multi_mib_object() {
    let root = tempfile::tempdir().expect("owned temporary storage");
    let work = tempfile::tempdir().expect("owned temporary work dir");
    let adapter: Arc<dyn BlobStoragePort> =
      Arc::new(StorageAdapter::new_fs(root.path().to_str().unwrap()).expect("fs adapter must initialize"));

    // 3 MiB payload spans multiple 256 KiB streaming chunks.
    let payload_len: usize = 3 * 1024 * 1024 + 137;
    let payload: Vec<u8> = (0..payload_len).map(|i| ((i * 31) % 251) as u8).collect();
    let src_path = work.path().join("source.bin");
    std::fs::write(&src_path, &payload).expect("write source payload");

    let key = "ws-stream/large/archive.bin";
    adapter
      .write_blob_from_path(BlobPathWriteRequest {
        key: key.to_string(),
        content_type: Some("application/octet-stream".to_string()),
        path: src_path,
        expected_size: payload_len as u64,
      })
      .await
      .expect("streaming write_blob_from_path must succeed");

    let stat = adapter.stat_object(key).await.expect("stat must succeed");
    assert_eq!(stat.key, key);
    assert_eq!(stat.size, payload_len as u64);
    assert!(stat.last_modified.is_some());

    // Directory path must not be reported as an object.
    assert!(matches!(
      adapter.stat_object("ws-stream/large").await,
      Err(PortError::NotFound(_))
    ));

    let dest_path = work.path().join("nested/restored.bin");
    let read_meta = adapter
      .read_blob_to_path(key, &dest_path)
      .await
      .expect("streaming read_blob_to_path must succeed");
    assert_eq!(read_meta.size, payload_len as u64);
    let restored = std::fs::read(&dest_path).expect("read restored file");
    assert_eq!(restored, payload);
  }

  #[tokio::test]
  async fn storage_rejects_path_traversal_across_list_stat_and_path_io() {
    let root = tempfile::tempdir().expect("owned temporary storage");
    let work = tempfile::tempdir().expect("owned temporary work dir");
    let adapter = StorageAdapter::new_fs(root.path().to_str().unwrap()).expect("fs adapter must initialize");
    let dest = work.path().join("out.bin");
    let src = work.path().join("in.bin");
    std::fs::write(&src, b"abc").expect("seed src");

    for bad_key in [
      "",
      "/",
      "/etc/passwd",
      "../escape",
      "ws/../escape",
      "ws/./a",
      "ws//a",
      "ws\\a",
      "ws/a\0b",
      "ws/",
    ] {
      assert!(
        matches!(adapter.stat_object(bad_key).await, Err(PortError::InvalidInput(_))),
        "stat_object should reject {bad_key:?}"
      );
      assert!(
        matches!(
          adapter.read_blob_to_path(bad_key, &dest).await,
          Err(PortError::InvalidInput(_))
        ),
        "read_blob_to_path should reject {bad_key:?}"
      );
      assert!(
        matches!(
          adapter
            .write_blob_from_path(BlobPathWriteRequest {
              key: bad_key.to_string(),
              content_type: None,
              path: src.clone(),
              expected_size: 3,
            })
            .await,
          Err(PortError::InvalidInput(_))
        ),
        "write_blob_from_path should reject {bad_key:?}"
      );
    }

    for bad_prefix in [
      "/",
      "/abs/",
      "../escape",
      "ws/../escape",
      "ws/./",
      "ws//",
      "ws\\a",
      "ws\0a",
    ] {
      assert!(
        matches!(
          adapter
            .list_prefix(BlobListRequest {
              prefix: bad_prefix.to_string(),
              cursor: None,
              limit: 10,
            })
            .await,
          Err(PortError::InvalidInput(_))
        ),
        "list_prefix should reject prefix {bad_prefix:?}"
      );
    }

    assert!(matches!(
      adapter
        .list_prefix(BlobListRequest {
          prefix: String::new(),
          cursor: Some("../escape".to_string()),
          limit: 10,
        })
        .await,
      Err(PortError::InvalidInput(_))
    ));
    assert!(matches!(
      adapter
        .list_prefix(BlobListRequest {
          prefix: String::new(),
          cursor: None,
          limit: 0,
        })
        .await,
      Err(PortError::InvalidInput(_))
    ));
    assert!(
      !dest.exists(),
      "failed read_blob_to_path must not leave destination file"
    );
  }

  #[tokio::test]
  async fn text_doc_package_store_roundtrip_and_namespace_guards() {
    use sha2::{Digest, Sha256};

    let root = tempfile::tempdir().expect("owned temporary storage");
    let adapter = StorageAdapter::new_fs(root.path().to_str().unwrap()).expect("fs adapter");
    let pkg_store = TextDocPackageStore::new(adapter.operator());

    let payload = b"PK\x03\x04word-package-payload";
    let (key, sha, bytes) = pkg_store.put_package(payload).await.expect("put_package");
    assert!(key.starts_with(TextDocPackageStore::NAMESPACE_PREFIX));
    assert_eq!(bytes, payload.len() as u64);
    assert_eq!(sha, <[u8; 32]>::from(Sha256::digest(payload)));

    let loaded = pkg_store.get_package(&key).await.expect("get_package");
    assert_eq!(loaded, payload);

    assert!(pkg_store.put_package(b"").await.is_err());
    assert!(pkg_store.get_package("blobs/not-word-pkg").await.is_err());
    assert!(pkg_store.get_package("text-doc-packages/../escape").await.is_err());
    assert!(pkg_store.get_package("text-doc-packages/a/nested").await.is_err());

    pkg_store.delete(&key).await.expect("delete");
    pkg_store.delete(&key).await.expect("idempotent delete");
    assert!(matches!(
      pkg_store.get_package(&key).await,
      Err(myoxus_domain::repositories::RepositoryError::NotFound(_))
    ));
  }
}
