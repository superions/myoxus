// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server-side Git-Sync conflict resolution semantics.
//!
//! These tests intentionally go through GraphQL for permission and API contract
//! coverage, then assert the persisted document/baseline side effects directly.

use chrono::Utc;
use myoxus_api::git_sync_engine::loader;
use myoxus_application::git_sync::doc_reconcile_plan;
use myoxus_application::git_sync::export;
use myoxus_application::git_sync::reconcile::{BaselineState, ReconcileAction};
use myoxus_application::markdown::{content_hash, markdown_to_yjs, yjs_to_markdown};
use myoxus_domain::git_sync::{
  AuthMethod, ConflictResolution, ConflictType, GitSyncBaseline, GitSyncBinding, GitSyncConflict, GitSyncProfile,
  SyncDirection, TriggerMode,
};
use myoxus_infrastructure::git_sync::SqlxGitSyncStore;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

use crate::helpers;

struct ConflictFixture {
  user_id: Uuid,
  session_id: Uuid,
  workspace_id: Uuid,
  profile: GitSyncProfile,
  binding: GitSyncBinding,
  conflict_id: Uuid,
}

async fn seed_conflict_fixture(
  pool: &sqlx::PgPool,
  auth_store: &std::sync::Arc<myoxus_infrastructure::auth::SqlxAuthStore>,
) -> ConflictFixture {
  let (user_id, session_id) = helpers::seed_admin(pool, auth_store).await;
  let workspace_id = helpers::create_workspace(pool, user_id).await;
  let doc_id = helpers::create_doc(pool, workspace_id, user_id).await;
  let store = SqlxGitSyncStore::new(pool.clone());
  let now = Utc::now();
  let profile = GitSyncProfile {
    id: Uuid::new_v4(),
    workspace_id,
    owner_id: user_id,
    repo_url: "https://example.test/myoxus/conflict.git".to_string(),
    branch: "main".to_string(),
    root_path: "content/".to_string(),
    manifest_path: myoxus_application::git_sync::export::GIT_SYNC_MANIFEST_PATH.to_string(),
    scope_revision: 0,
    force_full_projection: false,
    sync_direction: SyncDirection::Bidirectional,
    trigger_mode: TriggerMode::Manual,
    polling_interval_secs: None,
    cron_expression: None,
    cron_timezone: None,
    cron_misfire_policy: None,
    cron_next_scheduled_at: None,
    cron_pending_misfire_scheduled_for: None,
    auth_method: AuthMethod::HttpsToken,
    credential_id: None,
    enabled: true,
    max_mirror_storage_mb: None,
    office_sync_mode: None,
    standalone_file_mode: None,
    created_at: now,
    updated_at: now,
  };
  let profile = store.create_profile(&profile).await.expect("create profile");
  let binding = GitSyncBinding {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    workspace_id,
    doc_id,
    sync_id: Uuid::new_v4(),
    repo_path: "content/conflicted.md".to_string(),
    last_commit_oid: Some("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string()),
    content_hash: Some(content_hash("# Conflict\n\nMyoxus version\n")),
    structure_hash: None,
    baseline_repo_path: Some("content/conflicted.md".to_string()),
    baseline_myoxus_path: Some("content/conflicted.md".to_string()),
    source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
    source_blob_key: None,
    tombstone: false,
    created_at: now,
    updated_at: now,
  };
  let binding = store.create_binding(&binding).await.expect("create binding");
  store
    .upsert_baseline(&GitSyncBaseline {
      binding_id: binding.id,
      content_hash: content_hash("# Conflict\n\nBase version\n"),
      commit_oid: "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string(),
      myoxus_updated_at: now,
      captured_at: now,
    })
    .await
    .expect("baseline");
  let myoxus_payload = markdown_to_yjs("Conflict", "# Conflict\n\nMyoxus version\n").expect("myoxus yjs");
  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(myoxus_payload)
  .execute(pool)
  .await
  .expect("snapshot");

  let git_file = export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id: binding.sync_id,
      doc_id,
      workspace_id,
      title: "Git Conflict".to_string(),
    },
    "# Conflict\n\nGit version\n",
  );
  let conflict = GitSyncConflict {
    id: Uuid::new_v4(),
    profile_id: profile.id,
    binding_id: Some(binding.id),
    doc_id,
    repo_path: binding.repo_path.clone(),
    conflict_type: ConflictType::BothModified,
    resolution: ConflictResolution::Open,
    base_content: Some("# Conflict\n\nBase version\n".to_string()),
    myoxus_content: Some("# Conflict\n\nMyoxus version\n".to_string()),
    git_content: Some(git_file),
    myoxus_repo_path: None,
    git_repo_path: None,
    baseline_repo_path: None,
    myoxus_hash: None,
    git_hash: None,
    source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
    created_at: now,
    resolved_at: None,
    resolved_by: None,
  };
  let conflict = store.create_conflict(&conflict).await.expect("conflict");

  ConflictFixture {
    user_id,
    session_id,
    workspace_id,
    profile,
    binding,
    conflict_id: conflict.id,
  }
}

async fn resolve(
  app: &axum::Router,
  session_id: Uuid,
  conflict_id: Uuid,
  resolution: &str,
  merged_content: Option<&str>,
) -> serde_json::Value {
  helpers::gql(
    app,
    session_id,
    json!({
      "query": "mutation($input: ResolveConflictInput!) { resolveGitSyncConflict(input: $input) }",
      "variables": {
        "input": {
          "conflictId": conflict_id.to_string(),
          "resolution": resolution,
          "mergedContent": merged_content
        }
      }
    }),
  )
  .await
}

async fn snapshot_markdown(pool: &sqlx::PgPool, doc_id: Uuid) -> String {
  let payload: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(pool)
    .await
    .expect("snapshot payload");
  yjs_to_markdown(&payload)
    .expect("convert yjs")
    .expect("markdown result")
    .markdown
}

fn expected_git_body_hash(fx: &ConflictFixture) -> String {
  let git_file = export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id: fx.binding.sync_id,
      doc_id: fx.binding.doc_id,
      workspace_id: fx.workspace_id,
      title: "Git Conflict".to_string(),
    },
    "# Conflict\n\nGit version\n",
  );
  let (_, body) = export::split_markdown_file(&git_file);
  content_hash(&body)
}

fn git_file_for_fixture(fx: &ConflictFixture) -> String {
  export::compose_markdown_file(
    &export::ExportFrontmatter {
      sync_id: fx.binding.sync_id,
      doc_id: fx.binding.doc_id,
      workspace_id: fx.workspace_id,
      title: "Git Conflict".to_string(),
    },
    "# Conflict\n\nGit version\n",
  )
}

async fn assert_next_doc_plan_action(pool: &sqlx::PgPool, fx: &ConflictFixture, expected: ReconcileAction) {
  let store = SqlxGitSyncStore::new(pool.clone());
  let myoxus_docs = loader::load_myoxus_docs(pool, fx.workspace_id)
    .await
    .expect("load myoxus docs")
    .docs;
  let bindings = store.get_bindings_by_profile(fx.profile.id).await.expect("bindings");
  let baselines = store
    .get_baselines_by_profile(fx.profile.id)
    .await
    .expect("baselines")
    .into_iter()
    .map(|baseline| {
      (
        baseline.binding_id,
        BaselineState {
          content_hash: baseline.content_hash,
        },
      )
    })
    .collect::<Vec<_>>();
  let git_files = vec![(fx.binding.repo_path.clone(), git_file_for_fixture(fx))];
  let plan = doc_reconcile_plan::plan_doc_sync(&fx.profile, &myoxus_docs, &bindings, &baselines, &git_files);
  let action = plan
    .actions
    .iter()
    .find(|action| action.doc_id == fx.binding.doc_id)
    .map(|action| action.action.clone())
    .expect("planned action for conflicted doc");
  assert_eq!(
    action, expected,
    "resolved conflict must steer the next reconcile pass instead of recreating a conflict"
  );
}

#[tokio::test]
async fn git_wins_updates_myoxus_snapshot_and_baseline_to_git_content() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let fx = seed_conflict_fixture(&pool, &auth_store).await;

  let resp = resolve(&app, fx.session_id, fx.conflict_id, "GitWins", None).await;
  assert!(resp.get("errors").is_none(), "GitWins must succeed: {resp}");
  assert_eq!(resp["data"]["resolveGitSyncConflict"], true);

  let markdown = snapshot_markdown(&pool, fx.binding.doc_id).await;
  assert!(
    markdown.contains("Git version"),
    "snapshot must contain Git content: {markdown}"
  );
  let baseline_hash: String = sqlx::query_scalar("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(fx.binding.id)
    .fetch_one(&pool)
    .await
    .expect("baseline hash");
  assert_eq!(
    baseline_hash,
    content_hash(&markdown),
    "baseline must match the normalized projection read on the next run"
  );
  let binding_hash: Option<String> =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE id = $1")
      .bind(fx.binding.id)
      .fetch_one(&pool)
      .await
      .expect("binding Git-source hash");
  assert_eq!(binding_hash.as_deref(), Some(expected_git_body_hash(&fx).as_str()));
  let resolution: String = sqlx::query_scalar("SELECT resolution FROM git_sync_conflicts WHERE id = $1")
    .bind(fx.conflict_id)
    .fetch_one(&pool)
    .await
    .expect("resolution");
  assert_eq!(resolution, "GitWins");

  helpers::cleanup_users(&pool, &[fx.user_id]).await;
}

#[tokio::test]
async fn manual_merge_requires_content_and_primes_next_run_to_push_merge() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let fx = seed_conflict_fixture(&pool, &auth_store).await;

  let rejected = resolve(&app, fx.session_id, fx.conflict_id, "ManualMerge", None).await;
  assert!(
    rejected.get("errors").is_some(),
    "ManualMerge without content must fail"
  );

  let merged = "# Conflict\n\nMerged version\n";
  let resp = resolve(&app, fx.session_id, fx.conflict_id, "ManualMerge", Some(merged)).await;
  assert!(resp.get("errors").is_none(), "ManualMerge must succeed: {resp}");

  let markdown = snapshot_markdown(&pool, fx.binding.doc_id).await;
  assert!(
    markdown.contains("Merged version"),
    "snapshot must contain merge: {markdown}"
  );
  let row = sqlx::query("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(fx.binding.id)
    .fetch_one(&pool)
    .await
    .expect("baseline");
  let baseline_hash: String = row.get("content_hash");
  assert_eq!(
    baseline_hash,
    expected_git_body_hash(&fx),
    "ManualMerge advances baseline_content_hash to git_hash so merging even back to the prior baseline pushes to Git"
  );
  let binding_hash: Option<String> =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE id = $1")
      .bind(fx.binding.id)
      .fetch_one(&pool)
      .await
      .expect("binding Git-source hash");
  assert_eq!(binding_hash.as_deref(), Some(expected_git_body_hash(&fx).as_str()));
  assert_next_doc_plan_action(&pool, &fx, ReconcileAction::PushToGit).await;

  helpers::cleanup_users(&pool, &[fx.user_id]).await;
}

#[tokio::test]
async fn myoxus_wins_does_not_rewrite_snapshot_but_primes_push_to_git() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let fx = seed_conflict_fixture(&pool, &auth_store).await;

  let before = snapshot_markdown(&pool, fx.binding.doc_id).await;
  let resp = resolve(&app, fx.session_id, fx.conflict_id, "MyoxusWins", None).await;
  assert!(resp.get("errors").is_none(), "MyoxusWins must succeed: {resp}");
  let after = snapshot_markdown(&pool, fx.binding.doc_id).await;
  assert_eq!(after, before, "MyoxusWins must not rewrite the Myoxus snapshot");

  let baseline_hash: String = sqlx::query_scalar("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(fx.binding.id)
    .fetch_one(&pool)
    .await
    .expect("baseline hash");
  assert_eq!(baseline_hash, content_hash("# Conflict\n\nBase version\n"));
  let binding_hash: Option<String> =
    sqlx::query_scalar("SELECT content_hash FROM git_sync_document_bindings WHERE id = $1")
      .bind(fx.binding.id)
      .fetch_one(&pool)
      .await
      .expect("binding Git-source hash");
  assert_eq!(binding_hash.as_deref(), Some(expected_git_body_hash(&fx).as_str()));
  assert_next_doc_plan_action(&pool, &fx, ReconcileAction::PushToGit).await;

  helpers::cleanup_users(&pool, &[fx.user_id]).await;
}

#[tokio::test]
async fn dismissed_marks_conflict_without_snapshot_or_baseline_side_effects() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let fx = seed_conflict_fixture(&pool, &auth_store).await;

  let before = snapshot_markdown(&pool, fx.binding.doc_id).await;
  let baseline_before: String = sqlx::query_scalar("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(fx.binding.id)
    .fetch_one(&pool)
    .await
    .expect("baseline before");
  let resp = resolve(&app, fx.session_id, fx.conflict_id, "Dismissed", None).await;
  assert!(resp.get("errors").is_none(), "Dismissed must succeed: {resp}");
  let after = snapshot_markdown(&pool, fx.binding.doc_id).await;
  let baseline_after: String = sqlx::query_scalar("SELECT baseline_content_hash AS content_hash FROM git_sync_document_bindings WHERE baseline_content_hash IS NOT NULL AND id = $1")
    .bind(fx.binding.id)
    .fetch_one(&pool)
    .await
    .expect("baseline after");
  assert_eq!(after, before);
  assert_eq!(baseline_after, baseline_before);

  helpers::cleanup_users(&pool, &[fx.user_id]).await;
}

#[tokio::test]
async fn loader_exports_pending_updates_after_the_compacted_snapshot() {
  let (_, pool, auth_store) = helpers::setup_app().await;
  let (user_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, user_id).await;
  let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;

  let mut builder = yjs::YjsDocumentBuilder::new("Current state");
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("Compacted content")]);
  let snapshot = builder.encode_state();
  let snapshot_vector = builder.state_vector();
  builder.push_paragraph(&[yjs::YjsTextSegment::plain("Pending update content")]);
  let pending_update = builder.encode_diff(&snapshot_vector);

  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
     VALUES ($1, $2, $3, 0, now())
     ON CONFLICT (doc_id) DO UPDATE
       SET payload = EXCLUDED.payload, last_sequence = 0, updated_at = EXCLUDED.updated_at",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(snapshot)
  .execute(&pool)
  .await
  .expect("seed compacted snapshot");
  sqlx::query(
    "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
     VALUES ($1, $2, $3, 1)",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(pending_update)
  .execute(&pool)
  .await
  .expect("seed pending update");

  let mut loaded = loader::load_myoxus_docs(&pool, workspace_id)
    .await
    .expect("load current Git-Sync state");
  loaded.docs.retain(|document| document.doc_id == doc_id);
  loaded.docs[0].planned_repo_path = Some("content/current-state.md".to_string());
  let projection_ids = std::collections::HashSet::from([doc_id]);
  let (captured, selected) = loader::capture_myoxus_docs_in_path_plan(
    &pool,
    workspace_id,
    "https://myoxus.test",
    &loaded.docs,
    &loaded.reference_documents,
    &loaded.reference_external_ids,
    &projection_ids,
  )
  .await
  .expect("capture native projection");
  let (failures, failed_ids, _, _) = loader::project_myoxus_docs_in_path_plan(
    &mut loaded.docs,
    &loaded.reference_external_ids,
    captured,
    &selected,
    10,
    &std::collections::HashMap::new(),
  )
  .await
  .expect("project current Git-Sync state after final path planning");
  assert_eq!((failures, failed_ids), (0, Vec::new()));
  let markdown = loaded
    .docs
    .iter()
    .find(|document| document.doc_id == doc_id)
    .and_then(|document| document.markdown.as_deref())
    .expect("current document Markdown");
  assert!(markdown.contains("Compacted content"), "{markdown}");
  assert!(
    markdown.contains("Pending update content"),
    "Git-Sync must not wait for compaction: {markdown}"
  );

  helpers::cleanup_users(&pool, &[user_id]).await;
}

#[tokio::test]
async fn conflict_commit_cannot_overwrite_protected_documents() {
  use myoxus_application::xlsx::{blank_workbook, prepare_xlsx};
  use myoxus_infrastructure::git_sync::GitSyncStoreError;

  let (_, pool, auth_store) = helpers::setup_app().await;
  let (user_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, user_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, user_id).await;
  let store = SqlxGitSyncStore::new(pool.clone());
  let now = Utc::now();
  let guard_profile = store
    .create_profile(&GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id,
      owner_id: user_id,
      repo_url: "https://example.test/guard/repo.git".to_string(),
      branch: "main".to_string(),
      root_path: "content/".to_string(),
      manifest_path: export::GIT_SYNC_MANIFEST_PATH.to_string(),
      scope_revision: 0,
      force_full_projection: false,
      sync_direction: SyncDirection::Bidirectional,
      trigger_mode: TriggerMode::Manual,
      polling_interval_secs: None,
      cron_expression: None,
      cron_timezone: None,
      cron_misfire_policy: None,
      cron_next_scheduled_at: None,
      cron_pending_misfire_scheduled_for: None,
      auth_method: AuthMethod::HttpsToken,
      credential_id: None,
      enabled: true,
      max_mirror_storage_mb: None,
      office_sync_mode: None,
      standalone_file_mode: None,
      created_at: now,
      updated_at: now,
    })
    .await
    .expect("create guard profile");

  let blocked_doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
  sqlx::query("UPDATE docs SET blocked = true WHERE id = $1")
    .bind(blocked_doc_id)
    .execute(&pool)
    .await
    .expect("mark doc as blocked");
  let overview_doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
  sqlx::query("UPDATE docs SET doc_kind = 'overview' WHERE id = $1")
    .bind(overview_doc_id)
    .execute(&pool)
    .await
    .expect("mark doc as overview");

  let documents = myoxus_application::doc::DocService::new(std::sync::Arc::new(
    myoxus_infrastructure::doc::SqlxDocStore::new(pool.clone()),
  ));
  let workbook_id = Uuid::new_v4();
  let prepared = prepare_xlsx(blank_workbook().unwrap().into(), "Forecast.xlsx", None)
    .await
    .unwrap();
  documents
    .page_lifecycle
    .create_workbook(workspace_id, workbook_id, user_id, "Forecast", None, prepared)
    .await
    .unwrap();
  let signal = documents.load_full_doc(workspace_id, workbook_id).await.unwrap();
  let payload = myoxus_application::markdown::empty_page_to_yjs("Spoofed");

  for (kind, doc_id) in [
    ("blocked", blocked_doc_id),
    ("overview", overview_doc_id),
    ("workbook", workbook_id),
  ] {
    let conflict = store
      .create_conflict(&GitSyncConflict {
        id: Uuid::new_v4(),
        profile_id: guard_profile.id,
        binding_id: None,
        doc_id,
        repo_path: format!("content/{kind}.md"),
        conflict_type: ConflictType::BothModified,
        resolution: ConflictResolution::Open,
        base_content: None,
        myoxus_content: None,
        git_content: None,
        myoxus_repo_path: None,
        git_repo_path: None,
        baseline_repo_path: None,
        myoxus_hash: None,
        git_hash: None,
        source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
        created_at: now,
        resolved_at: None,
        resolved_by: None,
      })
      .await
      .expect("seed conflict");
    let result = store
      .commit_resolved_document_conflict(myoxus_infrastructure::git_sync::ResolvedDocumentConflictCommit {
        workspace_id,
        profile_id: guard_profile.id,
        conflict_id: conflict.id,
        doc_id,
        resolution: ConflictResolution::GitWins,
        resolved_by: user_id,
        snapshot: Some(myoxus_infrastructure::git_sync::ResolvedDocumentSnapshotWrite {
          title: "Spoofed",
          payload: &payload,
          primary_mode: None,
        }),
        trash_document: false,
        blobs: Vec::new(),
        organizer_plan: None,
        binding_patch: None,
      })
      .await;

    let Err(GitSyncStoreError::Validation(reason)) = result else {
      panic!("{kind} doc must be rejected: {result:?}");
    };
    if doc_id == workbook_id {
      assert!(reason.contains("MIX_WORKBOOK_COMMAND_REQUIRED"), "{reason}");
      let title: String = sqlx::query_scalar("SELECT title FROM docs WHERE id=$1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(title, "Forecast");
      assert_eq!(documents.load_full_doc(workspace_id, doc_id).await.unwrap(), signal);
    }
    assert_eq!(
      store
        .get_conflict(conflict.id)
        .await
        .expect("reload conflict")
        .resolution,
      ConflictResolution::Open,
      "rejected commit must roll back conflict resolution"
    );
  }
  helpers::cleanup_users(&pool, &[user_id]).await;
}

#[tokio::test]
async fn graphql_structural_conflict_rejects_manual_merge_and_moves_organizer_on_git_wins() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let fx = seed_conflict_fixture(&pool, &auth_store).await;
  let store = SqlxGitSyncStore::new(pool.clone());

  // Replace the seeded BothModified conflict with a RenameVsRename conflict.
  let structural_conflict = GitSyncConflict {
    id: Uuid::new_v4(),
    profile_id: fx.profile.id,
    binding_id: Some(fx.binding.id),
    doc_id: fx.binding.doc_id,
    repo_path: fx.binding.repo_path.clone(),
    conflict_type: ConflictType::RenameVsRename,
    resolution: ConflictResolution::Open,
    base_content: None,
    myoxus_content: None,
    git_content: None,
    myoxus_repo_path: Some("content/MyoxusMoved/conflicted.md".to_string()),
    git_repo_path: Some("content/GitMoved/conflicted.md".to_string()),
    baseline_repo_path: Some("content/conflicted.md".to_string()),
    myoxus_hash: fx.binding.content_hash.clone(),
    git_hash: fx.binding.content_hash.clone(),
    source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
    created_at: Utc::now(),
    resolved_at: None,
    resolved_by: None,
  };
  let structural_conflict = store
    .create_conflict(&structural_conflict)
    .await
    .expect("create structural conflict");

  // ManualMerge must be rejected for pure RenameVsRename.
  let manual_resp = resolve(
    &app,
    fx.session_id,
    structural_conflict.id,
    "ManualMerge",
    Some("# Merged\n"),
  )
  .await;
  assert!(
    manual_resp.get("errors").is_some(),
    "ManualMerge must fail on RenameVsRename: {manual_resp}"
  );

  // GitWins must atomically move the document into GitMoved in Organizer and advance binding paths.
  let git_wins_resp = resolve(&app, fx.session_id, structural_conflict.id, "GitWins", None).await;
  assert!(
    git_wins_resp.get("errors").is_none(),
    "GitWins must succeed on RenameVsRename: {git_wins_resp}"
  );
  assert_eq!(git_wins_resp["data"]["resolveGitSyncConflict"], true);

  let updated_binding = store.get_binding(fx.binding.id).await.expect("reload binding");
  assert_eq!(updated_binding.repo_path, "content/GitMoved/conflicted.md");
  assert_eq!(
    updated_binding.baseline_repo_path.as_deref(),
    Some("content/GitMoved/conflicted.md")
  );
  assert!(updated_binding.baseline_myoxus_path.is_some());

  let organizer = myoxus_application::organizer::OrganizerService::new(myoxus_application::doc::DocService::new(
    std::sync::Arc::new(myoxus_infrastructure::doc::SqlxDocStore::new(pool.clone())),
  ));
  let snap = organizer.snapshot(fx.workspace_id).await.expect("organizer snapshot");
  let folder = snap
    .roots
    .iter()
    .find(|n| n.row.is_folder() && n.row.data == "GitMoved")
    .expect("GitMoved folder created");
  let external_id: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id = $1")
    .bind(fx.binding.doc_id)
    .fetch_one(&pool)
    .await
    .expect("external_id");
  assert!(
    folder.children.iter().any(|n| !n.row.is_folder()
      && n.row.data == external_id
      && n.row.parent_id.as_deref() == Some(folder.row.id.as_str())),
    "document must be linked inside GitMoved after GitWins"
  );

  helpers::cleanup_users(&pool, &[fx.user_id]).await;
}
