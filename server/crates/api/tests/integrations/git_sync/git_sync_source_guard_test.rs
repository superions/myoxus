//! Source-level guards for Git-Sync architecture invariants.
//!
//! These tests intentionally inspect active Rust source. They are cheap and
//! catch accidental reintroduction of second Git execution paths before a
//! heavier runner test would notice semantic drift.

use std::fs;
use std::path::{Path, PathBuf};

fn repo_root() -> PathBuf {
  PathBuf::from(env!("CARGO_MANIFEST_DIR"))
    .ancestors()
    .nth(3)
    .expect("api crate lives under server/crates/api")
    .to_path_buf()
}

fn visit_rs_files(dir: &Path, out: &mut Vec<PathBuf>) {
  let entries = fs::read_dir(dir).unwrap_or_else(|e| panic!("read_dir {}: {e}", dir.display()));
  for entry in entries {
    let entry = entry.unwrap_or_else(|e| panic!("read_dir entry {}: {e}", dir.display()));
    let path = entry.path();
    if path.is_dir() {
      visit_rs_files(&path, out);
    } else if path.extension().and_then(|ext| ext.to_str()) == Some("rs") {
      out.push(path);
    }
  }
}

/// Strip `#[cfg(test)]` and `#[cfg(all(test, ...))]` items from Rust source by
/// tracking balanced brace depth (ignoring comments and string literals) so
/// production code appearing *after* an inline test block is never skipped.
fn strip_cfg_test_items(source: &str) -> String {
  let bytes = source.as_bytes();
  let len = bytes.len();
  let mut out = String::with_capacity(len);
  let mut i = 0usize;

  fn is_ident_byte(b: u8) -> bool {
    b.is_ascii_alphanumeric() || b == b'_'
  }

  fn skip_comment_or_string(source: &str, bytes: &[u8], i: usize) -> Option<usize> {
    let len = bytes.len();
    if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'/' {
      let mut j = i + 2;
      while j < len && bytes[j] != b'\n' {
        j += 1;
      }
      return Some(j);
    }
    if i + 1 < len && bytes[i] == b'/' && bytes[i + 1] == b'*' {
      let mut j = i + 2;
      let mut depth = 1usize;
      while j + 1 < len && depth > 0 {
        if bytes[j] == b'/' && bytes[j + 1] == b'*' {
          depth += 1;
          j += 2;
        } else if bytes[j] == b'*' && bytes[j + 1] == b'/' {
          depth -= 1;
          j += 2;
        } else {
          j += 1;
        }
      }
      return Some(j);
    }
    // Byte literal `b'...'` or char literal `'...'` (ignoring lifetimes like `'a` / `'static`).
    let char_quote =
      if bytes[i] == b'b' && i + 1 < len && bytes[i + 1] == b'\'' && (i == 0 || !is_ident_byte(bytes[i - 1])) {
        Some(i + 1)
      } else if bytes[i] == b'\'' {
        Some(i)
      } else {
        None
      };
    if let Some(q) = char_quote
      && q + 1 < len
    {
      if bytes[q + 1] == b'\\' {
        let mut j = q + 2;
        if j < len && bytes[j] != b'\n' {
          j += 1;
          let limit = (q + 16).min(len);
          while j < limit && bytes[j] != b'\n' {
            if bytes[j] == b'\'' {
              return Some(j + 1);
            }
            j += 1;
          }
        }
      } else if bytes[q + 1] != b'\'' && bytes[q + 1] != b'\n' {
        if let Some(ch) = source[q + 1..].chars().next() {
          let close = q + 1 + ch.len_utf8();
          if bytes.get(close) == Some(&b'\'') {
            return Some(close + 1);
          }
        }
      }
    }
    if bytes[i] == b'"' {
      let mut j = i + 1;
      while j < len {
        if bytes[j] == b'\\' {
          j = (j + 2).min(len);
        } else if bytes[j] == b'"' {
          return Some(j + 1);
        } else {
          j += 1;
        }
      }
      return Some(len);
    }
    // Raw string `r"..."`, `r#"..."#`, `br#"..."#`, `cr#"..."#`
    let boundary_ok = i == 0 || !is_ident_byte(bytes[i - 1]);
    let raw_start = if boundary_ok && bytes[i] == b'r' {
      Some(i + 1)
    } else if boundary_ok && i + 1 < len && (bytes[i] == b'b' || bytes[i] == b'c') && bytes[i + 1] == b'r' {
      Some(i + 2)
    } else {
      None
    };
    if let Some(mut j) = raw_start {
      let mut hashes = 0usize;
      while j < len && bytes[j] == b'#' {
        hashes += 1;
        j += 1;
      }
      if j < len && bytes[j] == b'"' {
        j += 1;
        while j < len {
          if bytes[j] == b'"' {
            let mut k = j + 1;
            let mut matched = 0usize;
            while k < len && matched < hashes && bytes[k] == b'#' {
              matched += 1;
              k += 1;
            }
            if matched == hashes {
              return Some(k);
            }
          }
          j += 1;
        }
        return Some(len);
      }
    }
    None
  }

  fn is_cfg_test_attribute(attr: &str) -> bool {
    let compact: String = attr.chars().filter(|c| !c.is_whitespace()).collect();
    if compact == "#[cfg(test)]" {
      return true;
    }
    if let Some(inner) = compact.strip_prefix("#[cfg(all(").and_then(|s| s.strip_suffix("))]")) {
      return inner.split(',').any(|part| part == "test");
    }
    false
  }

  while i < len {
    if let Some(next) = skip_comment_or_string(source, bytes, i) {
      out.push_str(&source[i..next]);
      i = next;
      continue;
    }
    if i + 1 < len && bytes[i] == b'#' && bytes[i + 1] == b'[' {
      let attr_start = i;
      let mut j = i + 2;
      let mut bracket_depth = 1usize;
      while j < len && bracket_depth > 0 {
        if let Some(next) = skip_comment_or_string(source, bytes, j) {
          j = next;
          continue;
        }
        match bytes[j] {
          b'[' => bracket_depth += 1,
          b']' => bracket_depth -= 1,
          _ => {}
        }
        j += 1;
      }
      if is_cfg_test_attribute(&source[attr_start..j]) {
        // Advance past the annotated item (`;`-terminated or `{ ... }` block).
        let mut k = j;
        let mut brace_depth = 0usize;
        let mut paren_depth = 0usize;
        let mut bracket_depth = 0usize;
        let mut saw_brace = false;
        while k < len {
          if let Some(next) = skip_comment_or_string(source, bytes, k) {
            k = next;
            continue;
          }
          match bytes[k] {
            b'(' => {
              paren_depth += 1;
              k += 1;
            }
            b')' => {
              paren_depth = paren_depth.saturating_sub(1);
              k += 1;
            }
            b'[' => {
              bracket_depth += 1;
              k += 1;
            }
            b']' => {
              bracket_depth = bracket_depth.saturating_sub(1);
              k += 1;
            }
            b'{' => {
              brace_depth += 1;
              saw_brace = true;
              k += 1;
            }
            b'}' => {
              brace_depth = brace_depth.saturating_sub(1);
              k += 1;
              if saw_brace && brace_depth == 0 {
                break;
              }
            }
            b';' if !saw_brace && paren_depth == 0 && bracket_depth == 0 => {
              k += 1;
              break;
            }
            _ => k += 1,
          }
        }
        out.push(' ');
        i = k;
        continue;
      }
    }
    let ch = source[i..].chars().next().unwrap();
    out.push(ch);
    i += ch.len_utf8();
  }
  out
}

#[test]
fn inv_gitsync_source_01_no_second_adapter_or_cli_git_path() {
  let root = repo_root();
  let source_roots = [
    root.join("server/crates/application/src/git_sync"),
    root.join("server/crates/api/src/git_sync_engine"),
    root.join("server/crates/api/src/graphql"),
    root.join("server/crates/infrastructure/src/git_sync"),
    root.join("server/crates/cli/src/git_sync"),
  ];

  let mut files = Vec::new();
  for source_root in source_roots {
    visit_rs_files(&source_root, &mut files);
  }
  let git_sync_worker = root.join("server/crates/api/src/runtime/workers/git_sync.rs");
  assert!(
    git_sync_worker.is_file(),
    "expected Git-Sync worker file at {}",
    git_sync_worker.display()
  );
  files.push(git_sync_worker);

  let mut findings = Vec::new();
  for path in files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let prod_part = strip_cfg_test_items(&source);
    for forbidden in ["gix_adapter", "GixAdapter", "Command::new(\"git\")"] {
      if prod_part.contains(forbidden) {
        findings.push(format!(
          "{} contains forbidden Git-Sync fallback marker {forbidden}",
          path.display()
        ));
      }
    }
  }

  // Enforce a single production `impl GitRepositoryPort for Git2Adapter` across
  // all server crates (`server/crates/*/src/`, excluding `#[cfg(test)]` blocks).
  let canonical_adapter = root.join("server/crates/infrastructure/src/git_sync/git2_adapter.rs");
  let crates_dir = root.join("server/crates");
  let mut crate_src_files = Vec::new();
  for entry in fs::read_dir(&crates_dir).unwrap_or_else(|e| panic!("read_dir {}: {e}", crates_dir.display())) {
    let entry = entry.unwrap_or_else(|e| panic!("read_dir entry: {e}"));
    let src_dir = entry.path().join("src");
    if src_dir.is_dir() {
      visit_rs_files(&src_dir, &mut crate_src_files);
    }
  }
  let mut adapter_impls: Vec<(PathBuf, String)> = Vec::new();
  for path in crate_src_files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let prod_part = strip_cfg_test_items(&source);
    let code_only: String = prod_part
      .lines()
      .map(|line| line.split("//").next().unwrap_or(""))
      .collect::<Vec<_>>()
      .join(" ");
    let normalized = code_only.split_whitespace().collect::<Vec<_>>().join(" ");
    let mut search_from = 0;
    while let Some(rel_idx) = normalized[search_from..].find("GitRepositoryPort for ") {
      let idx = search_from + rel_idx;
      let prefix = &normalized[..idx];
      let is_impl_item = prefix.rsplit([';', '{', '}']).next().is_some_and(|clause| {
        let trimmed = clause.trim();
        let has_impl_keyword = trimmed == "impl"
          || trimmed.ends_with(" impl")
          || trimmed.starts_with("impl ")
          || trimmed.starts_with("impl<")
          || trimmed.contains(" impl ")
          || trimmed.contains(" impl<");
        has_impl_keyword && (trimmed.ends_with("impl") || trimmed.ends_with('>') || trimmed.ends_with("::"))
      });
      if is_impl_item {
        let after = &normalized[idx + "GitRepositoryPort for ".len()..];
        let target = after
          .split(|c: char| c.is_whitespace() || c == '{' || c == '<')
          .next()
          .unwrap_or("")
          .to_string();
        if path != canonical_adapter || target != "Git2Adapter" {
          findings.push(format!(
            "{} implements GitRepositoryPort for `{target}` in production source outside git2_adapter.rs",
            path.display()
          ));
        }
        adapter_impls.push((path.clone(), target));
      }
      search_from = idx + "GitRepositoryPort for ".len();
    }
  }
  if adapter_impls.len() != 1 || adapter_impls[0].0 != canonical_adapter || adapter_impls[0].1 != "Git2Adapter" {
    findings.push(format!(
      "expected exactly 1 production `impl GitRepositoryPort for Git2Adapter` in {}, found {:?}",
      canonical_adapter.display(),
      adapter_impls
    ));
  }

  assert!(
    findings.is_empty(),
    "Git-Sync production source must stay on the single Git2Adapter/GitRepositoryPort path:\n{}",
    findings.join("\n")
  );
}

#[test]
fn inv_gitsync_source_02_no_raw_sql_in_api_engine_or_direct_snapshot_dml_in_git_sync_store() {
  let root = repo_root();
  let mut findings = Vec::new();

  let mut engine_files = Vec::new();
  visit_rs_files(&root.join("server/crates/api/src/git_sync_engine"), &mut engine_files);
  for path in engine_files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for forbidden in ["sqlx::query", "sqlx::raw_sql", "sqlx::QueryBuilder"] {
      if source.contains(forbidden) {
        findings.push(format!(
          "{} contains direct {forbidden} call; move SQL persistence to SqlxGitSyncStore",
          path.display()
        ));
      }
    }
    for line in source.lines() {
      let trimmed = line.trim();
      if trimmed.starts_with("use sqlx::")
        && (trimmed.contains("query") || trimmed.contains("raw_sql") || trimmed.contains("QueryBuilder"))
      {
        findings.push(format!(
          "{} imports sqlx query builder/helper ({trimmed}); move SQL persistence to SqlxGitSyncStore",
          path.display()
        ));
      }
    }
  }

  let mut store_files = Vec::new();
  visit_rs_files(
    &root.join("server/crates/infrastructure/src/git_sync"),
    &mut store_files,
  );
  for path in store_files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    let prod_part = strip_cfg_test_items(&source);
    let normalized = prod_part
      .split_whitespace()
      .collect::<Vec<_>>()
      .join(" ")
      .to_ascii_uppercase();
    let normalized_unquoted = normalized.replace('"', "");
    for forbidden in [
      "INSERT INTO DOC_SNAPSHOTS",
      "INSERT INTO PUBLIC.DOC_SNAPSHOTS",
      "UPDATE DOC_SNAPSHOTS",
      "UPDATE ONLY DOC_SNAPSHOTS",
      "UPDATE PUBLIC.DOC_SNAPSHOTS",
      "UPDATE ONLY PUBLIC.DOC_SNAPSHOTS",
      "DELETE FROM DOC_SNAPSHOTS",
      "DELETE FROM ONLY DOC_SNAPSHOTS",
      "DELETE FROM PUBLIC.DOC_SNAPSHOTS",
      "DELETE FROM ONLY PUBLIC.DOC_SNAPSHOTS",
      "MERGE INTO DOC_SNAPSHOTS",
      "MERGE INTO PUBLIC.DOC_SNAPSHOTS",
      "TRUNCATE DOC_SNAPSHOTS",
      "TRUNCATE TABLE DOC_SNAPSHOTS",
      "TRUNCATE PUBLIC.DOC_SNAPSHOTS",
      "TRUNCATE TABLE PUBLIC.DOC_SNAPSHOTS",
    ] {
      if normalized.contains(forbidden) || normalized_unquoted.contains(forbidden) {
        findings.push(format!(
          "{} contains direct doc_snapshots DML ({forbidden}); route snapshot mutations through SqlxDocStore",
          path.display()
        ));
      }
    }
  }

  assert!(
    findings.is_empty(),
    "Git-Sync architecture boundary violation(s):\n{}",
    findings.join("\n")
  );
}

#[test]
fn inv_gitsync_source_03_no_graphql_transport_in_git_sync_engine() {
  let root = repo_root();
  let mut engine_files = Vec::new();
  visit_rs_files(&root.join("server/crates/api/src/git_sync_engine"), &mut engine_files);

  let mut findings = Vec::new();
  for path in engine_files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    if source.contains("async_graphql") {
      findings.push(format!(
        "{} references async_graphql; keep git_sync_engine transport-agnostic and map errors in graphql/",
        path.display()
      ));
    }
  }

  assert!(
    findings.is_empty(),
    "Git-Sync transport boundary violation(s):\n{}",
    findings.join("\n")
  );
}
