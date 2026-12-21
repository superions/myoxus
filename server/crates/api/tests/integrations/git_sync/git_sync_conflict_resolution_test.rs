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
  Box::pin(helpers::gql(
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
  ))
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
  assert_eq!(
    baseline_hash,
    expected_git_body_hash(&fx),
    "MyoxusWins advances baseline_content_hash to git_hash so first-sync NULL-baseline and reverted-to-baseline conflicts converge via PushToGit"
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
        promotion_ids: Vec::new(),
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

#[derive(Default)]
struct ConflictTestBlobStorage {
  blobs: std::sync::Mutex<std::collections::HashMap<String, bytes::Bytes>>,
}

#[async_trait::async_trait]
impl myoxus_application::ports::BlobStoragePort for ConflictTestBlobStorage {
  async fn write_blob(
    &self,
    req: myoxus_application::ports::BlobWriteRequest,
  ) -> myoxus_application::ports::PortResult<()> {
    self.blobs.lock().expect("blob lock").insert(req.key, req.body);
    Ok(())
  }

  async fn read_blob(
    &self,
    key: &str,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::BlobReadResponse> {
    let data = self
      .blobs
      .lock()
      .expect("blob lock")
      .get(key)
      .cloned()
      .ok_or_else(|| myoxus_application::ports::PortError::NotFound(key.to_string()))?;
    Ok(myoxus_application::ports::BlobReadResponse {
      key: key.to_string(),
      content_type: Some("application/octet-stream".to_string()),
      content_length: data.len() as u64,
      data,
      last_modified: None,
    })
  }

  async fn delete_blob(&self, key: &str) -> myoxus_application::ports::PortResult<()> {
    self.blobs.lock().expect("blob lock").remove(key);
    Ok(())
  }

  async fn put_avatar(
    &self,
    _key: &str,
    _data: bytes::Bytes,
    _content_type: &str,
  ) -> myoxus_application::ports::PortResult<String> {
    Err(myoxus_application::ports::PortError::InvalidInput("unused".into()))
  }

  async fn get_avatar(
    &self,
    key: &str,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::BlobReadResponse> {
    self.read_blob(key).await
  }

  async fn delete_avatar(&self, _key: &str) -> myoxus_application::ports::PortResult<()> {
    Ok(())
  }

  async fn create_multipart_upload(
    &self,
    _req: myoxus_application::ports::MultipartCreateRequest,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::MultipartCreateResponse> {
    Err(myoxus_application::ports::PortError::InvalidInput("unused".into()))
  }

  async fn create_multipart_part_url(
    &self,
    _req: myoxus_application::ports::MultipartPartUrlRequest,
  ) -> myoxus_application::ports::PortResult<myoxus_application::ports::MultipartPartUrlResponse> {
    Err(myoxus_application::ports::PortError::InvalidInput("unused".into()))
  }

  async fn complete_multipart_upload(
    &self,
    _req: myoxus_application::ports::MultipartCompleteRequest,
  ) -> myoxus_application::ports::PortResult<()> {
    Err(myoxus_application::ports::PortError::InvalidInput("unused".into()))
  }

  async fn abort_multipart_upload(&self, _upload_id: Uuid) -> myoxus_application::ports::PortResult<()> {
    Ok(())
  }
}

fn conflict_git_cmd(dir: &std::path::Path, args: &[&str]) -> String {
  let output = std::process::Command::new("git")
    .args(args)
    .current_dir(dir)
    .output()
    .unwrap_or_else(|e| panic!("git {} failed: {e}", args.join(" ")));
  assert!(
    output.status.success(),
    "git {} failed in {}:\n{}",
    args.join(" "),
    dir.display(),
    String::from_utf8_lossy(&output.stderr)
  );
  String::from_utf8_lossy(&output.stdout).trim().to_string()
}

struct ConflictBareGit2Adapter {
  inner: myoxus_infrastructure::git_sync::Git2Adapter,
  bare_url: String,
  profile_url: String,
}

impl ConflictBareGit2Adapter {
  fn new(bare_url: String, profile_url: String) -> Self {
    Self {
      inner: myoxus_infrastructure::git_sync::Git2Adapter::new(),
      bare_url,
      profile_url,
    }
  }
}

#[async_trait::async_trait]
impl myoxus_application::git_sync::backend::GitRepositoryPort for ConflictBareGit2Adapter {
  async fn retain_operation_guard(
    &self,
    guard: std::sync::Arc<dyn myoxus_application::git_sync::backend::GitOperationGuard>,
  ) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.retain_operation_guard(guard).await
  }

  async fn probe_remote(
    &self,
    _url: &str,
    branch: Option<&str>,
    auth: &myoxus_application::git_sync::backend::GitAuth,
  ) -> Result<myoxus_application::git_sync::GitRemoteProbe, myoxus_application::git_sync::backend::GitError> {
    self.inner.probe_remote(&self.bare_url, branch, auth).await
  }

  async fn clone_repo(
    &self,
    _url: &str,
    path: &std::path::Path,
    branch: &str,
    auth: &myoxus_application::git_sync::backend::GitAuth,
  ) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.clone_repo(&self.bare_url, path, branch, auth).await
  }

  async fn open_repo(&self, path: &std::path::Path) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.open_repo(path).await
  }

  async fn repository_identity(
    &self,
  ) -> Result<
    myoxus_application::git_sync::backend::GitRepositoryIdentity,
    myoxus_application::git_sync::backend::GitError,
  > {
    let mut id = self.inner.repository_identity().await?;
    id.origin_url = self.profile_url.clone();
    Ok(id)
  }

  async fn fetch(
    &self,
    auth: &myoxus_application::git_sync::backend::GitAuth,
  ) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.fetch(auth).await
  }

  async fn checkout_branch(&self, branch: &str) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.checkout_branch(branch).await
  }

  async fn reset_to_remote(&self, branch: &str) -> Result<String, myoxus_application::git_sync::backend::GitError> {
    self.inner.reset_to_remote(branch).await
  }

  async fn head_oid(&self) -> Result<String, myoxus_application::git_sync::backend::GitError> {
    self.inner.head_oid().await
  }

  async fn remote_branch_oid(
    &self,
    branch: &str,
    auth: &myoxus_application::git_sync::backend::GitAuth,
  ) -> Result<String, myoxus_application::git_sync::backend::GitError> {
    self.inner.remote_branch_oid(branch, auth).await
  }

  async fn changed_files(
    &self,
    from: Option<&str>,
    to: Option<&str>,
  ) -> Result<Vec<myoxus_application::git_sync::backend::ChangedFile>, myoxus_application::git_sync::backend::GitError>
  {
    self.inner.changed_files(from, to).await
  }

  async fn read_file(&self, path: &str) -> Result<Vec<u8>, myoxus_application::git_sync::backend::GitError> {
    self.inner.read_file(path).await
  }

  async fn write_file(
    &self,
    path: &str,
    content: &[u8],
  ) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.write_file(path, content).await
  }

  async fn delete_file(&self, path: &str) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.delete_file(path).await
  }

  async fn rename_file(&self, from: &str, to: &str) -> Result<(), myoxus_application::git_sync::backend::GitError> {
    self.inner.rename_file(from, to).await
  }

  async fn commit(
    &self,
    message: &str,
    author_name: &str,
    author_email: &str,
  ) -> Result<String, myoxus_application::git_sync::backend::GitError> {
    self.inner.commit(message, author_name, author_email).await
  }

  async fn push(
    &self,
    branch: &str,
    intended_oid: &str,
    auth: &myoxus_application::git_sync::backend::GitAuth,
  ) -> Result<myoxus_application::git_sync::backend::GitPushReceipt, myoxus_application::git_sync::backend::GitError>
  {
    self.inner.push(branch, intended_oid, auth).await
  }
}

async fn run_real_followup_sync(
  pool: &sqlx::PgPool,
  runner_config: &myoxus_api::git_sync_engine::runner::RunnerConfig,
  locks: &myoxus_api::git_sync_engine::locking::ProfileLocks,
  blob_storage: &ConflictTestBlobStorage,
  profile_id: Uuid,
  bare_url: &str,
  profile_url: &str,
) -> serde_json::Value {
  use myoxus_domain::git_sync::{GitSyncRun, GitSyncRunSource, RunStatus};

  let store = SqlxGitSyncStore::new(pool.clone());
  let run_id = Uuid::new_v4();
  store
    .create_run(&GitSyncRun {
      id: run_id,
      profile_id,
      status: RunStatus::Pending,
      direction: SyncDirection::Bidirectional,
      trigger_source: GitSyncRunSource::Manual,
      scheduled_for: None,
      job_id: Some(format!("conflict-followup-{run_id}")),
      docs_created: 0,
      docs_updated: 0,
      docs_deleted: 0,
      conflicts_found: 0,
      files_pulled: 0,
      files_pushed: 0,
      files_deleted: 0,
      files_denied: 0,
      files_warned: 0,
      folders_synced: 0,
      file_diagnostics: Vec::new(),
      commit_before: None,
      commit_after: None,
      observed_remote_oid: None,
      reconciliation_required: false,
      reconciliation_reason: None,
      error_message: None,
      error_class: None,
      started_at: Utc::now(),
      finished_at: None,
    })
    .await
    .expect("create followup run");
  let adapter = ConflictBareGit2Adapter::new(bare_url.to_string(), profile_url.to_string());
  let result = Box::pin(myoxus_api::git_sync_engine::runner::run_sync_with_git_repo(
    pool,
    runner_config,
    locks,
    blob_storage,
    &adapter,
    profile_id,
    run_id,
  ))
  .await
  .expect("real follow-up sync run");
  let lock_key = format!("git-sync:lock:{profile_id}");
  for _ in 0..100 {
    if runner_config
      .lock_redis
      .get_string(&lock_key)
      .await
      .expect("check lock release")
      .is_none()
    {
      break;
    }
    tokio::time::sleep(std::time::Duration::from_millis(10)).await;
  }
  result
}

#[tokio::test]
async fn end_to_end_delete_and_baseline_identical_conflict_resolutions_converge_on_next_sync() {
  use futures_util::FutureExt;
  use myoxus_api::git_sync_engine::locking;
  use myoxus_api::git_sync_engine::runner::RunnerConfig;
  use myoxus_application::doc::DocService;
  use myoxus_application::organizer::{
    CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService,
  };
  use myoxus_infrastructure::doc::SqlxDocStore;

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (user_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, user_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, user_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let store = SqlxGitSyncStore::new(pool.clone());
    let organizer = OrganizerService::new(DocService::new(std::sync::Arc::new(SqlxDocStore::new(
      pool.clone(),
    ))));
    let now = Utc::now();

    let bare_dir = tempfile::TempDir::new().expect("bare tempdir");
    conflict_git_cmd(bare_dir.path(), &["init", "--bare", "--initial-branch=main"]);
    let bare_url = format!("file://{}", bare_dir.path().display());
    let profile_https_url = format!("https://example.test/myoxus/delete-conflicts-{workspace_id}.git");

    let work_clone = tempfile::TempDir::new().expect("work clone tempdir");
    conflict_git_cmd(work_clone.path(), &["init", "--initial-branch=main"]);
    conflict_git_cmd(work_clone.path(), &["config", "user.email", "test@myoxus.local"]);
    conflict_git_cmd(work_clone.path(), &["config", "user.name", "Myoxus Test"]);
    std::fs::create_dir_all(work_clone.path().join("content")).expect("mkdir content");
    std::fs::write(work_clone.path().join("content/.keep"), b"seed").expect("write keep");
    conflict_git_cmd(work_clone.path(), &["add", "."]);
    conflict_git_cmd(work_clone.path(), &["commit", "-m", "initial"]);
    conflict_git_cmd(work_clone.path(), &["remote", "add", "origin", &bare_url]);
    conflict_git_cmd(work_clone.path(), &["push", "-u", "origin", "main"]);

    let encrypted = myoxus_infrastructure::crypto::encrypt(
      &state.config.crypto.private_key,
      json!({ "token": "local-bare-token" }).to_string().as_bytes(),
    )
    .expect("encrypt cred");
    let mut profile = store
      .create_profile(&GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: user_id,
        repo_url: profile_https_url.clone(),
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
      .expect("create profile");
    let cred = store
      .create_credential(profile.id, AuthMethod::HttpsToken, "Bare token", &encrypted)
      .await
      .expect("create cred");
    sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
      .bind(profile.id)
      .bind(cred.id)
      .execute(&pool)
      .await
      .expect("attach cred");
    profile.credential_id = Some(cred.id);

    let mirror_root = tempfile::TempDir::new().expect("mirror root");
    let locks = locking::new_locks();
    let blob_storage = ConflictTestBlobStorage::default();
    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: mirror_root.path().to_path_buf(),
      crypto_key: state.config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      lock_ttl_seconds: 60,
      lock_redis: std::sync::Arc::clone(state.lock_redis()),
      cache_redis: std::sync::Arc::clone(state.lock_redis()),
      mime_allowlist_admin: state.config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: state.config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    // ── 1. DeleteVsModify + MyoxusWins (tombstoned binding with NULL baseline) -> real DeleteInGit ──
    Box::pin(async {
      let dvm_myoxus_doc = helpers::create_doc(&pool, workspace_id, user_id).await;
      sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
        .bind(dvm_myoxus_doc)
        .execute(&pool)
        .await
        .expect("soft delete doc");
      let dvm_myoxus_binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id: dvm_myoxus_doc,
          sync_id: Uuid::new_v4(),
          repo_path: "content/del-myoxus-wins.md".to_string(),
          last_commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
          content_hash: Some(content_hash("# Old\n")),
          structure_hash: None,
          baseline_repo_path: Some("content/del-myoxus-wins.md".to_string()),
          baseline_myoxus_path: Some("content/del-myoxus-wins.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: true,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("create tombstoned binding");
      let dvm_myoxus_git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: dvm_myoxus_binding.sync_id,
          doc_id: dvm_myoxus_doc,
          workspace_id,
          title: "Del Myoxus Wins".to_string(),
        },
        "# Del Myoxus Wins\n\nModified on Git after Myoxus deletion.\n",
      );
      std::fs::write(work_clone.path().join("content/del-myoxus-wins.md"), &dvm_myoxus_git_file)
        .expect("write dvm file");
      conflict_git_cmd(work_clone.path(), &["add", "content/del-myoxus-wins.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "add dvm git file"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let dvm_myoxus_conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(dvm_myoxus_binding.id),
          doc_id: dvm_myoxus_doc,
          repo_path: dvm_myoxus_binding.repo_path.clone(),
          conflict_type: ConflictType::DeleteVsModify,
          resolution: ConflictResolution::Open,
          base_content: Some("# Old\n".to_string()),
          myoxus_content: None,
          git_content: Some(dvm_myoxus_git_file),
          myoxus_repo_path: None,
          git_repo_path: Some(dvm_myoxus_binding.repo_path.clone()),
          baseline_repo_path: Some(dvm_myoxus_binding.repo_path.clone()),
          myoxus_hash: None,
          git_hash: Some(content_hash("# Del Myoxus Wins\n\nModified on Git after Myoxus deletion.\n")),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("seed DeleteVsModify MyoxusWins conflict");
      let resp = resolve(&app, session_id, dvm_myoxus_conflict.id, "MyoxusWins", None).await;
      assert!(resp.get("errors").is_none(), "DeleteVsModify MyoxusWins must succeed: {resp}");

      let followup = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["docsDeleted"], 1, "DeleteVsModify MyoxusWins must execute DeleteInGit");
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      assert!(
        !work_clone.path().join("content/del-myoxus-wins.md").exists(),
        "DeleteInGit must delete content/del-myoxus-wins.md from remote Git"
      );
      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
      assert_eq!(steady["docsDeleted"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before,
        "follow-up after DeleteInGit must produce 0 commits"
      );
    })
    .await;

    // ── 2. DeleteVsModify + GitWins & ManualMerge restoring Dual-ID Organizer placement ──
    Box::pin(async {
      for (label, resolution, merged_md, expected_docs_updated, repo_path, folder_a, folder_b, expected_git_snippet) in [
        (
          "git-wins",
          "GitWins",
          None,
          0,
          "content/RestoreTeam/SubArea/git-restored.md",
          "RestoreTeam",
          "SubArea",
          "Git body wins.",
        ),
        (
          "manual-merge",
          "ManualMerge",
          Some("# Merged Restore\n\nRecovered manually.\n"),
          1,
          "content/MergeTeam/SubArea/merged-restored.md",
          "MergeTeam",
          "SubArea",
          "Recovered manually.",
        ),
      ] {
        let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
        let ext_id = format!("DualId_{label}_{}", &doc_id.simple().to_string()[..8]);
        sqlx::query("UPDATE docs SET external_id = $2, deleted_at = now() WHERE id = $1")
          .bind(doc_id)
          .bind(&ext_id)
          .execute(&pool)
          .await
          .expect("set external_id and soft-delete");
        let binding = store
          .create_binding(&GitSyncBinding {
            id: Uuid::new_v4(),
            profile_id: profile.id,
            workspace_id,
            doc_id,
            sync_id: Uuid::new_v4(),
            repo_path: repo_path.to_string(),
            last_commit_oid: Some("2222222222222222222222222222222222222222".to_string()),
            content_hash: Some(content_hash("# Base\n")),
            structure_hash: None,
            baseline_repo_path: Some(repo_path.to_string()),
            baseline_myoxus_path: Some(repo_path.to_string()),
            source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
            source_blob_key: None,
            tombstone: false,
            created_at: now,
            updated_at: now,
          })
          .await
          .expect("create DeleteVsModify binding");
        let git_body = "# Restored From Git\n\nGit body wins.\n";
        let git_file = export::compose_markdown_file(
          &export::ExportFrontmatter {
            sync_id: binding.sync_id,
            doc_id,
            workspace_id,
            title: "Restored From Git".to_string(),
          },
          git_body,
        );
        let full_path = work_clone.path().join(repo_path);
        std::fs::create_dir_all(full_path.parent().expect("parent dir")).expect("mkdir");
        std::fs::write(&full_path, &git_file).expect("write git file");
        conflict_git_cmd(work_clone.path(), &["add", repo_path]);
        conflict_git_cmd(work_clone.path(), &["commit", "-m", &format!("add {label}")]);
        conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

        let conflict = store
          .create_conflict(&GitSyncConflict {
            id: Uuid::new_v4(),
            profile_id: profile.id,
            binding_id: Some(binding.id),
            doc_id,
            repo_path: repo_path.to_string(),
            conflict_type: ConflictType::DeleteVsModify,
            resolution: ConflictResolution::Open,
            base_content: Some("# Base\n".to_string()),
            myoxus_content: None,
            git_content: Some(git_file),
            myoxus_repo_path: None,
            git_repo_path: Some(repo_path.to_string()),
            baseline_repo_path: Some(repo_path.to_string()),
            myoxus_hash: None,
            git_hash: Some(content_hash(git_body)),
            source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
            created_at: now,
            resolved_at: None,
            resolved_by: None,
          })
          .await
          .expect("create DeleteVsModify conflict");

        let resp = resolve(&app, session_id, conflict.id, resolution, merged_md).await;
        assert!(
          resp.get("errors").is_none(),
          "DeleteVsModify {resolution} must succeed: {resp}"
        );
        let deleted_at: Option<chrono::DateTime<Utc>> =
          sqlx::query_scalar("SELECT deleted_at FROM docs WHERE id = $1")
            .bind(doc_id)
            .fetch_one(&pool)
            .await
            .expect("check restored deleted_at");
        assert!(deleted_at.is_none(), "DeleteVsModify {resolution} must restore doc");
        let snap = organizer.snapshot(workspace_id).await.expect("organizer snapshot");
        let root_folder = snap
          .roots
          .iter()
          .find(|n| n.row.is_folder() && n.row.data == folder_a)
          .expect("top restored folder");
        let sub_folder = root_folder
          .children
          .iter()
          .find(|n| n.row.is_folder() && n.row.data == folder_b)
          .expect("nested restored folder");
        assert!(
          sub_folder
            .children
            .iter()
            .any(|n| !n.row.is_folder() && n.row.data == ext_id),
          "DeleteVsModify {resolution} must restore Dual-ID docs.external_id Organizer placement"
        );

        let followup = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
        assert_eq!(followup["status"], "Completed");
        assert_eq!(followup["conflictsFound"], 0);
        assert_eq!(
          followup["docsUpdated"], expected_docs_updated,
          "DeleteVsModify {resolution} real follow-up sync docsUpdated"
        );
        conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
        let remote_text = std::fs::read_to_string(&full_path).expect("read remote file after followup");
        assert!(
          remote_text.contains(expected_git_snippet),
          "DeleteVsModify {resolution} remote content mismatch: {remote_text}"
        );
        let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
        let steady = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
        assert_eq!(steady["docsUpdated"], 0);
        assert_eq!(steady["conflictsFound"], 0);
        assert_eq!(
          conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
          head_before,
          "DeleteVsModify {resolution} steady-state run must produce 0 commits"
        );
      }
    })
    .await;

    // ── 3. ModifyVsDelete + GitWins (rejects blocked, trashes doc, preserves populated folder) ──
    Box::pin(async {
      let blocked_mvd_doc = helpers::create_doc(&pool, workspace_id, user_id).await;
      sqlx::query("UPDATE docs SET blocked = true WHERE id = $1")
        .bind(blocked_mvd_doc)
        .execute(&pool)
        .await
        .expect("mark blocked doc");
      let blocked_mvd_binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id: blocked_mvd_doc,
          sync_id: Uuid::new_v4(),
          repo_path: "content/blocked-mvd.md".to_string(),
          last_commit_oid: Some("3333333333333333333333333333333333333333".to_string()),
          content_hash: Some(content_hash("# Blocked\n")),
          structure_hash: None,
          baseline_repo_path: Some("content/blocked-mvd.md".to_string()),
          baseline_myoxus_path: Some("content/blocked-mvd.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("blocked mvd binding");
      let blocked_mvd_conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(blocked_mvd_binding.id),
          doc_id: blocked_mvd_doc,
          repo_path: blocked_mvd_binding.repo_path.clone(),
          conflict_type: ConflictType::ModifyVsDelete,
          resolution: ConflictResolution::Open,
          base_content: Some("# Blocked\n".to_string()),
          myoxus_content: Some("# Blocked edit\n".to_string()),
          git_content: None,
          myoxus_repo_path: Some(blocked_mvd_binding.repo_path.clone()),
          git_repo_path: None,
          baseline_repo_path: Some(blocked_mvd_binding.repo_path.clone()),
          myoxus_hash: Some(content_hash("# Blocked edit\n")),
          git_hash: None,
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("blocked mvd conflict");
      let blocked_resp = resolve(&app, session_id, blocked_mvd_conflict.id, "GitWins", None).await;
      assert!(
        blocked_resp.get("errors").is_some(),
        "ModifyVsDelete GitWins must reject blocked docs: {blocked_resp}"
      );
      assert_eq!(
        store
          .get_conflict(blocked_mvd_conflict.id)
          .await
          .expect("reload blocked conflict")
          .resolution,
        ConflictResolution::Open
      );
      // Clean up blocked test fixtures so subsequent follow-up runs only inspect active scenarios.
      sqlx::query("DELETE FROM git_sync_conflicts WHERE id = $1")
        .bind(blocked_mvd_conflict.id)
        .execute(&pool)
        .await
        .expect("cleanup blocked conflict");
      sqlx::query("DELETE FROM git_sync_document_bindings WHERE id = $1")
        .bind(blocked_mvd_binding.id)
        .execute(&pool)
        .await
        .expect("cleanup blocked binding");
      sqlx::query("DELETE FROM docs WHERE id = $1")
        .bind(blocked_mvd_doc)
        .execute(&pool)
        .await
        .expect("cleanup blocked doc");

      // Normal ModifyVsDelete + GitWins inside a populated folder.
      let mvd_doc = helpers::create_doc(&pool, workspace_id, user_id).await;
      let sibling_doc = helpers::create_doc(&pool, workspace_id, user_id).await;
      let mvd_ext = format!("MvdDoc_{}", &mvd_doc.simple().to_string()[..8]);
      let sibling_ext = format!("SibDoc_{}", &sibling_doc.simple().to_string()[..8]);
      sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
        .bind(mvd_doc)
        .bind(&mvd_ext)
        .execute(&pool)
        .await
        .expect("set mvd ext");
      sqlx::query("UPDATE docs SET external_id = $2 WHERE id = $1")
        .bind(sibling_doc)
        .bind(&sibling_ext)
        .execute(&pool)
        .await
        .expect("set sibling ext");
      for (id, title, body) in [
        (mvd_doc, "Mvd", "# Mvd\n\nLocal edit.\n"),
        (sibling_doc, "Sibling", "# Sibling\n\nStays alive.\n"),
      ] {
        let payload = markdown_to_yjs(title, body).expect("yjs");
        sqlx::query(
          "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
        )
        .bind(id)
        .bind(workspace_id)
        .bind(payload)
        .execute(&pool)
        .await
        .expect("snapshot");
      }
      organizer
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "shared-folder".to_string(),
            parent_id: None,
            name: "SharedFolder".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create SharedFolder");
      for (link_id, target) in [("mvd-link", mvd_ext.as_str()), ("sib-link", sibling_ext.as_str())] {
        organizer
          .create_link(
            workspace_id,
            CreateOrganizerLink {
              id: link_id.to_string(),
              parent_id: "shared-folder".to_string(),
              link_type: OrganizerLinkType::Doc,
              target_id: target.to_string(),
              target_workspace_id: None,
              index: Some("a0".to_string()),
            },
          )
          .await
          .expect("create link");
      }
      let mvd_binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id: mvd_doc,
          sync_id: Uuid::new_v4(),
          repo_path: "content/SharedFolder/mvd.md".to_string(),
          last_commit_oid: Some("4444444444444444444444444444444444444444".to_string()),
          content_hash: Some(content_hash("# Mvd\n\nBase.\n")),
          structure_hash: None,
          baseline_repo_path: Some("content/SharedFolder/mvd.md".to_string()),
          baseline_myoxus_path: Some("content/SharedFolder/mvd.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("mvd binding");
      store
        .upsert_baseline(&GitSyncBaseline {
          binding_id: mvd_binding.id,
          content_hash: content_hash("# Mvd\n\nBase.\n"),
          commit_oid: "4444444444444444444444444444444444444444".to_string(),
          myoxus_updated_at: now,
          captured_at: now,
        })
        .await
        .expect("mvd baseline");
      let mvd_conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(mvd_binding.id),
          doc_id: mvd_doc,
          repo_path: mvd_binding.repo_path.clone(),
          conflict_type: ConflictType::ModifyVsDelete,
          resolution: ConflictResolution::Open,
          base_content: Some("# Mvd\n\nBase.\n".to_string()),
          myoxus_content: Some("# Mvd\n\nLocal edit.\n".to_string()),
          git_content: None,
          myoxus_repo_path: Some(mvd_binding.repo_path.clone()),
          git_repo_path: None,
          baseline_repo_path: Some(mvd_binding.repo_path.clone()),
          myoxus_hash: Some(content_hash("# Mvd\n\nLocal edit.\n")),
          git_hash: None,
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("mvd conflict");
      let mvd_git_wins = resolve(&app, session_id, mvd_conflict.id, "GitWins", None).await;
      assert!(
        mvd_git_wins.get("errors").is_none(),
        "ModifyVsDelete GitWins must succeed: {mvd_git_wins}"
      );
      let mvd_deleted: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
        .bind(mvd_doc)
        .fetch_one(&pool)
        .await
        .expect("check mvd trashed");
      assert!(mvd_deleted, "ModifyVsDelete GitWins must trash Myoxus document");
      assert!(
        store.get_binding(mvd_binding.id).await.expect("mvd binding").tombstone,
        "ModifyVsDelete GitWins must tombstone binding"
      );
      let snap_after_mvd = organizer.snapshot(workspace_id).await.expect("snap after mvd");
      let shared = snap_after_mvd
        .roots
        .iter()
        .find(|n| n.row.is_folder() && n.row.id == "shared-folder")
        .expect("populated SharedFolder must NOT be pruned");
      assert!(
        !shared.children.iter().any(|n| n.row.data == mvd_ext),
        "trashed doc link must be removed from SharedFolder"
      );
      assert!(
        shared.children.iter().any(|n| n.row.data == sibling_ext),
        "sibling doc link must remain intact in SharedFolder"
      );
      let followup = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      assert!(
        !work_clone.path().join("content/SharedFolder/mvd.md").exists(),
        "tombstoned ModifyVsDelete GitWins doc must not be recreated in Git"
      );
    })
    .await;

    // ── 4. ModifyVsDelete + MyoxusWins (mixed-case path) & ManualMerge -> real CreateInGit ──
    Box::pin(async {
      organizer
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "eng-folder".to_string(),
            parent_id: None,
            name: "Engineering".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create Engineering folder");

      for (link_id, title, resolution, merged_md, mixed_path, baseline_myoxus_path, expected_body_snippet) in [
        (
          "eng-design-link",
          "DesignDoc",
          "MyoxusWins",
          None,
          "content/Engineering/DesignDoc.md",
          "content/Engineering/designdoc.md",
          "Local engineering body.",
        ),
        (
          "eng-merged-link",
          "MergedNote",
          "ManualMerge",
          Some("# MergedNote\n\nRecovered local merge.\n"),
          "content/Engineering/MergedNote.md",
          "content/Engineering/mergednote.md",
          "Recovered local merge.",
        ),
      ] {
        let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
        let ext_id = format!("EngDoc_{}", &doc_id.simple().to_string()[..8]);
        sqlx::query("UPDATE docs SET title = $2, external_id = $3 WHERE id = $1")
          .bind(doc_id)
          .bind(title)
          .bind(&ext_id)
          .execute(&pool)
          .await
          .expect("set doc title and external_id");
        let payload = markdown_to_yjs(title, &format!("# {title}\n\nLocal engineering body.\n")).expect("yjs");
        sqlx::query(
          "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
        )
        .bind(doc_id)
        .bind(workspace_id)
        .bind(payload)
        .execute(&pool)
        .await
        .expect("seed snapshot");
        organizer
          .create_link(
            workspace_id,
            CreateOrganizerLink {
              id: link_id.to_string(),
              parent_id: "eng-folder".to_string(),
              link_type: OrganizerLinkType::Doc,
              target_id: ext_id,
              target_workspace_id: None,
              index: Some("a0".to_string()),
            },
          )
          .await
          .expect("link doc into Engineering folder");
        let binding = store
          .create_binding(&GitSyncBinding {
            id: Uuid::new_v4(),
            profile_id: profile.id,
            workspace_id,
            doc_id,
            sync_id: Uuid::new_v4(),
            repo_path: mixed_path.to_string(),
            last_commit_oid: Some("5555555555555555555555555555555555555555".to_string()),
            content_hash: Some(content_hash("# Doc\n\nBase.\n")),
            structure_hash: None,
            baseline_repo_path: Some(mixed_path.to_string()),
            baseline_myoxus_path: Some(baseline_myoxus_path.to_string()),
            source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
            source_blob_key: None,
            tombstone: false,
            created_at: now,
            updated_at: now,
          })
          .await
          .expect("binding");
        store
          .upsert_baseline(&GitSyncBaseline {
            binding_id: binding.id,
            content_hash: content_hash("# Doc\n\nBase.\n"),
            commit_oid: "5555555555555555555555555555555555555555".to_string(),
            myoxus_updated_at: now,
            captured_at: now,
          })
          .await
          .expect("baseline");
        let conflict = store
          .create_conflict(&GitSyncConflict {
            id: Uuid::new_v4(),
            profile_id: profile.id,
            binding_id: Some(binding.id),
            doc_id,
            repo_path: mixed_path.to_string(),
            conflict_type: ConflictType::ModifyVsDelete,
            resolution: ConflictResolution::Open,
            base_content: Some("# Doc\n\nBase.\n".to_string()),
            myoxus_content: Some("# Doc\n\nLocal engineering body.\n".to_string()),
            git_content: None,
            myoxus_repo_path: Some(mixed_path.to_string()),
            git_repo_path: None,
            baseline_repo_path: Some(mixed_path.to_string()),
            myoxus_hash: Some(content_hash("# Doc\n\nLocal engineering body.\n")),
            git_hash: None,
            source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
            created_at: now,
            resolved_at: None,
            resolved_by: None,
          })
          .await
          .expect("conflict");
        let resp = resolve(&app, session_id, conflict.id, resolution, merged_md).await;
        assert!(
          resp.get("errors").is_none(),
          "ModifyVsDelete {resolution} must succeed: {resp}"
        );
        assert!(snapshot_markdown(&pool, doc_id).await.contains(expected_body_snippet));

        let followup = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
        assert_eq!(followup["status"], "Completed");
        assert_eq!(followup["docsCreated"], 1, "ModifyVsDelete {resolution} must recreate file via CreateInGit");
        assert_eq!(followup["conflictsFound"], 0);
        conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
        let recreated = std::fs::read_to_string(work_clone.path().join(mixed_path))
          .unwrap_or_else(|e| panic!("expected recreated mixed-case path `{mixed_path}` in Git: {e}"));
        assert!(
          recreated.contains(expected_body_snippet),
          "recreated Git file at `{mixed_path}` must contain `{expected_body_snippet}`: {recreated}"
        );
        let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
        let steady = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
        assert_eq!(steady["docsCreated"], 0);
        assert_eq!(steady["docsUpdated"], 0);
        assert_eq!(steady["conflictsFound"], 0);
        assert_eq!(
          conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
          head_before,
          "ModifyVsDelete {resolution} steady-state run must produce 0 commits"
        );
      }
    })
    .await;

    // ── 5. Baseline-identical BothModified + ManualMerge -> real PushToGit & 0-commit convergence ──
    Box::pin(async {
      let base_md = "# Baseline Identical\n\nOriginal baseline text.\n";
      let git_md = "# Baseline Identical\n\nGit modified text.\n";
      let bi_doc = helpers::create_doc(&pool, workspace_id, user_id).await;
      sqlx::query("UPDATE docs SET title = 'Baseline Identical' WHERE id = $1")
        .bind(bi_doc)
        .execute(&pool)
        .await
        .expect("set bi_doc title");
      let bi_payload = markdown_to_yjs("Baseline Identical", "# Baseline Identical\n\nMyoxus modified text.\n").expect("yjs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
      )
      .bind(bi_doc)
      .bind(workspace_id)
      .bind(bi_payload)
      .execute(&pool)
      .await
      .expect("bi snapshot");
      let bi_binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id: bi_doc,
          sync_id: Uuid::new_v4(),
          repo_path: "content/baseline-identical.md".to_string(),
          last_commit_oid: Some("6666666666666666666666666666666666666666".to_string()),
          content_hash: Some(content_hash(base_md)),
          structure_hash: None,
          baseline_repo_path: Some("content/baseline-identical.md".to_string()),
          baseline_myoxus_path: Some("content/baseline-identical.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("bi binding");
      store
        .upsert_baseline(&GitSyncBaseline {
          binding_id: bi_binding.id,
          content_hash: content_hash(base_md),
          commit_oid: "6666666666666666666666666666666666666666".to_string(),
          myoxus_updated_at: now,
          captured_at: now,
        })
        .await
        .expect("bi baseline");
      let bi_git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: bi_binding.sync_id,
          doc_id: bi_doc,
          workspace_id,
          title: "Baseline Identical".to_string(),
        },
        git_md,
      );
      std::fs::write(work_clone.path().join("content/baseline-identical.md"), &bi_git_file)
        .expect("write bi git file");
      conflict_git_cmd(work_clone.path(), &["add", "content/baseline-identical.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "add bi git edit"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let bi_conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(bi_binding.id),
          doc_id: bi_doc,
          repo_path: bi_binding.repo_path.clone(),
          conflict_type: ConflictType::BothModified,
          resolution: ConflictResolution::Open,
          base_content: Some(base_md.to_string()),
          myoxus_content: Some("# Baseline Identical\n\nMyoxus modified text.\n".to_string()),
          git_content: Some(bi_git_file),
          myoxus_repo_path: None,
          git_repo_path: None,
          baseline_repo_path: None,
          myoxus_hash: Some(content_hash("# Baseline Identical\n\nMyoxus modified text.\n")),
          git_hash: Some(content_hash(git_md)),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("bi conflict");
      let bi_resp = resolve(&app, session_id, bi_conflict.id, "ManualMerge", Some(base_md)).await;
      assert!(
        bi_resp.get("errors").is_none(),
        "baseline-identical ManualMerge must succeed: {bi_resp}"
      );

      let followup = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["docsUpdated"], 1, "baseline-identical ManualMerge must push to Git");
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      let pushed = std::fs::read_to_string(work_clone.path().join("content/baseline-identical.md"))
        .expect("read pushed bi file");
      assert!(
        pushed.contains("Original baseline text."),
        "Git remote must receive the baseline-identical ManualMerge body: {pushed}"
      );
      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady = run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url).await;
      assert_eq!(steady["docsUpdated"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before,
        "follow-up after baseline-identical ManualMerge must produce 0 commits"
      );
    })
    .await;
  })
  .catch_unwind()
  .await;

  helpers::cleanup_users(&pool, &[user_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn rename_vs_modify_manual_merge_and_null_or_reverted_myoxus_wins_converge_end_to_end() {
  use futures_util::FutureExt;
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionContext, resolve_document_conflict_with_prepared_git_repo,
  };
  use myoxus_api::git_sync_engine::locking;
  use myoxus_api::git_sync_engine::runner::RunnerConfig;
  use myoxus_application::doc::DocService;
  use myoxus_application::organizer::{
    CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService,
  };
  use myoxus_infrastructure::doc::SqlxDocStore;

  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, state) = helpers::setup_app_with_state().await;
  let (user_id, session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, user_id).await;
  helpers::create_workspace_root_doc(&pool, workspace_id, user_id).await;

  let outcome = std::panic::AssertUnwindSafe(async {
    let store = SqlxGitSyncStore::new(pool.clone());
    let organizer = OrganizerService::new(DocService::new(std::sync::Arc::new(SqlxDocStore::new(
      pool.clone(),
    ))));
    let now = Utc::now();

    let bare_dir = tempfile::TempDir::new().expect("bare tempdir");
    conflict_git_cmd(bare_dir.path(), &["init", "--bare", "--initial-branch=main"]);
    let bare_url = format!("file://{}", bare_dir.path().display());
    let profile_https_url = format!("https://example.test/myoxus/convergence-{workspace_id}.git");

    let work_clone = tempfile::TempDir::new().expect("work clone tempdir");
    conflict_git_cmd(work_clone.path(), &["init", "--initial-branch=main"]);
    conflict_git_cmd(work_clone.path(), &["config", "user.email", "test@myoxus.local"]);
    conflict_git_cmd(work_clone.path(), &["config", "user.name", "Myoxus Test"]);
    std::fs::create_dir_all(work_clone.path().join("content")).expect("mkdir content");
    std::fs::write(work_clone.path().join("content/.keep"), b"seed").expect("write keep");
    conflict_git_cmd(work_clone.path(), &["add", "."]);
    conflict_git_cmd(work_clone.path(), &["commit", "-m", "initial"]);
    conflict_git_cmd(work_clone.path(), &["remote", "add", "origin", &bare_url]);
    conflict_git_cmd(work_clone.path(), &["push", "-u", "origin", "main"]);

    let encrypted = myoxus_infrastructure::crypto::encrypt(
      &state.config.crypto.private_key,
      json!({ "token": "local-bare-token" }).to_string().as_bytes(),
    )
    .expect("encrypt cred");
    let mut profile = store
      .create_profile(&GitSyncProfile {
        id: Uuid::new_v4(),
        workspace_id,
        owner_id: user_id,
        repo_url: profile_https_url.clone(),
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
      .expect("create profile");
    let cred = store
      .create_credential(profile.id, AuthMethod::HttpsToken, "Bare token", &encrypted)
      .await
      .expect("create cred");
    sqlx::query("UPDATE git_sync_profiles SET credential_id = $2 WHERE id = $1")
      .bind(profile.id)
      .bind(cred.id)
      .execute(&pool)
      .await
      .expect("attach cred");
    profile.credential_id = Some(cred.id);

    let mirror_root = tempfile::TempDir::new().expect("mirror root");
    let locks = locking::new_locks();
    let blob_storage = ConflictTestBlobStorage::default();
    let runner_config = RunnerConfig {
      overview_service: state.workspace_overview_service(),
      repo_base_dir: mirror_root.path().to_path_buf(),
      crypto_key: state.config.crypto.private_key.clone(),
      min_free_disk_mb: 0,
      max_mirror_storage_mb: 0,
      lock_ttl_seconds: 60,
      lock_redis: std::sync::Arc::clone(state.lock_redis()),
      cache_redis: std::sync::Arc::clone(state.lock_redis()),
      mime_allowlist_admin: state.config.git_sync.mime_allowlist_admin.clone(),
      mime_blocklist_admin: state.config.git_sync.mime_blocklist_admin.clone(),
      mime_validation_mode: "strict".to_string(),
      ..RunnerConfig::default()
    };

    // ── 1. RenameVsModify + ManualMerge (Git moved -> Organizer adopts Git move, next sync pushes merged body to target_git_path) ──
    Box::pin(async {
      let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
      let ext_id = format!("GitMove_{}", &doc_id.simple().to_string()[..8]);
      sqlx::query("UPDATE docs SET title = 'AlphaNote', external_id = $2 WHERE id = $1")
        .bind(doc_id)
        .bind(&ext_id)
        .execute(&pool)
        .await
        .expect("set AlphaNote title + external_id");
      let base_md = "# AlphaNote\n\nBase body.\n";
      let myoxus_md = "# AlphaNote\n\nMyoxus modified body.\n";
      let merged_md = "# AlphaNote\n\nMerged body after Git move.\n";
      let payload = markdown_to_yjs("AlphaNote", myoxus_md).expect("yjs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(payload)
      .execute(&pool)
      .await
      .expect("snapshot");
      let binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id,
          sync_id: Uuid::new_v4(),
          repo_path: "content/alpha-note.md".to_string(),
          last_commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
          content_hash: Some(content_hash(base_md)),
          structure_hash: None,
          baseline_repo_path: Some("content/alpha-note.md".to_string()),
          baseline_myoxus_path: Some("content/alpha-note.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("binding");
      store
        .upsert_baseline(&GitSyncBaseline {
          binding_id: binding.id,
          content_hash: content_hash(base_md),
          commit_oid: "1111111111111111111111111111111111111111".to_string(),
          myoxus_updated_at: now,
          captured_at: now,
        })
        .await
        .expect("baseline");

      // Git moved file into `content/GitRenamed/alpha-note.md` with original base content.
      let git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: binding.sync_id,
          doc_id,
          workspace_id,
          title: "AlphaNote".to_string(),
        },
        base_md,
      );
      std::fs::create_dir_all(work_clone.path().join("content/GitRenamed")).expect("mkdir GitRenamed");
      std::fs::write(work_clone.path().join("content/GitRenamed/alpha-note.md"), &git_file)
        .expect("write git renamed file");
      conflict_git_cmd(work_clone.path(), &["add", "content/GitRenamed/alpha-note.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "git moved alpha-note"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(binding.id),
          doc_id,
          repo_path: "content/GitRenamed/alpha-note.md".to_string(),
          conflict_type: ConflictType::RenameVsModify,
          resolution: ConflictResolution::Open,
          base_content: Some(base_md.to_string()),
          myoxus_content: Some(myoxus_md.to_string()),
          git_content: Some(git_file),
          myoxus_repo_path: Some("content/alpha-note.md".to_string()),
          git_repo_path: Some("content/GitRenamed/alpha-note.md".to_string()),
          baseline_repo_path: Some("content/alpha-note.md".to_string()),
          myoxus_hash: Some(content_hash(myoxus_md)),
          git_hash: Some(content_hash(base_md)),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("create git-moved RenameVsModify conflict");

      let resp = resolve(&app, session_id, conflict.id, "ManualMerge", Some(merged_md)).await;
      assert!(
        resp.get("errors").is_none(),
        "Git-moved RenameVsModify ManualMerge must succeed: {resp}"
      );

      // Organizer must adopt Git's move into `GitRenamed`.
      let snap = organizer.snapshot(workspace_id).await.expect("organizer snapshot");
      let folder = snap
        .roots
        .iter()
        .find(|n| n.row.is_folder() && n.row.data == "GitRenamed")
        .expect("GitRenamed folder must be created in Organizer");
      assert!(
        folder
          .children
          .iter()
          .any(|n| !n.row.is_folder() && n.row.data == ext_id),
        "AlphaNote must be linked inside GitRenamed after Git-moved RenameVsModify ManualMerge"
      );
      let updated_binding = store.get_binding(binding.id).await.expect("reload binding");
      assert_eq!(updated_binding.repo_path, "content/GitRenamed/alpha-note.md");
      assert!(updated_binding.structure_hash.is_some());

      let followup =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["docsUpdated"], 1, "must push merged content to target_git_path");
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      let pushed = std::fs::read_to_string(work_clone.path().join("content/GitRenamed/alpha-note.md"))
        .expect("read pushed file at GitRenamed path");
      assert!(pushed.contains("Merged body after Git move."), "{pushed}");
      assert!(
        !work_clone.path().join("content/alpha-note.md").exists(),
        "old root path must not be recreated"
      );

      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(steady["docsUpdated"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before,
        "follow-up after Git-moved RenameVsModify ManualMerge must produce 0 commits"
      );
    })
    .await;

    // ── 2. RenameVsModify + ManualMerge (Myoxus moved -> Organizer preserved, next sync moves Git to Myoxus path) ──
    Box::pin(async {
      let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
      let ext_id = format!("MyoxusMove_{}", &doc_id.simple().to_string()[..8]);
      sqlx::query("UPDATE docs SET title = 'BetaNote', external_id = $2 WHERE id = $1")
        .bind(doc_id)
        .bind(&ext_id)
        .execute(&pool)
        .await
        .expect("set BetaNote title + external_id");
      let base_md = "# BetaNote\n\nBase beta.\n";
      let git_md = "# BetaNote\n\nGit edited beta.\n";
      let merged_md = "# BetaNote\n\nMerged body after Myoxus move.\n";
      let payload = markdown_to_yjs("BetaNote", base_md).expect("yjs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(payload)
      .execute(&pool)
      .await
      .expect("snapshot");

      organizer
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "myoxus-moved-folder".to_string(),
            parent_id: None,
            name: "MyoxusMoved".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create MyoxusMoved folder");
      organizer
        .create_link(
          workspace_id,
          CreateOrganizerLink {
            id: "beta-link".to_string(),
            parent_id: "myoxus-moved-folder".to_string(),
            link_type: OrganizerLinkType::Doc,
            target_id: ext_id.clone(),
            target_workspace_id: None,
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("link BetaNote into MyoxusMoved");

      let binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id,
          sync_id: Uuid::new_v4(),
          repo_path: "content/beta-note.md".to_string(),
          last_commit_oid: Some("2222222222222222222222222222222222222222".to_string()),
          content_hash: Some(content_hash(base_md)),
          structure_hash: None,
          baseline_repo_path: Some("content/beta-note.md".to_string()),
          baseline_myoxus_path: Some("content/beta-note.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("binding");
      store
        .upsert_baseline(&GitSyncBaseline {
          binding_id: binding.id,
          content_hash: content_hash(base_md),
          commit_oid: "2222222222222222222222222222222222222222".to_string(),
          myoxus_updated_at: now,
          captured_at: now,
        })
        .await
        .expect("baseline");

      // Git edited `content/beta-note.md` in place.
      let git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: binding.sync_id,
          doc_id,
          workspace_id,
          title: "BetaNote".to_string(),
        },
        git_md,
      );
      std::fs::write(work_clone.path().join("content/beta-note.md"), &git_file).expect("write git beta");
      conflict_git_cmd(work_clone.path(), &["add", "content/beta-note.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "git modified beta-note"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(binding.id),
          doc_id,
          repo_path: "content/beta-note.md".to_string(),
          conflict_type: ConflictType::RenameVsModify,
          resolution: ConflictResolution::Open,
          base_content: Some(base_md.to_string()),
          myoxus_content: Some(base_md.to_string()),
          git_content: Some(git_file),
          myoxus_repo_path: Some("content/myoxusmoved/beta-note.md".to_string()),
          git_repo_path: Some("content/beta-note.md".to_string()),
          baseline_repo_path: Some("content/beta-note.md".to_string()),
          myoxus_hash: Some(content_hash(base_md)),
          git_hash: Some(content_hash(git_md)),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("create myoxus-moved RenameVsModify conflict");

      let resp = resolve(&app, session_id, conflict.id, "ManualMerge", Some(merged_md)).await;
      assert!(
        resp.get("errors").is_none(),
        "Myoxus-moved RenameVsModify ManualMerge must succeed: {resp}"
      );

      // Organizer must preserve `MyoxusMoved` placement and baseline_myoxus_path must be `target_git_path`.
      let snap = organizer.snapshot(workspace_id).await.expect("organizer snapshot");
      let folder = snap
        .roots
        .iter()
        .find(|n| n.row.is_folder() && n.row.id == "myoxus-moved-folder")
        .expect("MyoxusMoved folder must remain");
      assert!(
        folder
          .children
          .iter()
          .any(|n| !n.row.is_folder() && n.row.data == ext_id),
        "BetaNote must stay inside MyoxusMoved after Myoxus-moved RenameVsModify ManualMerge"
      );
      let updated_binding = store.get_binding(binding.id).await.expect("reload binding");
      assert_eq!(
        updated_binding.baseline_myoxus_path.as_deref(),
        Some("content/beta-note.md")
      );

      let followup =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["docsUpdated"], 1, "must move Git to Myoxus path with merged content");
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      let moved = std::fs::read_to_string(work_clone.path().join("content/myoxusmoved/beta-note.md"))
        .expect("read moved beta-note at myoxusmoved path");
      let final_binding = store.get_binding(binding.id).await.expect("reload final binding");
      assert_eq!(final_binding.repo_path, "content/myoxusmoved/beta-note.md");
      assert!(moved.contains("Merged body after Myoxus move."), "{moved}");
      assert!(
        !work_clone.path().join("content/beta-note.md").exists(),
        "old Git path content/beta-note.md must be retired"
      );

      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(steady["docsUpdated"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before,
        "follow-up after Myoxus-moved RenameVsModify ManualMerge must produce 0 commits"
      );
    })
    .await;

    // ── 3. First-sync NULL-baseline BothModified + MyoxusWins -> PushToGit (no conflict loop) ──
    Box::pin(async {
      let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
      sqlx::query("UPDATE docs SET title = 'Null Base' WHERE id = $1")
        .bind(doc_id)
        .execute(&pool)
        .await
        .expect("set Null Base title");
      let myoxus_md = "# Null Base\n\nMyoxus first sync text.\n";
      let git_md = "# Null Base\n\nGit first sync text.\n";
      let payload = markdown_to_yjs("Null Base", myoxus_md).expect("yjs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(payload)
      .execute(&pool)
      .await
      .expect("snapshot");
      // Intentionally NO baseline row (baseline_content_hash = NULL).
      let binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id,
          sync_id: Uuid::new_v4(),
          repo_path: "content/null-base.md".to_string(),
          last_commit_oid: None,
          content_hash: None,
          structure_hash: None,
          baseline_repo_path: Some("content/null-base.md".to_string()),
          baseline_myoxus_path: Some("content/null-base.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("null-baseline binding");
      let git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: binding.sync_id,
          doc_id,
          workspace_id,
          title: "Null Base".to_string(),
        },
        git_md,
      );
      std::fs::write(work_clone.path().join("content/null-base.md"), &git_file).expect("write null-base");
      conflict_git_cmd(work_clone.path(), &["add", "content/null-base.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "add null-base git file"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(binding.id),
          doc_id,
          repo_path: "content/null-base.md".to_string(),
          conflict_type: ConflictType::BothModified,
          resolution: ConflictResolution::Open,
          base_content: None,
          myoxus_content: Some(myoxus_md.to_string()),
          git_content: Some(git_file),
          myoxus_repo_path: None,
          git_repo_path: None,
          baseline_repo_path: None,
          myoxus_hash: Some(content_hash(myoxus_md)),
          git_hash: Some(content_hash(git_md)),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("null-baseline conflict");

      let resp = resolve(&app, session_id, conflict.id, "MyoxusWins", None).await;
      assert!(
        resp.get("errors").is_none(),
        "NULL-baseline BothModified MyoxusWins must succeed: {resp}"
      );
      let persisted_baseline: Option<String> =
        sqlx::query_scalar("SELECT baseline_content_hash FROM git_sync_document_bindings WHERE id = $1")
          .bind(binding.id)
          .fetch_one(&pool)
          .await
          .expect("read baseline");
      assert_eq!(persisted_baseline.as_deref(), Some(content_hash(git_md).as_str()));

      let followup =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(followup["docsUpdated"], 1, "NULL-baseline MyoxusWins must push to Git");
      assert_eq!(followup["conflictsFound"], 0, "NULL-baseline MyoxusWins must not loop");
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      let pushed = std::fs::read_to_string(work_clone.path().join("content/null-base.md")).expect("read null-base");
      assert!(pushed.contains("Myoxus first sync text."), "{pushed}");

      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(steady["docsUpdated"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before
      );
    })
    .await;

    // ── 4. Reverted-to-baseline BothModified + MyoxusWins -> PushToGit (never drops into NoChange) ──
    Box::pin(async {
      let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
      sqlx::query("UPDATE docs SET title = 'Reverted Doc' WHERE id = $1")
        .bind(doc_id)
        .execute(&pool)
        .await
        .expect("set Reverted Doc title");
      let base_md = "# Reverted Doc\n\nOriginal baseline content.\n";
      let git_md = "# Reverted Doc\n\nGit diverged content.\n";
      // Myoxus snapshot was reverted back to the exact original baseline text!
      let payload = markdown_to_yjs("Reverted Doc", base_md).expect("yjs");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .bind(payload)
      .execute(&pool)
      .await
      .expect("snapshot");
      let binding = store
        .create_binding(&GitSyncBinding {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          workspace_id,
          doc_id,
          sync_id: Uuid::new_v4(),
          repo_path: "content/reverted-doc.md".to_string(),
          last_commit_oid: Some("3333333333333333333333333333333333333333".to_string()),
          content_hash: Some(content_hash(base_md)),
          structure_hash: None,
          baseline_repo_path: Some("content/reverted-doc.md".to_string()),
          baseline_myoxus_path: Some("content/reverted-doc.md".to_string()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          source_blob_key: None,
          tombstone: false,
          created_at: now,
          updated_at: now,
        })
        .await
        .expect("reverted binding");
      store
        .upsert_baseline(&GitSyncBaseline {
          binding_id: binding.id,
          content_hash: content_hash(base_md),
          commit_oid: "3333333333333333333333333333333333333333".to_string(),
          myoxus_updated_at: now,
          captured_at: now,
        })
        .await
        .expect("reverted baseline");
      let git_file = export::compose_markdown_file(
        &export::ExportFrontmatter {
          sync_id: binding.sync_id,
          doc_id,
          workspace_id,
          title: "Reverted Doc".to_string(),
        },
        git_md,
      );
      std::fs::write(work_clone.path().join("content/reverted-doc.md"), &git_file).expect("write reverted-doc");
      conflict_git_cmd(work_clone.path(), &["add", "content/reverted-doc.md"]);
      conflict_git_cmd(work_clone.path(), &["commit", "-m", "add reverted-doc git edit"]);
      conflict_git_cmd(work_clone.path(), &["push", "origin", "main"]);

      let conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: Some(binding.id),
          doc_id,
          repo_path: "content/reverted-doc.md".to_string(),
          conflict_type: ConflictType::BothModified,
          resolution: ConflictResolution::Open,
          base_content: Some(base_md.to_string()),
          myoxus_content: Some(base_md.to_string()),
          git_content: Some(git_file),
          myoxus_repo_path: None,
          git_repo_path: None,
          baseline_repo_path: None,
          myoxus_hash: Some(content_hash(base_md)),
          git_hash: Some(content_hash(git_md)),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
          created_at: now,
          resolved_at: None,
          resolved_by: None,
        })
        .await
        .expect("reverted conflict");

      let resp = resolve(&app, session_id, conflict.id, "MyoxusWins", None).await;
      assert!(
        resp.get("errors").is_none(),
        "reverted-to-baseline BothModified MyoxusWins must succeed: {resp}"
      );

      let followup =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(followup["status"], "Completed");
      assert_eq!(
        followup["docsUpdated"], 1,
        "reverted-to-baseline MyoxusWins must push original baseline to Git instead of NoChange"
      );
      assert_eq!(followup["conflictsFound"], 0);
      conflict_git_cmd(work_clone.path(), &["pull", "--rebase", "origin", "main"]);
      let pushed =
        std::fs::read_to_string(work_clone.path().join("content/reverted-doc.md")).expect("read reverted-doc");
      assert!(pushed.contains("Original baseline content."), "{pushed}");

      let head_before = conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]);
      let steady =
        run_real_followup_sync(&pool, &runner_config, &locks, &blob_storage, profile.id, &bare_url, &profile_https_url)
          .await;
      assert_eq!(steady["docsUpdated"], 0);
      assert_eq!(steady["conflictsFound"], 0);
      assert_eq!(
        conflict_git_cmd(bare_dir.path(), &["rev-parse", "refs/heads/main"]),
        head_before
      );
    })
    .await;

    // ── 5. Missing/deleted conflict.binding_id normalizes NotFound -> Ok(None) cleanly ──
    Box::pin(async {
      let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
      let stored_conflict = store
        .create_conflict(&GitSyncConflict {
          id: Uuid::new_v4(),
          profile_id: profile.id,
          binding_id: None,
          doc_id,
          repo_path: "content/stale-binding-id.md".to_string(),
          conflict_type: ConflictType::BothModified,
          resolution: ConflictResolution::Open,
          base_content: None,
          myoxus_content: Some("# Stale\n".to_string()),
          git_content: Some("# Stale\n".to_string()),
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
        .expect("seed conflict for missing binding_id check");
      // Simulate a binding deleted concurrently after the conflict snapshot was loaded.
      let mut stale_conflict = stored_conflict.clone();
      stale_conflict.binding_id = Some(Uuid::new_v4());
      let res_ctx = ConflictResolutionContext {
        store: &store,
        profile: &profile,
        resolved_by: user_id,
        blob_storage: None,
        config: None,
        policy: None,
        locks: None,
        lock_redis: None,
      };
      resolve_document_conflict_with_prepared_git_repo(
        &res_ctx,
        &stale_conflict,
        ConflictResolution::Dismissed,
        None,
        None,
        None,
      )
      .await
      .expect("missing binding_id must normalize NotFound -> Ok(None)");
    })
    .await;
  })
  .catch_unwind()
  .await;

  helpers::cleanup_users(&pool, &[user_id]).await;
  if let Err(panic) = outcome {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn binary_document_git_wins_propagates_non_not_found_load_error_without_overwriting_notes() {
  use myoxus_api::git_sync_engine::conflicts::{
    ConflictResolutionContext, ConflictResolutionError, resolve_document_conflict_with_prepared_git_repo,
  };
  use myoxus_application::git_sync::backend::{
    ChangedFile, GitAuth, GitError, GitPushReceipt, GitRemoteProbe, GitRepositoryPort,
  };
  use myoxus_application::git_sync::file_reconcile::blob_key_for_content;
  use myoxus_domain::git_sync::GitSyncSourceFormat;
  use sha2::{Digest, Sha256};
  use std::collections::HashMap;

  struct InMemorySingleFileGitRepo {
    files: HashMap<String, Vec<u8>>,
  }

  #[async_trait::async_trait]
  impl GitRepositoryPort for InMemorySingleFileGitRepo {
    async fn probe_remote(
      &self,
      _url: &str,
      _branch: Option<&str>,
      _auth: &GitAuth,
    ) -> Result<GitRemoteProbe, GitError> {
      Err(GitError::Internal("unused".into()))
    }
    async fn clone_repo(
      &self,
      _url: &str,
      _path: &std::path::Path,
      _branch: &str,
      _auth: &GitAuth,
    ) -> Result<(), GitError> {
      Ok(())
    }
    async fn open_repo(&self, _path: &std::path::Path) -> Result<(), GitError> {
      Ok(())
    }
    async fn fetch(&self, _auth: &GitAuth) -> Result<(), GitError> {
      Ok(())
    }
    async fn checkout_branch(&self, _branch: &str) -> Result<(), GitError> {
      Ok(())
    }
    async fn reset_to_remote(&self, _branch: &str) -> Result<String, GitError> {
      Ok("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string())
    }
    async fn head_oid(&self) -> Result<String, GitError> {
      Ok("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string())
    }
    async fn remote_branch_oid(&self, _branch: &str, _auth: &GitAuth) -> Result<String, GitError> {
      Ok("aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa".to_string())
    }
    async fn changed_files(&self, _from: Option<&str>, _to: Option<&str>) -> Result<Vec<ChangedFile>, GitError> {
      Ok(Vec::new())
    }
    async fn read_file(&self, path: &str) -> Result<Vec<u8>, GitError> {
      self
        .files
        .get(path)
        .cloned()
        .ok_or_else(|| GitError::NotFound(path.to_string()))
    }
    async fn write_file(&self, _path: &str, _content: &[u8]) -> Result<(), GitError> {
      Ok(())
    }
    async fn delete_file(&self, _path: &str) -> Result<(), GitError> {
      Ok(())
    }
    async fn rename_file(&self, _from: &str, _to: &str) -> Result<(), GitError> {
      Ok(())
    }
    async fn commit(&self, _message: &str, _author_name: &str, _author_email: &str) -> Result<String, GitError> {
      Ok("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb".to_string())
    }
    async fn push(&self, _branch: &str, _intended_oid: &str, _auth: &GitAuth) -> Result<GitPushReceipt, GitError> {
      Err(GitError::Internal("unused".into()))
    }
  }

  let (_app, pool, auth_store) = helpers::setup_app().await;
  let (user_id, _) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, user_id).await;
  let doc_id = helpers::create_doc(&pool, workspace_id, user_id).await;
  sqlx::query("UPDATE docs SET title = 'Quarterly Report' WHERE id = $1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("set doc title");

  let store = SqlxGitSyncStore::new(pool.clone());
  let now = Utc::now();
  let profile = store
    .create_profile(&GitSyncProfile {
      id: Uuid::new_v4(),
      workspace_id,
      owner_id: user_id,
      repo_url: "https://example.test/myoxus/binary-notes.git".to_string(),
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
    .expect("create profile");

  let pdf_v1 = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog >>\nendobj\n%%EOF\n".to_vec();
  let pdf_v2 = b"%PDF-1.4\n1 0 obj\n<< /Type /Catalog /Version /V2 >>\nendobj\n%%EOF\n".to_vec();
  let v1_hash = hex::encode(Sha256::digest(&pdf_v1));
  let v2_hash = hex::encode(Sha256::digest(&pdf_v2));
  let old_blob_key = blob_key_for_content(profile.id, &v1_hash);

  // Build an Attachment Page with companion user notes.
  let companion_note = "Keep these companion user notes intact across GitWins errors";
  let mut builder = yjs::YjsDocumentBuilder::new("Quarterly Report");
  builder.push_file_with_embed(
    &old_blob_key,
    "quarterly-report.pdf",
    "application/pdf",
    pdf_v1.len() as i64,
    true,
    Some("pdf"),
  );
  builder.push_paragraph(&[yjs::YjsTextSegment::plain(companion_note)]);
  let original_snapshot = builder.encode();
  sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 1, now())",
  )
  .bind(doc_id)
  .bind(workspace_id)
  .bind(&original_snapshot)
  .execute(&pool)
  .await
  .expect("seed attachment page snapshot");

  // Inject a corrupt pending Yjs update so `load_full_doc_with_revision_bounded` fails with
  // `AuthError::Storage(...)` (NOT `AuthError::NotFound`).
  sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 2)")
    .bind(doc_id)
    .bind(workspace_id)
    .bind(vec![0xffu8, 0xff, 0xff, 0xff, 0xff])
    .execute(&pool)
    .await
    .expect("seed corrupt pending update");

  let binding = store
    .create_binding(&GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      workspace_id,
      doc_id,
      sync_id: Uuid::new_v4(),
      repo_path: "content/quarterly-report.pdf".to_string(),
      last_commit_oid: Some("1111111111111111111111111111111111111111".to_string()),
      content_hash: Some(v1_hash.clone()),
      structure_hash: None,
      baseline_repo_path: Some("content/quarterly-report.pdf".to_string()),
      baseline_myoxus_path: Some("content/quarterly-report.pdf".to_string()),
      source_format: GitSyncSourceFormat::BinaryDocument,
      source_blob_key: Some(old_blob_key.clone()),
      tombstone: false,
      created_at: now,
      updated_at: now,
    })
    .await
    .expect("create binary_document binding");
  let conflict = store
    .create_conflict(&GitSyncConflict {
      id: Uuid::new_v4(),
      profile_id: profile.id,
      binding_id: Some(binding.id),
      doc_id,
      repo_path: binding.repo_path.clone(),
      conflict_type: ConflictType::BothModified,
      resolution: ConflictResolution::Open,
      base_content: None,
      myoxus_content: None,
      git_content: None,
      myoxus_repo_path: None,
      git_repo_path: Some(binding.repo_path.clone()),
      baseline_repo_path: Some(binding.repo_path.clone()),
      myoxus_hash: Some(v1_hash),
      git_hash: Some(v2_hash.clone()),
      source_format: GitSyncSourceFormat::BinaryDocument,
      created_at: now,
      resolved_at: None,
      resolved_by: None,
    })
    .await
    .expect("create binary_document conflict");

  let blob_storage = ConflictTestBlobStorage::default();
  let mock_git = InMemorySingleFileGitRepo {
    files: HashMap::from([("content/quarterly-report.pdf".to_string(), pdf_v2.clone())]),
  };
  let ctx = ConflictResolutionContext {
    store: &store,
    profile: &profile,
    resolved_by: user_id,
    blob_storage: Some(&blob_storage),
    config: None,
    policy: None,
    locks: None,
    lock_redis: None,
  };

  let err = resolve_document_conflict_with_prepared_git_repo(
    &ctx,
    &conflict,
    ConflictResolution::GitWins,
    None,
    Some(&mock_git),
    Some("2222222222222222222222222222222222222222"),
  )
  .await
  .expect_err("non-NotFound snapshot load error must fail closed instead of overwriting notes");
  assert!(
    matches!(err, ConflictResolutionError::Storage(_)),
    "expected Storage error propagating load failure, got {err:?}"
  );

  // Conflict remains open and snapshot + companion user notes remain completely untouched.
  assert_eq!(
    store
      .get_conflict(conflict.id)
      .await
      .expect("reload conflict")
      .resolution,
    ConflictResolution::Open
  );
  let snapshot_after_error: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_snapshots WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("reload snapshot after error");
  assert_eq!(
    snapshot_after_error, original_snapshot,
    "failed GitWins must never overwrite existing Attachment Page snapshot"
  );
  let md_after_error = yjs_to_markdown(&snapshot_after_error)
    .expect("decode yjs")
    .expect("markdown")
    .markdown;
  assert!(
    md_after_error.contains(companion_note),
    "companion user notes must remain intact after non-NotFound load failure: {md_after_error}"
  );

  // Removing the corrupt update lets GitWins patch in-place while preserving companion notes.
  sqlx::query("DELETE FROM doc_updates WHERE doc_id = $1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("remove corrupt update");
  resolve_document_conflict_with_prepared_git_repo(
    &ctx,
    &conflict,
    ConflictResolution::GitWins,
    None,
    Some(&mock_git),
    Some("2222222222222222222222222222222222222222"),
  )
  .await
  .expect("healthy snapshot must resolve cleanly via GitWins");
  let md_after_ok = snapshot_markdown(&pool, doc_id).await;
  assert!(
    md_after_ok.contains(companion_note),
    "successful GitWins must preserve companion user notes: {md_after_ok}"
  );
  let updated_binding = store.get_binding(binding.id).await.expect("reload binding");
  assert_eq!(updated_binding.content_hash.as_deref(), Some(v2_hash.as_str()));

  helpers::cleanup_users(&pool, &[user_id]).await;
}
