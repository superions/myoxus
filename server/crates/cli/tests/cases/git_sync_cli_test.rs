//! Integration coverage for `myoxus-cli git-sync`.
//!
//! These tests drive the compiled CLI binary against PostgreSQL. They focus on
//! operator-visible Git-Sync contracts that previously drifted from GraphQL:
//! doc+file conflict visibility, explicit status counters and trigger dedupe.

use crate::support;

use std::path::Path;
use std::process::{Command, Output};
use std::sync::Arc;

use myoxus_application::doc::DocService;
use myoxus_application::git_sync::ExportFrontmatter;
use myoxus_application::git_sync::export::{GitSyncManifest, GitSyncManifestDocument, compose_markdown_file};
use myoxus_application::markdown::content_hash;
use myoxus_application::organizer::{CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService};
use myoxus_infrastructure::doc::SqlxDocStore;
use serde_json::Value;
use sqlx::{PgPool, postgres::PgPoolOptions};
use support::database_url;
use tempfile::{TempDir, tempdir};
use uuid::Uuid;

const TEST_CRYPTO_PRIVATE_KEY: &str = "git-sync-cli-test-private-key";

async fn setup_pool() -> PgPool {
  let pool = PgPoolOptions::new()
    .max_connections(4)
    .connect(&database_url())
    .await
    .expect("connect test database");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("apply migrations for git-sync CLI tests");
  pool
}

fn cli_command(args: &[&str]) -> support::CliCommand {
  let mut command = support::cli_command();
  command
    .env("MYOXUS__DATABASE__URL", database_url())
    .env("MYOXUS__CRYPTO__PRIVATE_KEY", TEST_CRYPTO_PRIVATE_KEY)
    .arg("--json")
    .args(args);
  command
}

fn cli_output(args: &[&str]) -> Output {
  let storage = tempdir().expect("isolated CLI storage root");
  cli_command(args)
    .env("MYOXUS__STORAGE__ROOT", storage.path())
    .output()
    .expect("run myoxus-cli")
}

fn run_cli(args: &[&str]) -> Value {
  let output = cli_output(args);
  assert_success(&output);
  serde_json::from_slice(&output.stdout).expect("CLI stdout must be JSON")
}

/// Keep the simulated dispatcher alive through native startup, but stop polling
/// when its own CLI exits. Only the native post-intent dispatch wait is timed.
async fn run_cli_with_dispatch_ack(pool: &PgPool, profile_id: Uuid) -> Value {
  let args = [
    "git-sync".to_string(),
    "trigger".to_string(),
    profile_id.to_string(),
    "--timeout".to_string(),
    "3".to_string(),
  ];
  let mut child = tokio::task::spawn_blocking(move || {
    let borrowed = args.iter().map(String::as_str).collect::<Vec<_>>();
    cli_output(&borrowed)
  });
  let pending = tokio::select! {
    output = &mut child => {
      let output = output.expect("join native CLI output");
      panic!(
        "CLI exited before its Pending dispatch intent was observed\nstatus: {}\nstdout: {}\nstderr: {}",
        output.status,
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr),
      );
    }
    pending = async {
      loop {
        let pending: Option<Uuid> = sqlx::query_scalar(
          "SELECT id FROM git_sync_runs WHERE profile_id = $1 AND status = 'Pending' LIMIT 1",
        )
        .bind(profile_id)
        .fetch_optional(pool)
        .await?;
        if let Some(run_id) = pending {
          break Ok::<Uuid, sqlx::Error>(run_id);
        }
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
      }
    } => pending,
  };
  // Persist outside the selected polling future: observing child completion
  // must never cancel an acknowledgement query that may already have committed.
  let acknowledgement = match pending {
    Ok(run_id) => sqlx::query("UPDATE git_sync_runs SET job_id = $2 WHERE id = $1")
      .bind(run_id)
      .bind(format!("git-sync-{run_id}"))
      .execute(pool)
      .await
      .map(|result| result.rows_affected()),
    Err(error) => Err(error),
  };
  // Even a failed observer owns its subprocess until the native bounded wait
  // exits, retaining the private distribution and storage guards in cli_output.
  let output = child.await.expect("join native CLI output");
  assert!(
    matches!(&acknowledgement, Ok(1)),
    "simulated dispatch acknowledgement failed: {acknowledgement:?}\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr),
  );
  assert_success(&output);
  serde_json::from_slice(&output.stdout).expect("CLI stdout must be JSON")
}

fn run_cli_failure(args: &[&str]) -> String {
  let output = cli_output(args);
  assert!(
    !output.status.success(),
    "CLI unexpectedly succeeded\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stderr).into_owned()
}

fn run_cli_failure_output(args: &[&str]) -> Output {
  let output = cli_output(args);
  assert!(
    !output.status.success(),
    "CLI unexpectedly succeeded\nstdout: {}\nstderr: {}",
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  output
}

fn assert_success(output: &Output) {
  assert!(
    output.status.success(),
    "CLI failed\nstatus: {}\nstdout: {}\nstderr: {}",
    output.status,
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
}

fn git(dir: &Path, args: &[&str]) -> String {
  let output = Command::new("git")
    .args(args)
    .current_dir(dir)
    .env("GIT_TERMINAL_PROMPT", "0")
    .output()
    .unwrap_or_else(|error| panic!("failed to run git {}: {error}", args.join(" ")));
  assert!(
    output.status.success(),
    "git {} failed in {}\nstdout: {}\nstderr: {}",
    args.join(" "),
    dir.display(),
    String::from_utf8_lossy(&output.stdout),
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout).trim().to_string()
}

fn init_reconciliation_remote() -> (TempDir, TempDir, String) {
  let bare = tempdir().expect("bare repository");
  git(bare.path(), &["init", "--bare", "--initial-branch=main"]);
  let work = tempdir().expect("work repository");
  git(work.path(), &["init", "--initial-branch=main"]);
  git(work.path(), &["config", "user.email", "git-sync-cli@test.local"]);
  git(work.path(), &["config", "user.name", "Git Sync CLI Test"]);
  let remote_url = format!("file://{}", bare.path().display());
  git(work.path(), &["remote", "add", "origin", &remote_url]);
  (bare, work, remote_url)
}

fn write_reconciliation_remote(
  work: &TempDir,
  workspace_id: Uuid,
  documents: &[(Uuid, Uuid, &str, &str, &str)],
  message: &str,
) -> String {
  let mut manifest_documents = Vec::new();
  for (doc_id, sync_id, title, repo_path, body) in documents {
    let path = work.path().join(repo_path);
    std::fs::create_dir_all(path.parent().expect("document parent")).expect("create document parent");
    let frontmatter = ExportFrontmatter {
      sync_id: *sync_id,
      doc_id: *doc_id,
      workspace_id,
      title: (*title).to_string(),
    };
    std::fs::write(&path, compose_markdown_file(&frontmatter, body)).expect("write remote document");
    manifest_documents.push(GitSyncManifestDocument {
      doc_id: *doc_id,
      organizer_entry_id: None,
      organizer_folder_ids: Vec::new(),
      repo_path: (*repo_path).to_string(),
      title: (*title).to_string(),
      content_hash: content_hash(body),
      source_format: None,
    });
  }
  let control = work.path().join(".myoxus");
  std::fs::create_dir_all(&control).expect("create control directory");
  let manifest = GitSyncManifest::new(workspace_id, "cli-fixture".to_string(), Vec::new(), manifest_documents);
  std::fs::write(
    control.join("git-sync-manifest.json"),
    manifest.to_json().expect("serialize manifest"),
  )
  .expect("write manifest");
  git(work.path(), &["add", "."]);
  git(work.path(), &["commit", "-m", message]);
  git(work.path(), &["push", "-u", "origin", "main"]);
  git(work.path(), &["rev-parse", "HEAD"])
}

#[tokio::test]
async fn inv_cli_gitsync_bootstrap_is_guarded_complete_and_converges_to_no_op() {
  let pool = setup_pool().await;
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let profile_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let external_id = "BootstrapNanoPlacement8kR";
  let (bare, work, remote_url) = init_reconciliation_remote();
  std::fs::create_dir_all(work.path().join("content")).expect("create managed root");
  std::fs::create_dir_all(work.path().join("content/child/.myoxus")).expect("create detached child root");
  std::fs::write(work.path().join("content/child/README.md"), "# Child overview\n").expect("write child overview");
  std::fs::write(work.path().join("content/child/note.md"), "# Child content\n").expect("write child content");
  std::fs::write(
    work.path().join("content/child/.myoxus/git-sync-manifest.json"),
    "{\"child\":\"owns this subtree\"}\n",
  )
  .expect("write child manifest");
  std::fs::create_dir_all(work.path().join(".myoxus")).expect("create control root");
  std::fs::write(work.path().join("content/stale.md"), "# stale\n").expect("write stale markdown");
  std::fs::write(work.path().join("README.txt"), "outside managed root\n").expect("write outside-root content");
  std::fs::write(
    work.path().join(".myoxus/git-sync-manifest.json"),
    serde_json::to_vec_pretty(&serde_json::json!({
      "schemaVersion": 1,
      "exporterVersion": "stale",
      "workspaceId": workspace_id,
      "organizerRevision": "stale",
      "folders": [],
      "documents": []
    }))
    .unwrap(),
  )
  .expect("write stale manifest");
  git(work.path(), &["add", "."]);
  git(work.path(), &["commit", "-m", "stale bootstrap fixture"]);
  git(work.path(), &["push", "-u", "origin", "main"]);
  let initial_oid = git(work.path(), &["rev-parse", "HEAD"]);

  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, 'Bootstrap CLI', now())")
    .bind(user_id)
    .bind(format!("bootstrap-{user_id}@test.local"))
    .execute(&pool)
    .await
    .expect("insert bootstrap user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'Bootstrap CLI', false)")
    .bind(workspace_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert bootstrap workspace");
  sqlx::query("INSERT INTO docs (id, external_id, workspace_id, title) VALUES ($1, $2, $3, 'Empty')")
    .bind(doc_id)
    .bind(external_id)
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("insert empty bootstrap document");
  let organizer = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
  organizer
    .create_folder(
      workspace_id,
      CreateOrganizerFolder {
        id: "bootstrap-folder".to_string(),
        parent_id: None,
        name: "Nano folder".to_string(),
        index: Some("a0".to_string()),
      },
    )
    .await
    .expect("create bootstrap Organizer folder");
  organizer
    .create_link(
      workspace_id,
      CreateOrganizerLink {
        id: "bootstrap-entry".to_string(),
        parent_id: "bootstrap-folder".to_string(),
        link_type: OrganizerLinkType::Doc,
        target_id: external_id.to_string(),
        target_workspace_id: None,
        index: Some("a0".to_string()),
      },
    )
    .await
    .expect("create NanoID Organizer link");
  sqlx::query(
    "INSERT INTO git_sync_profiles
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction,
        trigger_mode, auth_method, enabled)
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'MyoxusToGit',
             'Manual', 'HttpsToken', false)",
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(user_id)
  .bind(&remote_url)
  .execute(&pool)
  .await
  .expect("insert disabled bootstrap profile");
  let credential_id = Uuid::new_v4();
  let credential = myoxus_infrastructure::crypto::encrypt(TEST_CRYPTO_PRIVATE_KEY, br#"{"token":"local-fixture"}"#)
    .expect("encrypt bootstrap credential");
  sqlx::query(
    "INSERT INTO git_sync_credentials (id, profile_id, auth_method, label, encrypted_data)
     VALUES ($1, $2, 'HttpsToken', 'Bootstrap fixture', $3)",
  )
  .bind(credential_id)
  .bind(profile_id)
  .bind(credential)
  .execute(&pool)
  .await
  .expect("insert bootstrap credential");
  sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
    .bind(profile_id)
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect("bind bootstrap credential");
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  store
    .add_scope_exclusion(myoxus_infrastructure::git_sync::NewScopeExclusion {
      profile_id,
      repo_path: "content/child",
      is_directory: true,
      destination_profile_id: None,
      originating_operation_id: Uuid::new_v4(),
      expected_scope_revision: 0,
    })
    .await
    .expect("keep the detached child's ownership fence");

  let remote_before = git(bare.path(), &["rev-parse", "refs/heads/main"]);
  let attempts_before: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_bootstrap_attempts WHERE profile_id = $1")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .expect("count attempts before dry-run");
  let dry_run = run_cli(&["git-sync", "bootstrap", &profile_id.to_string()]);
  assert_eq!(dry_run["attempt"], Value::Null);
  assert_eq!(dry_run["report"]["expectedRemoteOid"], initial_oid);
  assert_eq!(dry_run["report"]["documents"], 1);
  assert!(
    dry_run["report"]["writes"]
      .as_array()
      .unwrap()
      .iter()
      .any(|path| path == "content/nano-folder/empty.md")
  );
  assert_eq!(dry_run["report"]["deletes"], serde_json::json!(["content/stale.md"]));
  for path in [
    "content/child/README.md",
    "content/child/note.md",
    "content/child/.myoxus/git-sync-manifest.json",
  ] {
    assert!(
      !dry_run["report"]["writes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|entry| entry == path)
        && !dry_run["report"]["deletes"]
          .as_array()
          .unwrap()
          .iter()
          .any(|entry| entry == path),
      "bootstrap may not plan a write or deletion inside the detached child: {path}"
    );
  }
  assert_eq!(git(bare.path(), &["rev-parse", "refs/heads/main"]), remote_before);
  let attempts_after_dry_run: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_bootstrap_attempts WHERE profile_id = $1")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .expect("count attempts after dry-run");
  assert_eq!(attempts_after_dry_run, attempts_before);

  let wrong_oid = "0".repeat(40);
  let wrong = run_cli_failure(&[
    "git-sync",
    "bootstrap",
    &profile_id.to_string(),
    "--apply",
    "--expected-remote-oid",
    &wrong_oid,
  ]);
  assert!(wrong.contains("remote branch moved"), "{wrong}");
  let attempts_after_wrong_oid: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_bootstrap_attempts WHERE profile_id = $1")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .expect("count attempts after wrong OID");
  assert_eq!(attempts_after_wrong_oid, attempts_before);

  let applied = run_cli(&[
    "git-sync",
    "bootstrap",
    &profile_id.to_string(),
    "--apply",
    "--expected-remote-oid",
    &initial_oid,
  ]);
  assert_eq!(applied["attempt"]["phase"], "Completed");
  assert_eq!(applied["report"]["noOp"], true);
  assert_ne!(git(bare.path(), &["rev-parse", "refs/heads/main"]), initial_oid);
  assert!(
    !git(bare.path(), &["ls-tree", "-r", "--name-only", "main"])
      .lines()
      .any(|path| path == "content/stale.md")
  );
  assert_eq!(git(bare.path(), &["show", "main:README.txt"]), "outside managed root");
  for path in [
    "content/child/README.md",
    "content/child/note.md",
    "content/child/.myoxus/git-sync-manifest.json",
  ] {
    assert_eq!(
      git(bare.path(), &["show", &format!("main:{path}")]),
      git(work.path(), &["show", &format!("{initial_oid}:{path}")]),
      "bootstrap must preserve the child bytes: {path}"
    );
  }
  assert!(
    git(bare.path(), &["show", "main:content/nano-folder/empty.md"]).contains("title: \"Empty\""),
    "documents must be materialized as first-class Markdown"
  );

  let manifest: Value = serde_json::from_str(&git(bare.path(), &["show", "main:.myoxus/git-sync-manifest.json"]))
    .expect("bootstrap manifest JSON");
  let manifest_document = manifest["documents"]
    .as_array()
    .expect("bootstrap manifest documents")
    .iter()
    .find(|document| document["docId"] == doc_id.to_string())
    .expect("NanoID-linked bootstrap manifest document");
  assert_eq!(manifest_document["organizerEntryId"], "bootstrap-entry");
  assert_eq!(
    manifest_document["organizerFolderIds"],
    serde_json::json!(["bootstrap-folder"])
  );
  assert_eq!(manifest_document["repoPath"], "content/nano-folder/empty.md");
  let typed: GitSyncManifest = serde_json::from_value(manifest.clone()).unwrap();
  for output in typed.overview_outputs() {
    let bytes = git(bare.path(), &["show", &format!("main:{}", output.repo_path)]);
    // The command helper trims the final newline; verify the stored blob bytes.
    let raw = Command::new("git")
      .arg("-C")
      .arg(bare.path())
      .args(["show", &format!("main:{}", output.repo_path)])
      .output()
      .unwrap();
    assert!(raw.status.success());
    myoxus_application::git_sync::overview::verify_git_overview_bytes(&raw.stdout, &output.content_hash).unwrap();
    assert!(
      dry_run["report"]["writes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|path| path == &output.repo_path)
    );
    assert!(bytes.contains("## Documents"));
  }
  assert!(typed.overview.is_some());
  let bound_doc_id: Uuid =
    sqlx::query_scalar("SELECT doc_id FROM git_sync_document_bindings WHERE profile_id = $1 AND tombstone = false")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .expect("bootstrap binding internal document UUID");
  assert_eq!(bound_doc_id, doc_id);

  let active_bindings: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_document_bindings WHERE profile_id = $1 AND tombstone = false")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .unwrap();
  let baselines: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM git_sync_document_bindings b WHERE b.baseline_content_hash IS NOT NULL AND b.profile_id = $1 AND b.tombstone = false",
  )
  .bind(profile_id)
  .fetch_one(&pool)
  .await
  .unwrap();
  let owners: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_bindings WHERE NOT tombstone AND profile_id = $1")
      .bind(profile_id)
      .fetch_one(&pool)
      .await
      .unwrap();
  assert_eq!((active_bindings, baselines, owners), (1, 1, 1));
  let second = run_cli(&["git-sync", "bootstrap", &profile_id.to_string()]);
  assert_eq!(second["report"]["noOp"], true);
  assert_eq!(second["report"]["writes"], serde_json::json!([]));
  assert_eq!(second["report"]["deletes"], serde_json::json!([]));

  git(work.path(), &["pull", "--ff-only"]);
  std::fs::write(work.path().join("content/unknown.bin"), [0_u8, 1, 2]).expect("write unknown binary");
  git(work.path(), &["add", "content/unknown.bin"]);
  git(work.path(), &["commit", "-m", "unknown managed binary"]);
  git(work.path(), &["push"]);
  let unknown = run_cli_failure(&["git-sync", "bootstrap", &profile_id.to_string()]);
  assert!(
    unknown.contains("unknown non-Markdown content") && unknown.contains("content/unknown.bin"),
    "{unknown}"
  );

  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("delete bootstrap workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("delete bootstrap user");
}

struct SeededGitSync {
  user_id: Uuid,
  workspace_id: Uuid,
  profile_id: Uuid,
  run_id: Uuid,
  pre_push_run_id: Uuid,
  reconciliation_run_id: Uuid,
  verified_oid: String,
  reconciliation_oid: String,
  doc_conflict_id: Uuid,
  file_conflict_id: Uuid,
  partial_session_id: Uuid,
}

#[tokio::test]
async fn inv_cli_gitsync03_reconcile_reports_adoption_and_unresolved_identity() {
  let pool = setup_pool().await;
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let profile_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let sync_id = Uuid::new_v4();
  let (_bare, work, remote_url) = init_reconciliation_remote();
  let first_oid = write_reconciliation_remote(
    &work,
    workspace_id,
    &[(doc_id, sync_id, "Adopted", "content/adopted.md", "# Adopted\n")],
    "initial reconciliation fixture",
  );

  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, 'CLI reconcile', now())")
    .bind(user_id)
    .bind(format!("cli-reconcile-{user_id}@test.local"))
    .execute(&pool)
    .await
    .expect("insert reconcile user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'CLI reconcile', false)")
    .bind(workspace_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert reconcile workspace");
  sqlx::query("INSERT INTO docs (id, workspace_id, title) VALUES ($1, $2, 'Adopted')")
    .bind(doc_id)
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("insert adoptable document");
  sqlx::query(
    "INSERT INTO git_sync_profiles
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction,
        trigger_mode, auth_method, enabled)
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'MyoxusToGit',
             'Manual', 'HttpsToken', false)",
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(user_id)
  .bind(&remote_url)
  .execute(&pool)
  .await
  .expect("insert disabled reconcile profile");
  let credential_id = Uuid::new_v4();
  let credential = myoxus_infrastructure::crypto::encrypt(TEST_CRYPTO_PRIVATE_KEY, br#"{"token":"local-fixture"}"#)
    .expect("encrypt fixture credential");
  sqlx::query(
    "INSERT INTO git_sync_credentials (id, profile_id, auth_method, label, encrypted_data)
     VALUES ($1, $2, 'HttpsToken', 'CLI fixture', $3)",
  )
  .bind(credential_id)
  .bind(profile_id)
  .bind(credential)
  .execute(&pool)
  .await
  .expect("insert reconcile credential");
  sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
    .bind(profile_id)
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect("bind reconcile credential");

  let dry_run = run_cli(&["git-sync", "reconcile", &profile_id.to_string()]);
  assert_eq!(dry_run["changesRequired"], true);
  assert_eq!(dry_run["bindingAdoptions"][0]["docId"], doc_id.to_string());
  assert_eq!(dry_run["bindingAdoptions"][0]["syncId"], sync_id.to_string());
  assert_eq!(dry_run["bindingAdoptions"][0]["repoPath"], "content/adopted.md");
  assert_eq!(dry_run["unresolvedRemoteDocuments"], serde_json::json!([]));

  let applied = run_cli(&[
    "git-sync",
    "reconcile",
    &profile_id.to_string(),
    "--apply",
    "--expected-remote-oid",
    &first_oid,
  ]);
  assert_eq!(applied["bindingAdoptions"][0]["docId"], doc_id.to_string());
  let no_op = run_cli(&["git-sync", "reconcile", &profile_id.to_string()]);
  assert_eq!(no_op["changesRequired"], false);
  assert_eq!(no_op["bindingAdoptions"], serde_json::json!([]));

  let unknown_doc_id = Uuid::new_v4();
  let unknown_sync_id = Uuid::new_v4();
  let moved_oid = write_reconciliation_remote(
    &work,
    workspace_id,
    &[
      (doc_id, sync_id, "Adopted", "content/adopted.md", "# Adopted\n"),
      (
        unknown_doc_id,
        unknown_sync_id,
        "Unknown",
        "content/unknown.md",
        "# Unknown\n",
      ),
    ],
    "add unresolved remote document",
  );
  let rejected = run_cli_failure_output(&[
    "git-sync",
    "reconcile",
    &profile_id.to_string(),
    "--apply",
    "--expected-remote-oid",
    &moved_oid,
  ]);
  let rejected_report: Value =
    serde_json::from_slice(&rejected.stdout).expect("rejected apply stdout must remain one JSON report");
  assert_eq!(rejected_report["changesRequired"], true);
  assert_eq!(
    rejected_report["unresolvedRemoteDocuments"][0],
    serde_json::json!({
      "docId": unknown_doc_id,
      "syncId": unknown_sync_id,
      "repoPath": "content/unknown.md",
      "reason": "unknown_document_id",
    })
  );
  assert!(
    String::from_utf8_lossy(&rejected.stderr).contains("unresolved remote document"),
    "stderr must give a concise non-sensitive rejection reason: {}",
    String::from_utf8_lossy(&rejected.stderr)
  );

  sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM docs WHERE workspace_id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .ok();
}

async fn seed_git_sync_surface(pool: &PgPool, suffix: &str) -> SeededGitSync {
  let user_id = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, $3, now())")
    .bind(user_id)
    .bind(format!("{suffix}-{user_id}@test.local"))
    .bind(format!("cli git sync {suffix}"))
    .execute(pool)
    .await
    .expect("insert user");

  let workspace_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO workspaces (id, owner_user_id, name, public, enable_ai, enable_sharing, enable_url_preview, enable_doc_embedding) \
     VALUES ($1, $2, $3, false, true, true, true, true)",
  )
  .bind(workspace_id)
  .bind(user_id)
  .bind(format!("git-sync-cli-{workspace_id}"))
  .execute(pool)
  .await
  .expect("insert workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
     VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(user_id)
  .execute(pool)
  .await
  .expect("insert accepted Git-Sync owner membership");

  let profile_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles \
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled) \
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', true)",
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(user_id)
  .bind(format!("https://git.example.test/myoxus/{profile_id}.git"))
  .execute(pool)
  .await
  .expect("insert profile");

  let run_id = Uuid::new_v4();
  let verified_oid = "a".repeat(40);
  sqlx::query(
    "INSERT INTO git_sync_runs \
       (id, profile_id, direction, trigger_source, status, started_at, finished_at,
        commit_before, commit_after, observed_remote_oid, job_id,
        docs_created, docs_updated, docs_deleted, conflicts_found) \
     VALUES ($1, $2, 'Bidirectional', 'Manual', 'Completed',
             now() - interval '3 minutes', now() - interval '2 minutes',
             $3, $4, $4, 'completed-job', 1, 2, 3, 4)",
  )
  .bind(run_id)
  .bind(profile_id)
  .bind("0".repeat(40))
  .bind(&verified_oid)
  .execute(pool)
  .await
  .expect("insert run");

  let pre_push_run_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_runs \
       (id, profile_id, direction, trigger_source, status, started_at, finished_at,
        commit_before, job_id, error_message, error_class,
        docs_created, docs_updated, docs_deleted, conflicts_found) \
     VALUES ($1, $2, 'MyoxusToGit', 'Polling', 'Failed',
             now() - interval '2 minutes', now() - interval '1 minute',
             $3, 'pre-push-job', 'remote unavailable', 'GitNetwork',
             0, 0, 0, 0)",
  )
  .bind(pre_push_run_id)
  .bind(profile_id)
  .bind(&verified_oid)
  .execute(pool)
  .await
  .expect("insert pre-push failure");

  let reconciliation_run_id = Uuid::new_v4();
  let reconciliation_oid = "b".repeat(40);
  sqlx::query(
    "INSERT INTO git_sync_runs \
       (id, profile_id, direction, trigger_source, status, started_at, finished_at,
        commit_before, observed_remote_oid, reconciliation_required,
        reconciliation_reason, job_id, error_message, error_class,
        docs_created, docs_updated, docs_deleted, conflicts_found) \
     VALUES ($1, $2, 'GitToMyoxus', 'Webhook', 'Failed',
             now() - interval '1 minute', now(), $3, $4, true,
             'remote moved; database finalization rolled back',
             'reconciliation-job', 'reconciliation required', 'InternalError',
             5, 6, 7, 1)",
  )
  .bind(reconciliation_run_id)
  .bind(profile_id)
  .bind(&verified_oid)
  .bind(&reconciliation_oid)
  .execute(pool)
  .await
  .expect("insert reconciliation-required failure");

  let doc_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO docs (id, workspace_id, title, default_role, is_workspace_root, created_by, updated_by) \
     VALUES ($1, $2, $3, 'viewer', false, $4, $4)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(format!("git sync cli doc {doc_id}"))
  .bind(user_id)
  .execute(pool)
  .await
  .expect("insert doc");

  let binding_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_document_bindings \
       (id, profile_id, workspace_id, doc_id, sync_id, repo_path, content_hash, tombstone) \
     VALUES ($1, $2, $3, $4, $5, 'content/doc.md', 'doc-hash', false)",
  )
  .bind(binding_id)
  .bind(profile_id)
  .bind(workspace_id)
  .bind(doc_id)
  .bind(Uuid::new_v4())
  .execute(pool)
  .await
  .expect("insert doc binding");

  let file_binding_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_file_bindings \
       (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size, tombstoned) \
     VALUES ($1, $2, $3, $4, 'content/assets/check.png', 'file-hash', 'image/png', 42, false)",
  )
  .bind(file_binding_id)
  .bind(profile_id)
  .bind(workspace_id)
  .bind(format!("git-sync/{profile_id}/content/assets/check.png"))
  .execute(pool)
  .await
  .expect("insert file binding");

  let doc_conflict_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_conflicts \
       (id, profile_id, binding_id, doc_id, repo_path, conflict_type, resolution) \
     VALUES ($1, $2, $3, $4, 'content/doc.md', 'BothModified', 'Open')",
  )
  .bind(doc_conflict_id)
  .bind(profile_id)
  .bind(binding_id)
  .bind(doc_id)
  .execute(pool)
  .await
  .expect("insert doc conflict");

  let file_conflict_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_file_conflicts \
       (id, profile_id, run_id, binding_id, blob_key, repo_path, conflict_type, resolution, git_hash, myoxus_hash, baseline_hash) \
     VALUES ($1, $2, $3, $4, $5, 'content/assets/check.png', 'BothModified', 'Open', 'git', 'myoxus', 'base')",
  )
  .bind(file_conflict_id)
  .bind(profile_id)
  .bind(run_id)
  .bind(file_binding_id)
  .bind(format!("git-sync/{profile_id}/content/assets/check.png"))
  .execute(pool)
  .await
  .expect("insert file conflict");

  let partial_session_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_partial_sessions \
       (id, profile_id, direction, source_git_commit_oid, status, total_items, processed_items, failed_items, created_run_id, last_run_id) \
     VALUES ($1, $2, 'Bidirectional', 'abc123', 'Open', 5, 3, 1, $3, $3)",
  )
  .bind(partial_session_id)
  .bind(profile_id)
  .bind(run_id)
  .execute(pool)
  .await
  .expect("insert partial session");

  SeededGitSync {
    user_id,
    workspace_id,
    profile_id,
    run_id,
    pre_push_run_id,
    reconciliation_run_id,
    verified_oid,
    reconciliation_oid,
    doc_conflict_id,
    file_conflict_id,
    partial_session_id,
  }
}

async fn cleanup_seed(pool: &PgPool, seed: &SeededGitSync) {
  sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
    .bind(seed.profile_id)
    .execute(pool)
    .await
    .expect("delete seeded Git-Sync profile");
  sqlx::query("DELETE FROM docs WHERE workspace_id = $1")
    .bind(seed.workspace_id)
    .execute(pool)
    .await
    .expect("delete seeded Git-Sync documents");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(seed.workspace_id)
    .execute(pool)
    .await
    .expect("delete seeded Git-Sync workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(seed.user_id)
    .execute(pool)
    .await
    .expect("delete seeded Git-Sync user");
}

async fn set_app_config(pool: &PgPool, key: &str, value: Value) -> Option<Value> {
  let previous = sqlx::query_scalar::<_, Value>("SELECT value FROM app_configs WHERE id = $1")
    .bind(key)
    .fetch_optional(pool)
    .await
    .expect("read previous app config");
  sqlx::query(
    "INSERT INTO app_configs (id, value, created_at, updated_at) \
     VALUES ($1, $2, now(), now()) \
     ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
  )
  .bind(key)
  .bind(value)
  .execute(pool)
  .await
  .expect("upsert app config");
  previous
}

async fn restore_app_config(pool: &PgPool, key: &str, previous: Option<Value>) {
  if let Some(value) = previous {
    sqlx::query("UPDATE app_configs SET value = $2, updated_at = now() WHERE id = $1")
      .bind(key)
      .bind(value)
      .execute(pool)
      .await
      .ok();
  } else {
    sqlx::query("DELETE FROM app_configs WHERE id = $1")
      .bind(key)
      .execute(pool)
      .await
      .ok();
  }
}

#[tokio::test]
async fn inv_cli_gitsync01_status_and_conflicts_include_doc_and_file_surface() {
  let pool = setup_pool().await;
  let seed = seed_git_sync_surface(&pool, "inv-cli-gitsync01").await;

  let conflicts = run_cli(&["git-sync", "conflicts", &seed.profile_id.to_string()]);
  let conflicts = conflicts.as_array().expect("conflicts output is array");
  assert_eq!(
    conflicts.len(),
    2,
    "CLI must show doc and file conflicts: {conflicts:?}"
  );
  assert!(
    conflicts
      .iter()
      .any(|row| row["object_kind"] == "document" && row["id"] == seed.doc_conflict_id.to_string()),
    "document conflict missing: {conflicts:?}"
  );
  assert!(
    conflicts.iter().any(|row| row["object_kind"] == "file"
      && row["id"] == seed.file_conflict_id.to_string()
      && row["run_id"] == seed.run_id.to_string()
      && row["blob_key"].as_str().unwrap_or_default().starts_with("git-sync/")),
    "file conflict with blob/run identity missing: {conflicts:?}"
  );

  let status = run_cli(&["git-sync", "status", &seed.profile_id.to_string()]);
  let rows = status.as_array().expect("status output is an array");
  let row = rows
    .iter()
    .find(|row| row["id"] == seed.run_id.to_string())
    .expect("completed run is present");
  assert_eq!(row["id"], seed.run_id.to_string());
  assert_eq!(row["docs_created"], 1);
  assert_eq!(row["docs_updated"], 2);
  assert_eq!(row["docs_deleted"], 3);
  assert_eq!(row["conflicts_found"], 4);
  assert_eq!(row["open_doc_conflicts"], 1);
  assert_eq!(row["open_file_conflicts"], 1);
  assert_eq!(row["total_doc_bindings"], 1);
  assert_eq!(row["total_file_bindings"], 1);
  assert_eq!(row["partial_session_id"], seed.partial_session_id.to_string());
  assert_eq!(row["partial_status"], "Open");
  assert_eq!(row["partial_has_more"], true);
  assert_eq!(row["partial_total_items"], 5);
  assert_eq!(row["partial_processed_items"], 3);
  assert_eq!(row["partial_failed_items"], 1);

  cleanup_seed(&pool, &seed).await;
}

#[tokio::test]
async fn inv_cli_gitsync04_status_preserves_nullable_cross_system_run_truth() {
  let pool = setup_pool().await;
  let seed = seed_git_sync_surface(&pool, "inv-cli-gitsync04").await;

  let status = run_cli(&["git-sync", "status", &seed.profile_id.to_string(), "--limit", "10"]);
  let rows = status.as_array().expect("status output is an array");
  assert_eq!(rows.len(), 3, "all three deterministic run states must be visible");

  let completed = rows
    .iter()
    .find(|row| row["id"] == seed.run_id.to_string())
    .expect("completed run");
  assert_eq!(completed["trigger_source"], "Manual");
  assert_eq!(completed["commit_after"], seed.verified_oid);
  assert_eq!(completed["observed_remote_oid"], seed.verified_oid);
  assert_eq!(completed["reconciliation_required"], false);
  assert!(completed["reconciliation_reason"].is_null());
  assert!(completed["error_class"].is_null());

  let pre_push = rows
    .iter()
    .find(|row| row["id"] == seed.pre_push_run_id.to_string())
    .expect("pre-push failure");
  assert_eq!(pre_push["trigger_source"], "Polling");
  assert_eq!(pre_push["error_class"], "GitNetwork");
  assert!(pre_push["commit_after"].is_null());
  assert!(pre_push["observed_remote_oid"].is_null());
  assert!(pre_push["reconciliation_reason"].is_null());
  assert_eq!(pre_push["reconciliation_required"], false);

  let reconciliation = rows
    .iter()
    .find(|row| row["id"] == seed.reconciliation_run_id.to_string())
    .expect("reconciliation-required failure");
  assert_eq!(reconciliation["trigger_source"], "Webhook");
  assert!(reconciliation["commit_after"].is_null());
  assert_eq!(reconciliation["observed_remote_oid"], seed.reconciliation_oid);
  assert_eq!(reconciliation["reconciliation_required"], true);
  assert_eq!(
    reconciliation["reconciliation_reason"],
    "remote moved; database finalization rolled back"
  );
  assert_eq!(reconciliation["docs_created"], 5);
  assert_eq!(reconciliation["docs_updated"], 6);
  assert_eq!(reconciliation["docs_deleted"], 7);

  cleanup_seed(&pool, &seed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inv_cli_gitsync02_trigger_dedupes_pending_runs_and_respects_effective_policy() {
  let pool = setup_pool().await;
  let seed = seed_git_sync_surface(&pool, "inv-cli-gitsync02").await;
  sqlx::query("DELETE FROM git_sync_runs WHERE profile_id = $1")
    .bind(seed.profile_id)
    .execute(&pool)
    .await
    .expect("remove seed completed run");

  let previous_enabled = set_app_config(&pool, "git_sync.enabled", Value::Bool(true)).await;
  let previous_directions = set_app_config(
    &pool,
    "git_sync.allowed_directions",
    serde_json::json!(["bidirectional", "myoxus_to_git", "git_to_myoxus"]),
  )
  .await;

  let first = run_cli_with_dispatch_ack(&pool, seed.profile_id).await;
  let second = run_cli(&["git-sync", "trigger", &seed.profile_id.to_string(), "--timeout", "3"]);
  let first_row = first
    .as_array()
    .and_then(|rows| rows.first())
    .expect("first trigger row");
  let second_row = second
    .as_array()
    .and_then(|rows| rows.first())
    .expect("second trigger row");
  assert_eq!(
    first_row["run_id"], second_row["run_id"],
    "second trigger must reuse existing pending run"
  );
  assert_eq!(
    first_row["direction"], "Bidirectional",
    "omitted CLI direction must use the profile direction"
  );
  assert_eq!(
    first_row["job_id"], second_row["job_id"],
    "CLI success requires the same persisted dispatch acknowledgement"
  );
  assert!(
    second_row["note"]
      .as_str()
      .unwrap_or_default()
      .contains("Existing unfinished run reused"),
    "second trigger must explain dedupe: {second_row:?}"
  );
  let pending_count: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_runs WHERE profile_id = $1 AND status = 'Pending'")
      .bind(seed.profile_id)
      .fetch_one(&pool)
      .await
      .expect("count pending runs");
  assert_eq!(pending_count, 1, "CLI trigger must not create duplicate Pending runs");

  let mismatch = run_cli_failure(&[
    "git-sync",
    "trigger",
    &seed.profile_id.to_string(),
    "--direction",
    "MyoxusToGit",
  ]);
  assert!(
    mismatch.contains("must equal the configured profile direction"),
    "explicit direction widening must fail closed: {mismatch}"
  );
  let count_after_mismatch: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM git_sync_runs WHERE profile_id = $1")
    .bind(seed.profile_id)
    .fetch_one(&pool)
    .await
    .expect("count runs after rejected widening");
  assert_eq!(
    count_after_mismatch, 1,
    "rejected direction widening must not create a run artifact"
  );

  set_app_config(&pool, "git_sync.enabled", Value::Bool(false)).await;
  let stderr = run_cli_failure(&["git-sync", "trigger", &seed.profile_id.to_string()]);
  assert!(
    stderr.contains("Git Sync is disabled by effective administrator policy"),
    "disabled policy error missing: {stderr}"
  );

  restore_app_config(&pool, "git_sync.enabled", previous_enabled).await;
  restore_app_config(&pool, "git_sync.allowed_directions", previous_directions).await;
  cleanup_seed(&pool, &seed).await;
}
#[tokio::test]
async fn token_rotation_cli_uses_minimal_arguments_and_scrubbed_shared_states() {
  let pool = setup_pool().await;
  let seed = seed_git_sync_surface(&pool, "token-rotation").await;
  let token = "compiled-cli-rotation-secret";
  let encrypted = myoxus_infrastructure::crypto::encrypt(
    TEST_CRYPTO_PRIVATE_KEY,
    format!(r#"{{"token":"{token}","username":null}}"#).as_bytes(),
  )
  .expect("encrypt CLI rotation credential");
  let credential_id: Uuid = sqlx::query_scalar(
    "INSERT INTO git_sync_credentials
       (profile_id, auth_method, label, encrypted_data, expires_at)
     VALUES ($1, 'HttpsToken', 'rotation-cli', $2, now() + interval '7 days')
     RETURNING id",
  )
  .bind(seed.profile_id)
  .bind(encrypted)
  .fetch_one(&pool)
  .await
  .expect("insert CLI rotation credential");
  sqlx::query(
    "UPDATE git_sync_profiles
     SET repo_url = $2, credential_id = $3, updated_at = now()
     WHERE id = $1",
  )
  .bind(seed.profile_id)
  .bind(format!("https://127.0.0.1:1/acme/{}.git", seed.profile_id))
  .bind(credential_id)
  .execute(&pool)
  .await
  .expect("activate CLI rotation credential");

  let configured = run_cli(&[
    "git-sync",
    "token-rotation",
    "configure",
    &seed.profile_id.to_string(),
    "--provider",
    "GitLab",
    "--enabled",
    "true",
    "--renew-before-days",
    "30",
    "--requested-lifetime-days",
    "90",
  ]);
  let configured = configured
    .as_array()
    .and_then(|rows| rows.first())
    .expect("configured row");
  assert_eq!(configured["provider"], "GitLab");
  assert_eq!(configured["state"], "Configured");
  assert_eq!(configured["enabled"], true);

  let status = run_cli(&["git-sync", "token-rotation", "status", &seed.profile_id.to_string()]);
  let serialized = serde_json::to_string(&status).expect("serialize CLI rotation status");
  for forbidden in [token, "scope", "accessLevel", "branch", "remoteTokenId"] {
    assert!(
      !serialized.contains(forbidden),
      "CLI rotation status exposed {forbidden}"
    );
  }

  let failed = run_cli_failure_output(&["git-sync", "token-rotation", "run-now", &seed.profile_id.to_string()]);
  let failure_output = format!(
    "{}{}",
    String::from_utf8_lossy(&failed.stdout),
    String::from_utf8_lossy(&failed.stderr)
  );
  assert!(!failure_output.contains(token));
  let failed_status = run_cli(&["git-sync", "token-rotation", "status", &seed.profile_id.to_string()]);
  assert_eq!(failed_status[0]["state"], "Failed");

  cleanup_seed(&pool, &seed).await;
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn inv_cli_gitsync05_cron_preview_status_and_manual_trigger_share_durable_state() {
  let pool = setup_pool().await;
  let seed = seed_git_sync_surface(&pool, "inv-cli-gitsync05").await;
  sqlx::query("DELETE FROM git_sync_runs WHERE profile_id = $1")
    .bind(seed.profile_id)
    .execute(&pool)
    .await
    .expect("remove seed runs");
  let next = chrono::DateTime::parse_from_rfc3339("2099-01-01T05:00:00Z")
    .unwrap()
    .with_timezone(&chrono::Utc);
  sqlx::query(
    "WITH profile AS (UPDATE git_sync_profiles
     SET trigger_mode = 'Cron',
         polling_interval_secs = NULL,
         cron_expression = '0 * * * *',
         cron_timezone = 'UTC',
          cron_misfire_policy = 'RunOnce'
      WHERE id=$1 RETURNING id,workspace_id,owner_id)
      INSERT INTO scheduling_schedules(id,workspace_id,actor_id,admission_zone,target_json,next_nominal,next_due_at,next_admission_at)
      SELECT id,workspace_id,owner_id,'UTC',jsonb_build_object('kind','git_cron','profile_id',id),
        jsonb_build_object('kind','local_date_time','value',to_char($2::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')),$2,$2
      FROM profile",
  )
  .bind(seed.profile_id)
  .bind(next)
  .execute(&pool)
  .await
  .expect("configure Cron profile");
  let previous_enabled = set_app_config(&pool, "git_sync.enabled", Value::Bool(true)).await;
  let previous_directions = set_app_config(
    &pool,
    "git_sync.allowed_directions",
    serde_json::json!(["bidirectional", "myoxus_to_git", "git_to_myoxus"]),
  )
  .await;

  let preview = run_cli(&[
    "git-sync",
    "schedule-preview",
    "--cron",
    "0 * * * *",
    "--cron-timezone",
    "UTC",
    "--count",
    "3",
  ]);
  let preview = preview.as_array().expect("preview rows");
  assert_eq!(preview.len(), 3);
  assert!(
    preview
      .windows(2)
      .all(|pair| pair[0]["scheduled_at_utc"].as_str() < pair[1]["scheduled_at_utc"].as_str()),
    "compiled CLI preview must return increasing server schedule slots"
  );

  let status = run_cli(&["git-sync", "schedule", &seed.profile_id.to_string(), "--count", "3"]);
  let status = status.as_array().and_then(|rows| rows.first()).expect("schedule row");
  assert_eq!(status["cron_expression"], "0 * * * *");
  assert_eq!(status["cron_timezone"], "UTC");
  assert_eq!(status["misfire_policy"], "RunOnce");
  assert_eq!(status["next_scheduled_at"], next.to_rfc3339());
  assert!(
    status["preview_utc"]
      .as_str()
      .unwrap_or_default()
      .starts_with(&next.to_rfc3339()),
    "profile schedule must begin with its durable next UTC slot: {status:?}"
  );

  let triggered = run_cli_with_dispatch_ack(&pool, seed.profile_id).await;
  assert_eq!(triggered[0]["status"], "Pending");
  let (source, scheduled_for): (String, Option<chrono::DateTime<chrono::Utc>>) =
    sqlx::query_as("SELECT trigger_source, scheduled_for FROM git_sync_runs WHERE profile_id = $1")
      .bind(seed.profile_id)
      .fetch_one(&pool)
      .await
      .expect("manual Cron-profile run");
  assert_eq!(source, "Manual");
  assert!(scheduled_for.is_none());
  let next_after: chrono::DateTime<chrono::Utc> =
    sqlx::query_scalar("SELECT next_due_at FROM scheduling_schedules WHERE id=$1")
      .bind(seed.profile_id)
      .fetch_one(&pool)
      .await
      .expect("Cron cursor after manual CLI run");
  assert_eq!(next_after, next);

  restore_app_config(&pool, "git_sync.enabled", previous_enabled).await;
  restore_app_config(&pool, "git_sync.allowed_directions", previous_directions).await;
  cleanup_seed(&pool, &seed).await;
}

#[tokio::test]
async fn git_sync_cli_repair_bindings_reassigns_aligns_and_detaches_while_preserving_sync_identities_and_baselines() {
  use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

  let pool = setup_pool().await;
  let user_id = Uuid::new_v4();
  let source_ws = Uuid::new_v4();
  let target_ws = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, $3, now())")
    .bind(user_id)
    .bind(format!("git-repair-{user_id}@test.local"))
    .bind("Git repair fixture")
    .execute(&pool)
    .await
    .expect("insert user");
  for (ws, name) in [(source_ws, "LD znuny"), (target_ws, "Znuny-OTV")] {
    sqlx::query(
      "INSERT INTO workspaces (id, owner_user_id, name, public, enable_ai, enable_sharing, enable_url_preview, enable_doc_embedding)
       VALUES ($1, $2, $3, false, true, true, true, true)",
    )
    .bind(ws)
    .bind(user_id)
    .bind(format!("{name}-{ws}"))
    .execute(&pool)
    .await
    .expect("insert workspace");
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Owner', 'Accepted', now())",
    )
    .bind(ws)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert membership");
  }

  let repo_url = format!("https://git.example.test/myoxus/repair-{source_ws}.git");
  let source_profile_id = Uuid::new_v4();
  let target_profile_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', false),
            ($5, $6, $3, $4, 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', false)",
  )
  .bind(source_profile_id)
  .bind(source_ws)
  .bind(user_id)
  .bind(&repo_url)
  .bind(target_profile_id)
  .bind(target_ws)
  .execute(&pool)
  .await
  .expect("insert disabled source & target profiles");

  // Reproduce the exact LD znuny -> Znuny-OTV state:
  // - 2 moved docs now in target_ws with active bindings still on source_profile_id
  // - 1 doc actually in source_ws whose binding.workspace_id drifted (for align-workspace)
  // - 1 moved doc in target_ws for detach --exclude-source-path
  let doc_a = Uuid::new_v4();
  let doc_b = Uuid::new_v4();
  let doc_align = Uuid::new_v4();
  let doc_detach = Uuid::new_v4();
  for (id, ws, ext, title) in [
    (doc_a, target_ws, "znuny-a", "Besonderheiten und Integrationen"),
    (doc_b, target_ws, "znuny-b", "Datenblatt"),
    (doc_align, source_ws, "znuny-align", "Still in LD znuny"),
    (doc_detach, target_ws, "znuny-detach", "Detached doc"),
  ] {
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, $4, $5, $5)",
    )
    .bind(id)
    .bind(ws)
    .bind(ext)
    .bind(title)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert fixture doc");
  }

  let binding_a = Uuid::new_v4();
  let sync_a = Uuid::new_v4();
  let binding_b = Uuid::new_v4();
  let sync_b = Uuid::new_v4();
  let binding_align = Uuid::new_v4();
  let sync_align = Uuid::new_v4();
  let binding_detach = Uuid::new_v4();
  let sync_detach = Uuid::new_v4();
  let baseline_oid = "b".repeat(40);
  let baseline_ts = chrono::Utc::now() - chrono::Duration::hours(2);
  for (bid, doc_id, sync_id, path, hash) in [
    (binding_a, doc_a, sync_a, "content/znuny-otv/besonderheiten.md", "sha-a"),
    (binding_b, doc_b, sync_b, "content/znuny-otv/datenblatt.md", "sha-b"),
    (
      binding_align,
      doc_align,
      sync_align,
      "content/local-drifted.md",
      "sha-align",
    ),
    (
      binding_detach,
      doc_detach,
      sync_detach,
      "content/znuny-otv/detached.md",
      "sha-detach",
    ),
  ] {
    sqlx::query(
      "INSERT INTO git_sync_document_bindings
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid, content_hash, structure_hash,
          tombstone, baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at)
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'struct-1', false, $8, $7, $9, $9)",
    )
    .bind(bid)
    .bind(source_profile_id)
    .bind(target_ws)
    .bind(doc_id)
    .bind(sync_id)
    .bind(path)
    .bind(&baseline_oid)
    .bind(hash)
    .bind(baseline_ts)
    .execute(&pool)
    .await
    .expect("insert drifted binding");
  }

  let store = SqlxGitSyncStore::new(pool.clone());
  let source_profile = store.get_profile(source_profile_id).await.unwrap();
  assert!(
    store
      .assert_bound_documents_in_workspace(&source_profile)
      .await
      .is_err(),
    "scope preflight must fail before repair"
  );

  // 1. Dry-run preview reports all 4 mismatched bindings and candidate target profile.
  let source_str = source_profile_id.to_string();
  let target_str = target_profile_id.to_string();
  let preview = run_cli(&["git-sync", "repair-bindings", &source_str]);
  assert_eq!(preview["status"], "dry_run");
  assert_eq!(
    preview["preview"]["mismatchedDocumentBindings"]
      .as_array()
      .unwrap()
      .len(),
    4
  );
  assert_eq!(
    preview["preview"]["candidateTargetProfiles"][0]["profileId"],
    target_str
  );
  let updated_at = preview["preview"]["profileUpdatedAt"]
    .as_str()
    .expect("profileUpdatedAt")
    .to_string();

  // 2. Stale timestamp MUST fail closed.
  let stale = cli_output(&[
    "git-sync",
    "repair-bindings",
    &source_str,
    "--mode",
    "reassign",
    "--target-profile",
    &target_str,
    "--expected-profile-updated-at",
    "2020-01-01T00:00:00Z",
    "--exclude-source-path",
    "--apply",
  ]);
  assert!(!stale.status.success());
  let stale_stderr = String::from_utf8_lossy(&stale.stderr);
  assert!(
    stale_stderr.contains("MIX_GIT_SYNC_REPAIR_STALE"),
    "expected MIX_GIT_SYNC_REPAIR_STALE in stderr, got: {stale_stderr}"
  );

  // 3. Reassigning overlapping paths without --exclude-source-path MUST fail closed.
  let no_fence = cli_output(&[
    "git-sync",
    "repair-bindings",
    &source_str,
    "--mode",
    "reassign",
    "--target-profile",
    &target_str,
    "--binding-id",
    &binding_a.to_string(),
    "--expected-profile-updated-at",
    &updated_at,
    "--apply",
  ]);
  assert!(!no_fence.status.success());
  let no_fence_stderr = String::from_utf8_lossy(&no_fence.stderr);
  assert!(
    no_fence_stderr.contains("--exclude-source-path"),
    "expected --exclude-source-path in stderr, got: {no_fence_stderr}"
  );

  // 4. Reassign bindings A and B with --exclude-source-path preserving sync_id & baselines.
  let reassigned = run_cli(&[
    "git-sync",
    "repair-bindings",
    &source_str,
    "--mode",
    "reassign",
    "--target-profile",
    &target_str,
    "--binding-id",
    &binding_a.to_string(),
    "--binding-id",
    &binding_b.to_string(),
    "--expected-profile-updated-at",
    &updated_at,
    "--exclude-source-path",
    "--apply",
  ]);
  assert_eq!(reassigned["status"], "applied");
  assert_eq!(reassigned["report"]["repairedBindings"].as_array().unwrap().len(), 2);
  assert_eq!(reassigned["report"]["excludedSourcePaths"].as_array().unwrap().len(), 2);
  assert_eq!(reassigned["report"]["preservedSyncIdentitiesAndBaselines"], true);

  type ReassignedBindingRow = (
    Uuid,
    Uuid,
    Uuid,
    Option<String>,
    Option<String>,
    Option<String>,
    Option<String>,
  );
  for (bid, expected_sync, expected_hash) in [(binding_a, sync_a, "sha-a"), (binding_b, sync_b, "sha-b")] {
    let row: ReassignedBindingRow = sqlx::query_as(
      "SELECT profile_id, workspace_id, sync_id, content_hash, structure_hash, baseline_content_hash, baseline_commit_oid
       FROM git_sync_document_bindings WHERE id = $1",
    )
    .bind(bid)
    .fetch_one(&pool)
    .await
    .expect("verify reassigned binding");
    assert_eq!(row.0, target_profile_id);
    assert_eq!(row.1, target_ws);
    assert_eq!(row.2, expected_sync, "sync_id must be preserved");
    assert_eq!(row.3.as_deref(), Some(expected_hash));
    assert_eq!(row.4.as_deref(), Some("struct-1"));
    assert_eq!(
      row.5.as_deref(),
      Some(expected_hash),
      "baseline_content_hash must be preserved"
    );
    assert_eq!(
      row.6.as_deref(),
      Some(baseline_oid.as_str()),
      "baseline_commit_oid must be preserved"
    );
  }

  // 5. Align binding_align whose doc actually belongs to source_ws.
  let preview_2 = run_cli(&["git-sync", "repair-bindings", &source_str]);
  let updated_at_2 = preview_2["preview"]["profileUpdatedAt"].as_str().unwrap().to_string();
  let aligned = run_cli(&[
    "git-sync",
    "repair-bindings",
    &source_str,
    "--mode",
    "align-workspace",
    "--binding-id",
    &binding_align.to_string(),
    "--expected-profile-updated-at",
    &updated_at_2,
    "--apply",
  ]);
  assert_eq!(aligned["status"], "applied");
  let aligned_row: (Uuid, Uuid, bool, Option<String>) = sqlx::query_as(
    "SELECT workspace_id, sync_id, tombstone, baseline_commit_oid FROM git_sync_document_bindings WHERE id = $1",
  )
  .bind(binding_align)
  .fetch_one(&pool)
  .await
  .unwrap();
  assert_eq!(aligned_row.0, source_ws);
  assert_eq!(aligned_row.1, sync_align);
  assert!(!aligned_row.2);
  assert_eq!(aligned_row.3.as_deref(), Some(baseline_oid.as_str()));

  // 6. Detach binding_detach with --exclude-source-path, preserving sync_id & baseline.
  let preview_3 = run_cli(&["git-sync", "repair-bindings", &source_str]);
  let updated_at_3 = preview_3["preview"]["profileUpdatedAt"].as_str().unwrap().to_string();
  let detached = run_cli(&[
    "git-sync",
    "repair-bindings",
    &source_str,
    "--mode",
    "detach",
    "--binding-id",
    &binding_detach.to_string(),
    "--expected-profile-updated-at",
    &updated_at_3,
    "--exclude-source-path",
    "--apply",
  ]);
  assert_eq!(detached["status"], "applied");
  assert_eq!(detached["report"]["remainingMismatchedDocumentBindings"], 0);
  let detached_row: (Uuid, Uuid, bool, Option<String>) = sqlx::query_as(
    "SELECT workspace_id, sync_id, tombstone, baseline_commit_oid FROM git_sync_document_bindings WHERE id = $1",
  )
  .bind(binding_detach)
  .fetch_one(&pool)
  .await
  .unwrap();
  assert_eq!(detached_row.0, source_ws);
  assert_eq!(detached_row.1, sync_detach);
  assert!(detached_row.2);
  assert_eq!(detached_row.3.as_deref(), Some(baseline_oid.as_str()));

  // 7. Both profiles now pass assert_bound_documents_in_workspace and source has 3 file-level exclusions!
  let source_after = store.get_profile(source_profile_id).await.unwrap();
  let target_after = store.get_profile(target_profile_id).await.unwrap();
  store
    .assert_bound_documents_in_workspace(&source_after)
    .await
    .expect("source profile scope preflight passes after repair");
  store
    .assert_bound_documents_in_workspace(&target_after)
    .await
    .expect("target profile scope preflight passes after repair");
  let exclusions = store.scope_exclusions(source_profile_id).await.unwrap();
  assert_eq!(exclusions.len(), 3);
  assert!(exclusions.iter().all(|fence| !fence.is_directory));

  sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
    .bind([source_ws, target_ws])
    .execute(&pool)
    .await
    .expect("cleanup workspaces");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("cleanup user");
}

#[tokio::test]
async fn dko08_cli_cutover_excluded_bindings_and_export_docs_content_only() {
  use myoxus_application::markdown::markdown_to_yjs;
  use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

  let pool = setup_pool().await;
  let user_id = Uuid::new_v4();
  let outbound_ws = Uuid::new_v4();
  let pull_ws = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, $3, now())")
    .bind(user_id)
    .bind(format!("git-cutover-{user_id}@test.local"))
    .bind("Git cutover fixture")
    .execute(&pool)
    .await
    .expect("insert user");
  for (ws, name) in [(outbound_ws, "Cutover-Out"), (pull_ws, "Cutover-Pull")] {
    sqlx::query(
      "INSERT INTO workspaces (id, owner_user_id, name, public, enable_ai, enable_sharing, enable_url_preview, enable_doc_embedding)
       VALUES ($1, $2, $3, false, true, true, true, true)",
    )
    .bind(ws)
    .bind(user_id)
    .bind(format!("{name}-{ws}"))
    .execute(&pool)
    .await
    .expect("insert workspace");
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Owner', 'Accepted', now())",
    )
    .bind(ws)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert membership");
    // Root workspace doc for Organizer snapshot during export-docs.
    let root_payload = yjs::create_initial_workspace_doc(name);
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, is_workspace_root, doc_kind, created_by, updated_by)
       VALUES ($1, $1, $2, $3, true, 'system', $4, $4)",
    )
    .bind(ws)
    .bind(ws.to_string())
    .bind(name)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert root doc");
    sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
       VALUES ($1, $1, $2, 1, now())",
    )
    .bind(ws)
    .bind(root_payload)
    .execute(&pool)
    .await
    .expect("insert root snapshot");
  }

  let outbound_profile_id = Uuid::new_v4();
  let pull_profile_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', false),
            ($5, $6, $3, $7, 'main', 'content/', 'GitToMyoxus', 'Manual', 'HttpsToken', false)",
  )
  .bind(outbound_profile_id)
  .bind(outbound_ws)
  .bind(user_id)
  .bind(format!("https://git.example.test/myoxus/cutover-out-{outbound_ws}.git"))
  .bind(pull_profile_id)
  .bind(pull_ws)
  .bind(format!("https://git.example.test/myoxus/cutover-pull-{pull_ws}.git"))
  .execute(&pool)
  .await
  .expect("insert profiles");

  let content_doc = Uuid::new_v4();
  let tmpl_doc = Uuid::new_v4();
  let guide_doc = Uuid::new_v4();
  let overview_doc = Uuid::new_v4();
  let row_doc = Uuid::new_v4();
  let pull_tmpl_doc = Uuid::new_v4();
  for (id, ws, ext, title, kind, body) in [
    (
      content_doc,
      outbound_ws,
      "co-content",
      "Ordinary Page",
      "content",
      "Content body",
    ),
    (
      tmpl_doc,
      outbound_ws,
      "co-tmpl",
      "Template Page",
      "template",
      "Template body",
    ),
    (guide_doc, outbound_ws, "co-guide", "Guide Page", "guide", "Guide body"),
    (
      overview_doc,
      outbound_ws,
      "co-overview",
      "Overview Page",
      "overview",
      "CLI Overview Intro Prose",
    ),
    (row_doc, outbound_ws, "co-row", "Row Page", "database_row", "Row body"),
    (
      pull_tmpl_doc,
      pull_ws,
      "co-pull-tmpl",
      "Pull Template",
      "template",
      "Pull template body",
    ),
  ] {
    let mut tx = pool.begin().await.expect("begin doc seed tx");
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, doc_kind, created_by, updated_by)
       VALUES ($1, $2, $3, $4, $5, $6, $6)",
    )
    .bind(id)
    .bind(ws)
    .bind(ext)
    .bind(title)
    .bind(kind)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .expect("insert doc");
    if kind == "template" {
      sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
        .bind(id)
        .execute(&mut *tx)
        .await
        .expect("insert template state");
    }
    sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
       VALUES ($1, $2, $3, 1, now())",
    )
    .bind(id)
    .bind(ws)
    .bind(markdown_to_yjs(title, body).expect("yjs"))
    .execute(&mut *tx)
    .await
    .expect("insert snapshot");
    tx.commit().await.expect("commit doc seed tx");
  }
  sqlx::query(
    "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id)
     VALUES ($1, NULL, $2)",
  )
  .bind(outbound_ws)
  .bind(overview_doc)
  .execute(&pool)
  .await
  .expect("bind root overview");

  for (profile_id, ws, doc_id, repo_path) in [
    (
      outbound_profile_id,
      outbound_ws,
      content_doc,
      "content/ordinary-page.md",
    ),
    (outbound_profile_id, outbound_ws, tmpl_doc, "content/template-page.md"),
    (
      outbound_profile_id,
      outbound_ws,
      overview_doc,
      "content/overview-page.md",
    ),
    (pull_profile_id, pull_ws, pull_tmpl_doc, "content/pull-template.md"),
  ] {
    sqlx::query(
      "INSERT INTO git_sync_document_bindings
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, tombstone)
       VALUES ($1, $2, $3, $4, $5, $6, false)",
    )
    .bind(Uuid::new_v4())
    .bind(profile_id)
    .bind(ws)
    .bind(doc_id)
    .bind(Uuid::new_v4())
    .bind(repo_path)
    .execute(&pool)
    .await
    .expect("seed binding");
  }

  let out_str = outbound_profile_id.to_string();
  let pull_str = pull_profile_id.to_string();

  // 1. Outbound preview lists the 2 excluded bindings with delete_in_git_on_sync.
  let out_preview = run_cli(&["git-sync", "cutover-excluded-bindings", &out_str]);
  assert_eq!(out_preview["status"], "dry_run");
  assert_eq!(out_preview["preview"]["excludedBindings"].as_array().unwrap().len(), 2);
  assert_eq!(
    out_preview["preview"]["excludedBindings"][0]["plannedAction"],
    "delete_in_git_on_sync"
  );
  // 2. --apply without revision fence is rejected.
  let missing_rev_stderr = run_cli_failure(&["git-sync", "cutover-excluded-bindings", &out_str, "--apply"]);
  assert!(
    missing_rev_stderr.contains("MIX_GIT_SYNC_CUTOVER_REVISION_REQUIRED"),
    "stderr={missing_rev_stderr}"
  );
  // 3. Outbound --apply arms force_full_projection while keeping bindings active for DeleteInGit.
  let out_ts = out_preview["preview"]["profileUpdatedAt"].as_str().unwrap().to_string();
  let out_applied = run_cli(&[
    "git-sync",
    "cutover-excluded-bindings",
    &out_str,
    "--expected-profile-updated-at",
    &out_ts,
    "--apply",
  ]);
  assert_eq!(out_applied["status"], "applied");
  assert_eq!(out_applied["report"]["forceFullProjectionArmed"], true);
  assert_eq!(out_applied["report"]["remainingExcludedBindings"], 2);

  // 4. Pull-only preview + --apply detaches and inserts file-level scope exclusion.
  let pull_preview = run_cli(&["git-sync", "cutover-excluded-bindings", &pull_str]);
  assert_eq!(pull_preview["preview"]["excludedBindings"].as_array().unwrap().len(), 1);
  assert_eq!(
    pull_preview["preview"]["excludedBindings"][0]["plannedAction"],
    "detach_and_exclude"
  );
  let pull_ts = pull_preview["preview"]["profileUpdatedAt"]
    .as_str()
    .unwrap()
    .to_string();
  let pull_applied = run_cli(&[
    "git-sync",
    "cutover-excluded-bindings",
    &pull_str,
    "--expected-profile-updated-at",
    &pull_ts,
    "--apply",
  ]);
  assert_eq!(pull_applied["status"], "applied");
  assert_eq!(pull_applied["report"]["remainingExcludedBindings"], 0);
  assert_eq!(
    pull_applied["report"]["excludedPaths"],
    serde_json::json!(["content/pull-template.md"])
  );
  let store = SqlxGitSyncStore::new(pool.clone());
  let exclusions = store.scope_exclusions(pull_profile_id).await.expect("exclusions");
  assert_eq!(exclusions.len(), 1);
  assert_eq!(exclusions[0].repo_path.as_str(), "content/pull-template.md");
  let pull_preview_after = run_cli(&["git-sync", "cutover-excluded-bindings", &pull_str]);
  assert_eq!(
    pull_preview_after["preview"]["excludedBindings"]
      .as_array()
      .unwrap()
      .len(),
    0
  );

  // 5. CLI export-docs exports ONLY doc_kind='content' as standalone files while README retains overview intro.
  let export_dir = tempfile::tempdir().expect("export tempdir");
  let outbound_ws_str = outbound_ws.to_string();
  let export_out = cli_output(&[
    "export-docs",
    "--workspace",
    &outbound_ws_str,
    "--output",
    export_dir.path().to_str().unwrap(),
  ]);
  assert_success(&export_out);
  assert!(export_dir.path().join("content/ordinary-page.md").exists());
  for excluded in [
    "content/template-page.md",
    "content/guide-page.md",
    "content/overview-page.md",
    "content/row-page.md",
  ] {
    assert!(
      !export_dir.path().join(excluded).exists(),
      "export-docs must not materialize excluded doc {excluded}"
    );
  }
  let readme = std::fs::read_to_string(export_dir.path().join("content/README.md")).expect("read README.md");
  assert!(
    readme.contains("CLI Overview Intro Prose"),
    "README must retain intro: {readme}"
  );
  assert!(
    readme.contains("Ordinary Page"),
    "README must list content doc: {readme}"
  );
  for excluded_title in ["Template Page", "Guide Page", "Overview Page", "Row Page"] {
    assert!(
      !readme.contains(excluded_title),
      "README table must exclude `{excluded_title}`: {readme}"
    );
  }

  sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
    .bind([outbound_ws, pull_ws])
    .execute(&pool)
    .await
    .expect("cleanup workspaces");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("cleanup user");
}

#[tokio::test]
async fn inv_cli_gitsync_preserves_non_markdown_bindings_and_supports_file_handling_flags() {
  use sha2::{Digest, Sha256};

  let pool = setup_pool().await;
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let (bare, work, remote_url) = init_reconciliation_remote();
  let _keep_bare = bare;

  sqlx::query("INSERT INTO users (id, email, name, email_verified_at) VALUES ($1, $2, 'CLI Formats', now())")
    .bind(user_id)
    .bind(format!("cli-formats-{user_id}@test.local"))
    .execute(&pool)
    .await
    .expect("insert user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'CLI Formats', false)")
    .bind(workspace_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert workspace");

  let ws_str = workspace_id.to_string();
  let user_str = user_id.to_string();

  // Seed initial commit on remote.
  std::fs::create_dir_all(work.path().join("content")).expect("create content dir");
  std::fs::write(work.path().join("README.txt"), "seed\n").expect("seed file");
  git(work.path(), &["add", "."]);
  git(work.path(), &["commit", "-m", "init"]);
  git(work.path(), &["push", "-u", "origin", "main"]);

  let token_file = tempfile::NamedTempFile::new().expect("token file");
  std::fs::write(token_file.path(), r#"{"token":"dummy-token"}"#).expect("write token");
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(token_file.path(), std::fs::Permissions::from_mode(0o600)).expect("chmod 0600");
  }

  // 1. CLI `create` / `update` validate `--office-sync-mode` and `--standalone-file-mode`
  // flags and enforce `git_sync.allow_workspace_file_handling_override = false` before probing.
  let bad_mode_err = run_cli_failure(&[
    "git-sync",
    "create",
    "--workspace",
    &ws_str,
    "--owner",
    &user_str,
    "--repo-url",
    "https://127.0.0.1:1/acme/repo.git",
    "--branch",
    "main",
    "--auth-method",
    "HttpsToken",
    "--credential-file",
    token_file.path().to_str().unwrap(),
    "--office-sync-mode",
    "bogus_mode",
  ]);
  assert!(
    bad_mode_err.to_lowercase().contains("office") || bad_mode_err.to_lowercase().contains("invalid"),
    "invalid --office-sync-mode must fail cleanly: {bad_mode_err}"
  );

  sqlx::query(
    "INSERT INTO app_configs (id, value) VALUES ('git_sync.allow_workspace_file_handling_override', 'false'::jsonb)
     ON CONFLICT (id) DO UPDATE SET value = EXCLUDED.value, updated_at = now()",
  )
  .execute(&pool)
  .await
  .expect("lock overrides");

  let create_locked_err = run_cli_failure(&[
    "git-sync",
    "create",
    "--workspace",
    &ws_str,
    "--owner",
    &user_str,
    "--repo-url",
    "https://127.0.0.1:1/acme/repo.git",
    "--branch",
    "main",
    "--auth-method",
    "HttpsToken",
    "--credential-file",
    token_file.path().to_str().unwrap(),
    "--office-sync-mode",
    "convert_all",
    "--standalone-file-mode",
    "documents_only",
  ]);
  assert!(
    create_locked_err.contains("overrides are disabled by administrator policy"),
    "locked create with non-inherit override must fail at policy check: {create_locked_err}"
  );

  // `create` with `--office-sync-mode inherit --standalone-file-mode inherit` passes
  // file-handling policy and proceeds to remote probe (failing only on unreachable 127.0.0.1:1).
  let create_inherit_err = run_cli_failure(&[
    "git-sync",
    "create",
    "--workspace",
    &ws_str,
    "--owner",
    &user_str,
    "--repo-url",
    "https://127.0.0.1:1/acme/repo.git",
    "--branch",
    "main",
    "--auth-method",
    "HttpsToken",
    "--credential-file",
    token_file.path().to_str().unwrap(),
    "--office-sync-mode",
    "inherit",
    "--standalone-file-mode",
    "inherit",
  ]);
  assert!(
    !create_inherit_err.contains("overrides are disabled by administrator policy"),
    "create with `inherit` must pass override lock check: {create_inherit_err}"
  );

  // Seed a disabled local-remote profile for `update` lock verification, `reconcile`, and `bootstrap`.
  let profile_id = Uuid::new_v4();
  let profile_str = profile_id.to_string();
  sqlx::query(
    "INSERT INTO git_sync_profiles
       (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction,
        trigger_mode, auth_method, enabled, office_sync_mode, standalone_file_mode)
     VALUES ($1, $2, $3, $4, 'main', 'content/', 'Bidirectional',
             'Manual', 'HttpsToken', false, NULL, 'raw_files')",
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(user_id)
  .bind(&remote_url)
  .execute(&pool)
  .await
  .expect("insert disabled profile");
  let credential_id = Uuid::new_v4();
  let encrypted_cred = myoxus_infrastructure::crypto::encrypt(TEST_CRYPTO_PRIVATE_KEY, br#"{"token":"local-fixture"}"#)
    .expect("encrypt fixture credential");
  sqlx::query(
    "INSERT INTO git_sync_credentials (id, profile_id, auth_method, label, encrypted_data)
     VALUES ($1, $2, 'HttpsToken', 'CLI fixture', $3)",
  )
  .bind(credential_id)
  .bind(profile_id)
  .bind(encrypted_cred)
  .execute(&pool)
  .await
  .expect("insert credential");
  sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
    .bind(profile_id)
    .bind(credential_id)
    .execute(&pool)
    .await
    .expect("attach credential");

  let update_locked_err = run_cli_failure(&[
    "git-sync",
    "update",
    &profile_str,
    "--office-sync-mode",
    "attachment_page",
  ]);
  assert!(
    update_locked_err.contains("overrides are disabled by administrator policy"),
    "locked update with non-inherit override must fail at policy check: {update_locked_err}"
  );
  sqlx::query("DELETE FROM app_configs WHERE id = 'git_sync.allow_workspace_file_handling_override'")
    .execute(&pool)
    .await
    .expect("unlock overrides");

  // 3. Seed active `docx`, `pptx`, and `binary_document` (`.pdf`) bindings + matching
  // remote tree & manifest, then verify CLI `reconcile` AND `bootstrap` preserve them!
  let docx_doc_id = Uuid::new_v4();
  let pptx_doc_id = Uuid::new_v4();
  let pdf_doc_id = Uuid::new_v4();
  let docx_sync_id = Uuid::new_v4();
  let pptx_sync_id = Uuid::new_v4();
  let pdf_sync_id = Uuid::new_v4();

  let docx_yjs = yjs::markdown_to_yjs("Spec Doc", "Spec body text").expect("docx yjs");
  let pptx_yjs = {
    let mut builder = yjs::edgeless::EdgelessDocumentBuilder::new("Deck Doc");
    let frame_id = builder.add_frame(yjs::edgeless::EdgelessFrameSpec {
      id: None,
      title: "Slide 1".to_string(),
      bound: yjs::edgeless::EdgelessBound::new(0.0, 0.0, 960.0, 540.0),
      background: "#ffffff".to_string(),
      notes: None,
      hidden: false,
      slide_layout: None,
      transition: None,
      locked_by_self: false,
      deck_role: None,
      morph_key: None,
    });
    builder.add_edgeless_text(
      Some(&frame_id),
      yjs::edgeless::EdgelessTextSpec {
        id: None,
        bound: yjs::edgeless::EdgelessBound::new(40.0, 40.0, 600.0, 100.0),
        blocks: vec![yjs::edgeless::EdgelessRichBlock::Paragraph {
          kind: "text".to_string(),
          segments: vec![yjs::YjsTextSegment::plain("CLI Slide")],
          text_align: None,
        }],
        ..yjs::edgeless::EdgelessTextSpec::default()
      },
    );
    builder.encode_update_v1()
  };

  let pdf_bytes = b"%PDF-1.4\n1 0 obj << /Type /Catalog >> endobj\n%%EOF\n".to_vec();
  let pdf_hash = hex::encode(Sha256::digest(&pdf_bytes));
  let pdf_blob_key = format!("git-sync/{profile_id}/objects/{pdf_hash}");
  let pdf_yjs = yjs::attachment_page::build_attachment_page_yjs(
    "Manual",
    &yjs::attachment_page::AttachmentBlockSpec {
      source_id: &pdf_blob_key,
      name: "manual.pdf",
      mime: "application/pdf",
      size: pdf_bytes.len() as i64,
      embed: true,
      style: Some("pdf"),
    },
  );

  // Materialize matching valid `.docx` and `.pptx` bytes via application codecs.
  let docx_bytes = {
    let captured =
      myoxus_application::docx::capture_export_source_from_payload(workspace_id, docx_doc_id, "Spec Doc", &docx_yjs)
        .expect("capture docx");
    let blob_store = myoxus_infrastructure::blob::SqlxBlobStore::new(pool.clone());
    let storage = myoxus_application::ports::NullBlobStorage;
    let resolved = myoxus_application::docx::resolve_export_assets_with_ports(
      captured,
      &blob_store,
      &storage,
      true,
      myoxus_application::docx::ExportReferencePresentation::default(),
    )
    .await
    .expect("resolve docx assets");
    let fonts = myoxus_application::docx::ExportFonts {
      assets: Vec::new(),
      body: "Inter".to_string(),
      heading: "Inter".to_string(),
      mono: "JetBrains Mono".to_string(),
      visuals: None,
      typography: std::collections::BTreeMap::new(),
      table_fill: None,
      table_ink: None,
      table_rule: None,
      colors: std::collections::BTreeMap::new(),
    };
    myoxus_application::docx::encode_export(resolved, fonts)
      .expect("encode docx")
      .bytes
  };
  let pptx_bytes = {
    let deck = yjs::edgeless::read_edgeless_deck(&pptx_yjs).expect("read deck");
    let captured = myoxus_application::pptx::CapturedPptx {
      title: "Deck Doc".to_string(),
      deck,
    };
    myoxus_application::pptx::encode_export_with_fonts_and_limits(
      &captured,
      &std::collections::BTreeMap::new(),
      &myoxus_application::pptx::PptxExportFonts::default(),
      &[],
      None,
      None,
    )
    .expect("encode pptx")
    .bytes
  };

  let docx_hash = hex::encode(Sha256::digest(&docx_bytes));
  let pptx_hash = hex::encode(Sha256::digest(&pptx_bytes));
  let docx_ml_hash = myoxus_application::git_sync::format_codec::canonical_doc_ir_hash(
    &docx_yjs,
    "Spec Doc",
    &std::collections::BTreeMap::new(),
  )
  .expect("docx ml hash");
  let pptx_ml_hash = myoxus_application::git_sync::format_codec::canonical_edgeless_deck_hash(
    &pptx_yjs,
    &std::collections::BTreeMap::new(),
  )
  .expect("pptx ml hash");

  for (doc_id, title, payload) in [
    (docx_doc_id, "Spec Doc", &docx_yjs),
    (pptx_doc_id, "Deck Doc", &pptx_yjs),
    (pdf_doc_id, "Manual", &pdf_yjs),
  ] {
    sqlx::query("INSERT INTO docs (id, external_id, workspace_id, title) VALUES ($1, $2, $3, $4)")
      .bind(doc_id)
      .bind(doc_id.to_string())
      .bind(workspace_id)
      .bind(title)
      .execute(&pool)
      .await
      .expect("insert doc");
    sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
       VALUES ($1, $2, $3, 1, now())",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(payload)
    .execute(&pool)
    .await
    .expect("insert snapshot");
  }

  // Persist PDF blob to the configured CLI local blob storage + `blobs` table.
  let blob_storage_dir = tempfile::tempdir().expect("blob storage dir");
  let storage_rel = myoxus_application::ports::blob::BlobKey::parse(&pdf_blob_key)
    .expect("parse blob key")
    .storage_key(workspace_id);
  let blob_disk_path = blob_storage_dir.path().join(&storage_rel);
  std::fs::create_dir_all(blob_disk_path.parent().unwrap()).expect("create blob parent");
  std::fs::write(&blob_disk_path, &pdf_bytes).expect("write pdf blob to local storage");
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, mime, size, checksum, status)
     VALUES ($1, $2, 'application/pdf', $3, $4, 'completed')",
  )
  .bind(workspace_id)
  .bind(&pdf_blob_key)
  .bind(pdf_bytes.len() as i64)
  .bind(&pdf_hash)
  .execute(&pool)
  .await
  .expect("insert pdf blob row");

  // Write remote files + manifest and push.
  std::fs::write(work.path().join("content/spec-doc.docx"), &docx_bytes).expect("write remote docx");
  std::fs::write(work.path().join("content/deck-doc.pptx"), &pptx_bytes).expect("write remote pptx");
  std::fs::write(work.path().join("content/manual.pdf"), &pdf_bytes).expect("write remote pdf");
  std::fs::create_dir_all(work.path().join(".myoxus")).expect("create .myoxus");
  let manifest = GitSyncManifest::new(
    workspace_id,
    "cli-non-md-rev".to_string(),
    Vec::new(),
    vec![
      GitSyncManifestDocument {
        doc_id: docx_doc_id,
        organizer_entry_id: None,
        organizer_folder_ids: Vec::new(),
        repo_path: "content/spec-doc.docx".to_string(),
        title: "Spec Doc".to_string(),
        content_hash: docx_hash.clone(),
        source_format: Some(myoxus_domain::git_sync::GitSyncSourceFormat::Docx),
      },
      GitSyncManifestDocument {
        doc_id: pptx_doc_id,
        organizer_entry_id: None,
        organizer_folder_ids: Vec::new(),
        repo_path: "content/deck-doc.pptx".to_string(),
        title: "Deck Doc".to_string(),
        content_hash: pptx_hash.clone(),
        source_format: Some(myoxus_domain::git_sync::GitSyncSourceFormat::Pptx),
      },
      GitSyncManifestDocument {
        doc_id: pdf_doc_id,
        organizer_entry_id: None,
        organizer_folder_ids: Vec::new(),
        repo_path: "content/manual.pdf".to_string(),
        title: "Manual".to_string(),
        content_hash: pdf_hash.clone(),
        source_format: Some(myoxus_domain::git_sync::GitSyncSourceFormat::BinaryDocument),
      },
    ],
  );
  std::fs::write(
    work.path().join(".myoxus/git-sync-manifest.json"),
    manifest.to_json().expect("manifest json"),
  )
  .expect("write manifest");
  git(work.path(), &["add", "."]);
  git(work.path(), &["commit", "-m", "add non-markdown docs"]);
  git(work.path(), &["push", "origin", "main"]);
  let remote_oid = git(work.path(), &["rev-parse", "HEAD"]);

  // Seed matching active DB bindings (with stale commit OID so reconcile performs an update).
  for (doc_id, sync_id, repo_path, fmt, blob_key, git_hash, ml_hash) in [
    (
      docx_doc_id,
      docx_sync_id,
      "content/spec-doc.docx",
      "docx",
      None,
      &docx_hash,
      &docx_ml_hash,
    ),
    (
      pptx_doc_id,
      pptx_sync_id,
      "content/deck-doc.pptx",
      "pptx",
      None,
      &pptx_hash,
      &pptx_ml_hash,
    ),
    (
      pdf_doc_id,
      pdf_sync_id,
      "content/manual.pdf",
      "binary_document",
      Some(pdf_blob_key.as_str()),
      &pdf_hash,
      &pdf_hash,
    ),
  ] {
    sqlx::query(
      "INSERT INTO git_sync_document_bindings
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, last_commit_oid,
          content_hash, baseline_content_hash, baseline_commit_oid,
          baseline_myoxus_updated_at, baseline_captured_at,
          baseline_repo_path, baseline_myoxus_path, source_format, source_blob_key, tombstone)
       VALUES ($1, $2, $3, $4, $5, $6, 'stale-oid', $7, $8, 'stale-oid', now(), now(), $6, $6, $9, $10, false)",
    )
    .bind(Uuid::new_v4())
    .bind(profile_id)
    .bind(workspace_id)
    .bind(doc_id)
    .bind(sync_id)
    .bind(repo_path)
    .bind(git_hash)
    .bind(ml_hash)
    .bind(fmt)
    .bind(blob_key)
    .execute(&pool)
    .await
    .expect("seed non-markdown doc binding");
  }

  // 3a. CLI `reconcile --apply` verifies raw SHA-256 of non-Markdown manifest docs
  // and preserves `source_format`, `source_blob_key`, and asymmetric `M_L` baselines.
  let reconcile_report = run_cli(&[
    "git-sync",
    "reconcile",
    &profile_str,
    "--apply",
    "--expected-remote-oid",
    &remote_oid,
  ]);
  assert_eq!(reconcile_report["manifestDocuments"], 3);
  assert_eq!(
    reconcile_report["unresolvedRemoteDocuments"].as_array().unwrap().len(),
    0
  );

  let after_reconcile: Vec<(String, String, Option<String>, Option<String>)> = sqlx::query_as(
    "SELECT repo_path, source_format, source_blob_key, baseline_content_hash
     FROM git_sync_document_bindings
     WHERE profile_id = $1 AND tombstone = false
     ORDER BY repo_path",
  )
  .bind(profile_id)
  .fetch_all(&pool)
  .await
  .expect("bindings after reconcile");
  assert_eq!(after_reconcile.len(), 3);
  assert_eq!(after_reconcile[0].0, "content/deck-doc.pptx");
  assert_eq!(after_reconcile[0].1, "pptx");
  assert_eq!(after_reconcile[0].3.as_deref(), Some(pptx_ml_hash.as_str()));
  assert_eq!(after_reconcile[1].0, "content/manual.pdf");
  assert_eq!(after_reconcile[1].1, "binary_document");
  assert_eq!(after_reconcile[1].2.as_deref(), Some(pdf_blob_key.as_str()));
  assert_eq!(after_reconcile[2].0, "content/spec-doc.docx");
  assert_eq!(after_reconcile[2].1, "docx");
  assert_eq!(after_reconcile[2].3.as_deref(), Some(docx_ml_hash.as_str()));

  // 3b. CLI `bootstrap --apply` preserves `.docx`, `.pptx`, `.pdf` bindings without
  // UnknownManagedContent or `.md` clobbering and converges to exact no-op.
  let bootstrap_out = cli_command(&[
    "git-sync",
    "bootstrap",
    &profile_str,
    "--apply",
    "--expected-remote-oid",
    &remote_oid,
  ])
  .env("MYOXUS__STORAGE__ROOT", blob_storage_dir.path())
  .output()
  .expect("run bootstrap cli");
  assert_success(&bootstrap_out);
  let bootstrap_json: serde_json::Value = serde_json::from_slice(&bootstrap_out.stdout).expect("parse bootstrap json");
  assert_eq!(bootstrap_json["report"]["noOp"], true);
  assert_eq!(bootstrap_json["report"]["documents"], 3);

  let after_bootstrap: Vec<(String, String, Option<String>)> = sqlx::query_as(
    "SELECT repo_path, source_format, source_blob_key
     FROM git_sync_document_bindings
     WHERE profile_id = $1 AND tombstone = false
     ORDER BY repo_path",
  )
  .bind(profile_id)
  .fetch_all(&pool)
  .await
  .expect("bindings after bootstrap");
  assert_eq!(
    after_bootstrap,
    vec![
      ("content/deck-doc.pptx".to_string(), "pptx".to_string(), None),
      (
        "content/manual.pdf".to_string(),
        "binary_document".to_string(),
        Some(pdf_blob_key),
      ),
      ("content/spec-doc.docx".to_string(), "docx".to_string(), None),
    ]
  );

  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("cleanup user");
}

#[tokio::test]
async fn git_sync_cli_profiles_status_and_conflicts_expose_full_parity() {
  let pool = setup_pool().await;
  let seeded = seed_git_sync_surface(&pool, "gsh06-parity").await;
  let storage_root = tempfile::TempDir::new().expect("temp storage root");

  let prev_office = set_app_config(
    &pool,
    "git_sync.default_office_sync_mode",
    serde_json::json!("convert_all"),
  )
  .await;
  let prev_standalone = set_app_config(
    &pool,
    "git_sync.default_standalone_file_mode",
    serde_json::json!("documents_only"),
  )
  .await;
  let prev_allow_override = set_app_config(
    &pool,
    "git_sync.allow_workspace_file_handling_override",
    serde_json::json!(true),
  )
  .await;

  let pool_task = pool.clone();
  let seeded_ws = seeded.workspace_id;
  let seeded_profile = seeded.profile_id;
  let seeded_user = seeded.user_id;
  let storage_path = storage_root.path().to_path_buf();

  let outcome = tokio::spawn(async move {
    let pool = pool_task;
    // 1. Invalid `--workspace` UUID fails cleanly before querying.
    let bad_ws_err = run_cli_failure(&["git-sync", "profiles", "--workspace", "not-a-uuid"]);
    assert!(
      bad_ws_err.contains("workspace") || bad_ws_err.contains("UUID"),
      "expected workspace UUID error, got: {bad_ws_err}"
    );

    // 2. `git-sync profiles` exposes stored and effective modes in JSON and table output.
    let ws_str = seeded_ws.to_string();
    let profiles_json = run_cli(&["git-sync", "profiles", "--workspace", &ws_str]);
    let row = profiles_json
      .as_array()
      .and_then(|rows| rows.first())
      .expect("profile row in JSON");
    assert_eq!(row["office_sync_mode"], "inherit");
    assert_eq!(row["effective_office_sync_mode"], "convert_all");
    assert_eq!(row["standalone_file_mode"], "inherit");
    assert_eq!(row["effective_standalone_file_mode"], "documents_only");

    let profiles_table = support::cli_command()
      .env("MYOXUS__DATABASE__URL", database_url())
      .env("MYOXUS__CRYPTO__PRIVATE_KEY", TEST_CRYPTO_PRIVATE_KEY)
      .env("MYOXUS__STORAGE__ROOT", &storage_path)
      .args(["git-sync", "profiles", "--workspace", &ws_str])
      .output()
      .expect("run profiles table");
    assert_success(&profiles_table);
    let profiles_text = String::from_utf8_lossy(&profiles_table.stdout);
    assert!(profiles_text.contains("convert_all"), "table: {profiles_text}");
    assert!(profiles_text.contains("documents_only"), "table: {profiles_text}");

    // 2b. Stored workspace override vs locked Admin policy (`allow_workspace_file_handling_override = false`).
    sqlx::query(
      "UPDATE git_sync_profiles
       SET office_sync_mode = 'attachment_page', standalone_file_mode = 'raw_files'
       WHERE id = $1",
    )
    .bind(seeded_profile)
    .execute(&pool)
    .await
    .expect("set workspace overrides on profile");
    let unlocked_profiles = run_cli(&["git-sync", "profiles", "--workspace", &ws_str]);
    let unlocked_row = unlocked_profiles
      .as_array()
      .and_then(|rows| rows.first())
      .expect("unlocked profile row");
    assert_eq!(unlocked_row["office_sync_mode"], "attachment_page");
    assert_eq!(unlocked_row["effective_office_sync_mode"], "attachment_page");
    assert_eq!(unlocked_row["standalone_file_mode"], "raw_files");
    assert_eq!(unlocked_row["effective_standalone_file_mode"], "raw_files");

    let _ = set_app_config(
      &pool,
      "git_sync.allow_workspace_file_handling_override",
      serde_json::json!(false),
    )
    .await;
    let locked_profiles = run_cli(&["git-sync", "profiles", "--workspace", &ws_str]);
    let locked_row = locked_profiles
      .as_array()
      .and_then(|rows| rows.first())
      .expect("locked profile row");
    assert_eq!(locked_row["office_sync_mode"], "attachment_page");
    assert_eq!(
      locked_row["effective_office_sync_mode"], "convert_all",
      "locked Admin policy must override stored office_sync_mode"
    );
    assert_eq!(locked_row["standalone_file_mode"], "raw_files");
    assert_eq!(
      locked_row["effective_standalone_file_mode"], "documents_only",
      "locked Admin policy must override stored standalone_file_mode"
    );
    let _ = set_app_config(
      &pool,
      "git_sync.allow_workspace_file_handling_override",
      serde_json::json!(true),
    )
    .await;

    // 3. `git-sync status` exposes file counters, folders_synced, and scrubbed file_diagnostics.
    let run_id = Uuid::new_v4();
    let diag_json = serde_json::json!([
      {
        "repoPath": "content/bad.exe",
        "kind": "mime_denied",
        "detectedMime": "application/x-msdownload",
        "message": "Blocked by administrator MIME policy"
      }
    ]);
    let run_oid = "c".repeat(40);
    sqlx::query(
      "INSERT INTO git_sync_runs
         (id, profile_id, direction, trigger_source, status, started_at, finished_at,
          commit_before, commit_after, observed_remote_oid, job_id,
          docs_created, docs_updated, docs_deleted, conflicts_found,
          files_pulled, files_pushed, files_deleted, files_denied, files_warned,
          folders_synced, file_diagnostics_json)
       VALUES
         ($1, $2, 'Bidirectional', 'Manual', 'Completed', now() + interval '1 second', now() + interval '2 seconds',
          $3, $3, $3, 'gsh06-status-job',
          1, 2, 0, 1, 3, 4, 1, 1, 2, 5, $4)",
    )
    .bind(run_id)
    .bind(seeded_profile)
    .bind(&run_oid)
    .bind(&diag_json)
    .execute(&pool)
    .await
    .expect("seed status run with file counters and diagnostics");

    let profile_str = seeded_profile.to_string();
    let status_json = run_cli(&["git-sync", "status", &profile_str, "--limit", "1"]);
    let status_row = status_json
      .as_array()
      .and_then(|rows| rows.first())
      .expect("status row");
    assert_eq!(status_row["files_pulled"], 3);
    assert_eq!(status_row["files_pushed"], 4);
    assert_eq!(status_row["files_deleted"], 1);
    assert_eq!(status_row["files_denied"], 1);
    assert_eq!(status_row["files_warned"], 2);
    assert_eq!(status_row["folders_synced"], 5);
    assert_eq!(status_row["file_diagnostics"][0]["repoPath"], "content/bad.exe");
    assert_eq!(status_row["file_diagnostics"][0]["kind"], "mime_denied");

    let status_table = support::cli_command()
      .env("MYOXUS__DATABASE__URL", database_url())
      .env("MYOXUS__CRYPTO__PRIVATE_KEY", TEST_CRYPTO_PRIVATE_KEY)
      .env("MYOXUS__STORAGE__ROOT", &storage_path)
      .args(["git-sync", "status", &profile_str, "--limit", "1"])
      .output()
      .expect("run status table");
    assert_success(&status_table);
    let status_text = String::from_utf8_lossy(&status_table.stdout);
    assert!(status_text.contains("content/bad.exe"), "status table: {status_text}");

    // 4. `git-sync conflicts` exposes source_format, structural paths, allowed_resolutions
    //    (including empty allowed_resolutions on resolved conflicts via --all and binding_id IS NULL fallback).
    let docx_doc_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, doc_kind, created_by, updated_by)
       VALUES ($1, $2, $3, 'Spec', 'content', $4, $4)",
    )
    .bind(docx_doc_id)
    .bind(seeded_ws)
    .bind(format!("ext-{docx_doc_id}"))
    .bind(seeded_user)
    .execute(&pool)
    .await
    .expect("insert docx doc");

    let docx_binding_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_document_bindings
         (id, profile_id, workspace_id, doc_id, sync_id, repo_path, source_format, tombstone)
       VALUES ($1, $2, $3, $4, $5, 'content/Team/Spec.docx', 'docx', false)",
    )
    .bind(docx_binding_id)
    .bind(seeded_profile)
    .bind(seeded_ws)
    .bind(docx_doc_id)
    .bind(Uuid::new_v4())
    .execute(&pool)
    .await
    .expect("insert docx binding");

    let docx_conflict_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_conflicts
         (id, profile_id, binding_id, doc_id, repo_path, conflict_type, resolution,
          myoxus_repo_path, git_repo_path, baseline_repo_path)
       VALUES
         ($1, $2, $3, $4, 'content/Team/Spec.docx', 'RenameVsModify', 'Open',
          'content/MyoxusTeam/Spec.docx', 'content/GitTeam/Spec.docx', 'content/Team/Spec.docx')",
    )
    .bind(docx_conflict_id)
    .bind(seeded_profile)
    .bind(docx_binding_id)
    .bind(docx_doc_id)
    .execute(&pool)
    .await
    .expect("insert docx structural conflict");

    // Unbound (binding_id IS NULL) Open conflict -> falls back to Markdown (`ManualMerge` allowed).
    let unbound_doc_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, doc_kind, created_by, updated_by)
       VALUES ($1, $2, $3, 'Unbound', 'content', $4, $4)",
    )
    .bind(unbound_doc_id)
    .bind(seeded_ws)
    .bind(format!("ext-{unbound_doc_id}"))
    .bind(seeded_user)
    .execute(&pool)
    .await
    .expect("insert unbound doc");
    let unbound_conflict_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_conflicts
         (id, profile_id, binding_id, doc_id, repo_path, conflict_type, resolution)
       VALUES ($1, $2, NULL, $3, 'content/unbound.md', 'BothModified', 'Open')",
    )
    .bind(unbound_conflict_id)
    .bind(seeded_profile)
    .bind(unbound_doc_id)
    .execute(&pool)
    .await
    .expect("insert unbound open conflict");

    // Resolved conflict (`--all`) -> must report empty `allowed_resolutions`.
    let resolved_conflict_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO git_sync_conflicts
         (id, profile_id, binding_id, doc_id, repo_path, conflict_type, resolution, resolved_at)
       VALUES ($1, $2, $3, $4, 'content/Team/Spec.docx', 'BothModified', 'GitWins', now())",
    )
    .bind(resolved_conflict_id)
    .bind(seeded_profile)
    .bind(docx_binding_id)
    .bind(docx_doc_id)
    .execute(&pool)
    .await
    .expect("insert resolved conflict");

    let conflicts_json = run_cli(&["git-sync", "conflicts", &profile_str, "--all"]);
    let conflicts_arr = conflicts_json.as_array().expect("conflicts array");

    let docx_conflict = conflicts_arr
      .iter()
      .find(|item| item["id"] == docx_conflict_id.to_string())
      .expect("docx conflict row");
    assert_eq!(docx_conflict["source_format"], "docx");
    assert_eq!(docx_conflict["myoxus_repo_path"], "content/MyoxusTeam/Spec.docx");
    assert_eq!(docx_conflict["git_repo_path"], "content/GitTeam/Spec.docx");
    assert_eq!(docx_conflict["baseline_repo_path"], "content/Team/Spec.docx");
    let allowed: Vec<&str> = docx_conflict["allowed_resolutions"]
      .as_array()
      .expect("allowed_resolutions array")
      .iter()
      .filter_map(Value::as_str)
      .collect();
    assert!(
      !allowed.contains(&"ManualMerge") && allowed.contains(&"GitWins") && allowed.contains(&"MyoxusWins"),
      "docx conflict must forbid ManualMerge in allowed_resolutions: {allowed:?}"
    );

    let unbound_conflict = conflicts_arr
      .iter()
      .find(|item| item["id"] == unbound_conflict_id.to_string())
      .expect("unbound conflict row");
    assert_eq!(unbound_conflict["source_format"], "markdown");
    let unbound_allowed: Vec<&str> = unbound_conflict["allowed_resolutions"]
      .as_array()
      .expect("unbound allowed_resolutions")
      .iter()
      .filter_map(Value::as_str)
      .collect();
    assert!(
      unbound_allowed.contains(&"ManualMerge"),
      "binding_id IS NULL must fall back to markdown allowing ManualMerge: {unbound_allowed:?}"
    );

    let resolved_conflict = conflicts_arr
      .iter()
      .find(|item| item["id"] == resolved_conflict_id.to_string())
      .expect("resolved conflict row");
    assert_eq!(
      resolved_conflict["allowed_resolutions"],
      serde_json::json!([]),
      "already-resolved conflicts must expose empty allowed_resolutions"
    );

    let conflicts_table = support::cli_command()
      .env("MYOXUS__DATABASE__URL", database_url())
      .env("MYOXUS__CRYPTO__PRIVATE_KEY", TEST_CRYPTO_PRIVATE_KEY)
      .env("MYOXUS__STORAGE__ROOT", &storage_path)
      .args(["git-sync", "conflicts", &profile_str, "--all"])
      .output()
      .expect("run conflicts table");
    assert_success(&conflicts_table);
    let conflicts_text = String::from_utf8_lossy(&conflicts_table.stdout);
    assert!(
      conflicts_text.contains("content/GitTeam/Spec.docx"),
      "table: {conflicts_text}"
    );
  })
  .await;

  restore_app_config(&pool, "git_sync.default_office_sync_mode", prev_office).await;
  restore_app_config(&pool, "git_sync.default_standalone_file_mode", prev_standalone).await;
  restore_app_config(
    &pool,
    "git_sync.allow_workspace_file_handling_override",
    prev_allow_override,
  )
  .await;
  cleanup_seed(&pool, &seeded).await;
  if let Err(join_err) = outcome {
    if join_err.is_panic() {
      std::panic::resume_unwind(join_err.into_panic());
    }
    panic!("parity task failed: {join_err}");
  }
}
