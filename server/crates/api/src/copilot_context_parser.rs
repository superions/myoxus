// SPDX-License-Identifier: AGPL-3.0-or-later
//! Narrow doc_pipeline process adapter. Untrusted PDF parsing must not outlive
//! its queue lease or leave an uncancelable blocking thread in the API process.

use bytes::Bytes;
use myoxus_application::{
  auth::{AuthError, AuthResult},
  copilot::context_ingest::{ContextFileParser, ContextIngestionLimits, ParsedContextFile},
};
use std::{path::PathBuf, process::Stdio};

pub const PARSE_ARGUMENT: &str = "--copilot-context-parse";
pub const SEARCH_TEXT_PARSE_ARGUMENT: &str = "--git-sync-search-text-parse";
/// Maximum UTF-8 byte length persisted in `blobs.extracted_search_text`.
pub const GIT_SYNC_SEARCH_TEXT_MAX_BYTES: usize = 64 * 1024;
/// Strict subprocess wall-clock timeout for best-effort Git Sync search-text extraction.
pub const GIT_SYNC_SEARCH_TEXT_TIMEOUT_MS: u64 = 10_000;

pub struct SubprocessContextParser {
  pub executable: PathBuf,
}

/// Resolve the isolated `server` executable for subprocess parsing in both
/// production (API/worker running `server`) and integration tests (`deps/*` -> `../server`).
pub fn resolve_subprocess_executable() -> Option<PathBuf> {
  if let Some(override_path) = std::env::var_os("MYOXUS_CONTEXT_PARSER_EXE") {
    let candidate = PathBuf::from(override_path);
    if candidate.is_file() {
      return Some(candidate);
    }
  }
  let current = std::env::current_exe().ok()?;
  if current
    .parent()
    .and_then(|dir| dir.file_name())
    .is_some_and(|name| name == "deps")
    && let Some(target_dir) = current.parent().and_then(|dir| dir.parent())
  {
    let sibling = target_dir.join("server");
    if sibling.is_file() {
      return Some(sibling);
    }
  }
  Some(current)
}

/// Sanitize and truncate extracted search text cleanly to at most `max_bytes`
/// UTF-8 bytes without NUL bytes (which PostgreSQL `TEXT` rejects).
pub fn truncate_search_text(raw: &str, max_bytes: usize) -> Option<String> {
  let cleaned = if raw.contains('\0') {
    std::borrow::Cow::Owned(raw.replace('\0', " "))
  } else {
    std::borrow::Cow::Borrowed(raw)
  };
  let trimmed = cleaned.trim();
  if trimmed.is_empty() || max_bytes == 0 {
    return None;
  }
  if trimmed.len() <= max_bytes {
    return Some(trimmed.to_string());
  }
  let mut end = max_bytes;
  while end > 0 && !trimmed.is_char_boundary(end) {
    end -= 1;
  }
  let slice = trimmed[..end].trim_end();
  if slice.is_empty() {
    None
  } else {
    Some(slice.to_string())
  }
}

impl SubprocessContextParser {
  /// Best-effort bounded search-text extraction in a resource-limited child
  /// process (`env_clear`, Linux rlimits, `kill_on_drop`, strict timeout,
  /// `max_output_bytes` cap). Never fails an import on parser errors, scanned
  /// PDFs, or timeouts.
  #[tracing::instrument(skip(self, bytes), fields(mime, byte_len = bytes.len()))]
  pub async fn extract_bounded_search_text(
    &self,
    bytes: &[u8],
    mime: &str,
    max_input_bytes: u64,
    max_output_bytes: usize,
    timeout_ms: u64,
  ) -> Option<String> {
    if bytes.is_empty() || bytes.len() as u64 > max_input_bytes || max_output_bytes == 0 {
      return None;
    }
    let temp = tempfile::tempdir().ok()?;
    let input = temp.path().join("input");
    let output = temp.path().join("output");
    tokio::fs::write(&input, bytes).await.ok()?;
    let mut child = tokio::process::Command::new(&self.executable)
      .arg(SEARCH_TEXT_PARSE_ARGUMENT)
      .arg(&input)
      .arg(&output)
      .arg(mime)
      .arg(max_input_bytes.to_string())
      .arg(max_output_bytes.to_string())
      .arg(timeout_ms.to_string())
      .env_clear()
      .env("RAYON_NUM_THREADS", "1")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .kill_on_drop(true)
      .spawn()
      .ok()?;
    let status = match tokio::time::timeout(std::time::Duration::from_millis(timeout_ms), child.wait()).await {
      Ok(Ok(status)) => status,
      Ok(Err(_)) => return None,
      Err(_) => {
        let _ = child.start_kill();
        let _ = child.wait().await;
        return None;
      }
    };
    if !status.success() {
      return None;
    }
    let meta = tokio::fs::metadata(&output).await.ok()?;
    if meta.len() > max_output_bytes as u64 {
      return None;
    }
    let extracted = tokio::fs::read(&output).await.ok()?;
    let text = String::from_utf8(extracted).ok()?;
    truncate_search_text(&text, max_output_bytes)
  }
}

fn failed() -> AuthError {
  AuthError::InvalidInput("context file parsing failed".into())
}

#[async_trait::async_trait]
impl ContextFileParser for SubprocessContextParser {
  #[tracing::instrument(skip_all)]
  async fn parse(&self, bytes: Bytes, mime: &str, limits: ContextIngestionLimits) -> AuthResult<ParsedContextFile> {
    if bytes.len() as u64 > limits.max_input_bytes {
      return Err(failed());
    }
    let temp = tempfile::tempdir().map_err(|_| failed())?;
    let input = temp.path().join("input");
    let output = temp.path().join("output");
    tokio::fs::write(&input, &bytes).await.map_err(|_| failed())?;
    let mut child = tokio::process::Command::new(&self.executable)
      .arg(PARSE_ARGUMENT)
      .arg(&input)
      .arg(&output)
      .arg(mime)
      .arg(limits.max_input_bytes.to_string())
      .arg(limits.max_output_bytes.to_string())
      .arg(limits.timeout_ms.to_string())
      .env_clear()
      .env("RAYON_NUM_THREADS", "1")
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .kill_on_drop(true)
      .spawn()
      .map_err(|_| failed())?;
    let status = match tokio::time::timeout(std::time::Duration::from_millis(limits.timeout_ms), child.wait()).await {
      Ok(status) => status.map_err(|_| failed())?,
      Err(_) => {
        let _ = child.start_kill();
        child.wait().await.map_err(|_| failed())?;
        return Err(failed());
      }
    };
    if !status.success()
      || tokio::fs::metadata(&output).await.map_err(|_| failed())?.len() > limits.max_output_bytes as u64
    {
      return Err(failed());
    }
    let encoded = tokio::fs::read(&output).await.map_err(|_| failed())?;
    serde_json::from_slice(&encoded).map_err(|_| failed())
  }
}

/// Runs before configuration, database, credentials or tracing are initialized.
/// Paths belong to the parent's private temporary directory, never an upload name.
pub fn parse_child() -> Result<(), Box<dyn std::error::Error>> {
  use std::io::Read;
  let args = std::env::args().skip(2).collect::<Vec<_>>();
  if args.len() != 6 {
    return Err("invalid parser invocation".into());
  }
  let max_input: u64 = args[3].parse()?;
  let max_output: usize = args[4].parse()?;
  let timeout_ms: u64 = args[5].parse()?;
  constrain_child(max_input, max_output, timeout_ms)?;
  let mut data = Vec::new();
  std::fs::File::open(&args[0])?
    .take(max_input.saturating_add(1))
    .read_to_end(&mut data)?;
  if data.is_empty() || data.len() as u64 > max_input {
    return Err("invalid parser input size".into());
  }
  let (mime, name) = match args[2].as_str() {
    "application/pdf" => ("application/pdf", "context.pdf"),
    "text/plain" => ("text/plain", "context.txt"),
    "text/csv" => ("text/plain", "context.csv"),
    _ => return Err("unsupported parser input".into()),
  };
  let parser = myoxus_doc_pipeline::DefaultDocumentParser::new(Default::default());
  let parsed = parser.parse(&data, mime, name).map_err(|_| "context parsing failed")?;
  if parsed.text.trim().is_empty() || parsed.text.len() > max_output {
    return Err("invalid parser output size".into());
  }
  let result = ParsedContextFile {
    text: parsed.text,
    chunk_count: parsed.chunks.len().max(1),
  };
  let encoded = serde_json::to_vec(&result)?;
  if encoded.len() > max_output {
    return Err("parser output exceeds limit".into());
  }
  std::fs::write(&args[1], encoded)?;
  Ok(())
}

/// Runs before configuration, database, credentials or tracing are initialized.
/// Extracts bounded search text for Git Sync Attachment Pages (`.pdf`, `.doc`,
/// `.rtf`, `.fodt`, `.odt`, `.docx`, `.html`) under strict OS resource limits,
/// truncating UTF-8 cleanly to `max_output` bytes instead of failing on large
/// documents.
pub fn parse_search_text_child() -> Result<(), Box<dyn std::error::Error>> {
  use std::io::Read;
  let args = std::env::args().skip(2).collect::<Vec<_>>();
  if args.len() != 6 {
    return Err("invalid search-text parser invocation".into());
  }
  let max_input: u64 = args[3].parse()?;
  let max_output: usize = args[4].parse()?;
  let timeout_ms: u64 = args[5].parse()?;
  constrain_child(max_input, max_output, timeout_ms)?;
  let mut data = Vec::new();
  std::fs::File::open(&args[0])?
    .take(max_input.saturating_add(1))
    .read_to_end(&mut data)?;
  if data.is_empty() || data.len() as u64 > max_input {
    return Err("invalid search-text parser input size".into());
  }
  let (mime, name) = match args[2].as_str() {
    "application/pdf" => ("application/pdf", "document.pdf"),
    "application/msword" => ("application/msword", "document.doc"),
    "application/rtf" | "text/rtf" => ("application/rtf", "document.rtf"),
    "application/vnd.oasis.opendocument.text-flat-xml" => {
      ("application/vnd.oasis.opendocument.text-flat-xml", "document.fodt")
    }
    "application/vnd.oasis.opendocument.text" => ("application/vnd.oasis.opendocument.text", "document.odt"),
    "application/vnd.openxmlformats-officedocument.wordprocessingml.document" => (
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      "document.docx",
    ),
    "text/html" => ("text/html", "document.html"),
    _ => return Err("unsupported search-text parser input".into()),
  };
  let parser = myoxus_doc_pipeline::DefaultDocumentParser::new(Default::default());
  let parsed = parser
    .parse(&data, mime, name)
    .map_err(|_| "search-text parsing failed")?;
  let truncated = truncate_search_text(&parsed.text, max_output).unwrap_or_default();
  std::fs::write(&args[1], truncated.as_bytes())?;
  Ok(())
}

#[cfg(target_os = "linux")]
fn current_process_vm_size_bytes() -> u64 {
  let Ok(status) = std::fs::read_to_string("/proc/self/status") else {
    return 0;
  };
  for line in status.lines() {
    if let Some(rest) = line.strip_prefix("VmSize:") {
      if let Some(kb_str) = rest.split_whitespace().next()
        && let Ok(kb) = kb_str.parse::<u64>()
      {
        return kb.saturating_mul(1024);
      }
    }
  }
  0
}

#[cfg(target_os = "linux")]
fn constrain_child(max_input: u64, max_output: usize, timeout_ms: u64) -> std::io::Result<()> {
  // This technical envelope is derived from the existing input/output limits;
  // it is not another product quota. Anchor RLIMIT_AS above the child's
  // already-mapped executable/library virtual size so both release and debug
  // binaries enforce the same bounded dynamic parser budget, while preserving
  // stricter inherited host limits.
  let dynamic_budget = max_input
    .saturating_add(max_output as u64)
    .saturating_mul(8)
    .saturating_add(128 * 1024 * 1024);
  let memory = current_process_vm_size_bytes().saturating_add(dynamic_budget);
  for (resource, budget) in [
    (libc::RLIMIT_AS, memory),
    (libc::RLIMIT_FSIZE, max_output as u64),
    (libc::RLIMIT_CPU, timeout_ms.div_ceil(1000).saturating_add(1)),
    (libc::RLIMIT_CORE, 0),
  ] {
    let mut inherited = libc::rlimit {
      rlim_cur: 0,
      rlim_max: 0,
    };
    // SAFETY: the synchronous syscalls read/write live rlimit values only;
    // limits are lowered in the isolated child before parsing any user bytes.
    unsafe {
      if libc::getrlimit(resource, &mut inherited) != 0 {
        return Err(std::io::Error::last_os_error());
      }
      let limit = libc::rlimit {
        rlim_cur: budget.min(inherited.rlim_cur).min(inherited.rlim_max),
        rlim_max: inherited.rlim_max,
      };
      if libc::setrlimit(resource, &limit) != 0 {
        return Err(std::io::Error::last_os_error());
      }
    }
  }
  Ok(())
}

#[cfg(not(target_os = "linux"))]
fn constrain_child(_: u64, _: usize, _: u64) -> std::io::Result<()> {
  Err(std::io::Error::other(
    "context parser resource isolation requires Linux",
  ))
}
