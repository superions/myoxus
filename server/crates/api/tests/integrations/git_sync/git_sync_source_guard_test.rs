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

#[test]
fn inv_gitsync_source_01_no_second_adapter_or_cli_git_path() {
  let root = repo_root();
  let source_roots = [
    root.join("server/crates/application/src/git_sync"),
    root.join("server/crates/api/src/git_sync_engine"),
    root.join("server/crates/infrastructure/src/git_sync"),
    root.join("server/crates/cli/src/git_sync"),
  ];

  let mut files = Vec::new();
  for source_root in source_roots {
    visit_rs_files(&source_root, &mut files);
  }

  let mut findings = Vec::new();
  for path in files {
    let source = fs::read_to_string(&path).unwrap_or_else(|e| panic!("read {}: {e}", path.display()));
    for forbidden in ["gix_adapter", "GixAdapter", "Command::new(\"git\")"] {
      if source.contains(forbidden) {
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
    let prod_part = source.split("#[cfg(test)]").next().unwrap_or(&source);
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
    let normalized = source
      .split_whitespace()
      .collect::<Vec<_>>()
      .join(" ")
      .to_ascii_uppercase();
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
      if normalized.contains(forbidden) {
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
