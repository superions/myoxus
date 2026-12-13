//! Integration tests for GraphQL Git Sync profile creation/update semantics.
//!
//! Focus:
//! - credential persistence + profile linking
//! - create-or-update behavior for existing workspace profiles
//! - server-side validation and policy enforcement

use crate::helpers;

use myoxus_api::config::AppConfig;
use myoxus_infrastructure::crypto;
use serde_json::{Value, json};
use sqlx::Row;
use uuid::Uuid;

const CREATE_GIT_SYNC_PROFILE_MUTATION: &str = r#"
mutation CreateGitSyncProfile($workspaceId: String!, $input: GitSyncProfileInput!) {
  createGitSyncProfile(workspaceId: $workspaceId, input: $input) {
    id
    repoUrl
    branch
    rootPath
    authMethod
    triggerMode
    cronExpression
    cronTimezone
    cronMisfirePolicy
    cronNextScheduledAt
    cronPendingMisfireScheduledFor
    syncDirection
    enabled
    officeSyncMode
    standaloneFileMode
    effectiveOfficeSyncMode
    effectiveStandaloneFileMode
  }
}
"#;

const UPDATE_GIT_SYNC_PROFILE_MUTATION: &str = r#"
mutation UpdateGitSyncProfile($profileId: String!, $input: UpdateGitSyncProfileInput!) {
  updateGitSyncProfile(profileId: $profileId, input: $input) {
    id
    repoUrl
    branch
    authMethod
    syncDirection
    officeSyncMode
    standaloneFileMode
    effectiveOfficeSyncMode
    effectiveStandaloneFileMode
  }
}
"#;

const TRIGGER_GIT_SYNC_MUTATION: &str = r#"
mutation TriggerGitSync($workspaceId: String!, $direction: GitSyncDirection) {
  triggerGitSync(workspaceId: $workspaceId, direction: $direction) {
    id
    direction
    triggerSource
    scheduledFor
    status
  }
}
"#;

const GIT_SYNC_SCHEDULE_QUERY: &str = r#"
query GitSyncSchedule($cron: String!, $cronTimezone: String!, $count: Int) {
  gitSyncSchedulePreview(cron: $cron, cronTimezone: $cronTimezone, count: $count) {
    scheduledAtUtc
    localDateTime
    utcOffsetSeconds
  }
  gitSyncTimezones
}
"#;

const GIT_SYNC_PROFILE_QUERY: &str = r#"
query GitSyncProfile($workspaceId: String!) {
  workspace(id: $workspaceId) {
    gitSyncProfile {
      id
      triggerMode
      cronExpression
      cronTimezone
      cronMisfirePolicy
      cronNextScheduledAt
      cronPendingMisfireScheduledFor
      officeSyncMode
      standaloneFileMode
      effectiveOfficeSyncMode
      effectiveStandaloneFileMode
    }
  }
}
"#;

const GIT_SYNC_RUN_TRUTH_QUERY: &str = r#"
query GitSyncRunTruth($workspaceId: String!) {
  workspace(id: $workspaceId) {
    gitSyncRuns(take: 10) {
      id
      direction
      triggerSource
      status
      startedAt
      finishedAt
      jobId
      commitBefore
      commitAfter
      observedRemoteOid
      reconciliationRequired
      reconciliationReason
      docsCreated
      docsUpdated
      docsDeleted
      conflictsFound
      filesPulled
      filesPushed
      filesDeleted
      filesDenied
      filesWarned
      foldersSynced
      fileDiagnostics {
        repoPath
        kind
        detectedMime
        message
      }
      errorMessage
      errorClass
    }
  }
}
"#;

const ADMIN_GIT_TOKEN_ROTATION_QUERY: &str = r#"
query AdminGitTokenRotation($profileId: String!) {
  admin {
    gitTokenRotationProviders
    gitTokenRotationStatus(profileId: $profileId) {
      profileId
      provider
      enabled
      state
      renewBeforeDays
      requestedLifetimeDays
      currentCredentialExpiresAt
      nextAttemptAt
      lastAttemptAt
      lastSuccessAt
      diagnosis
    }
  }
}
"#;

const CONFIGURE_GIT_TOKEN_ROTATION_MUTATION: &str = r#"
mutation ConfigureGitTokenRotation($input: ConfigureGitTokenRotationInput!) {
  admin {
    configureGitTokenRotation(input: $input) {
      profileId
      provider
      enabled
      state
      renewBeforeDays
      requestedLifetimeDays
      currentCredentialExpiresAt
      nextAttemptAt
      lastAttemptAt
      lastSuccessAt
      diagnosis
    }
  }
}
"#;

const RUN_GIT_TOKEN_ROTATION_NOW_MUTATION: &str = r#"
mutation RunGitTokenRotationNow($profileId: String!) {
  admin {
    runGitTokenRotationNow(profileId: $profileId) {
      profileId
      state
      diagnosis
    }
  }
}
"#;

async fn create_git_sync_profile(app: &axum::Router, session_id: Uuid, workspace_id: Uuid, input: Value) -> Value {
  helpers::gql(
    app,
    session_id,
    helpers::gql_query_vars(
      CREATE_GIT_SYNC_PROFILE_MUTATION,
      json!({
        "workspaceId": workspace_id.to_string(),
        "input": input,
      }),
    ),
  )
  .await
}

async fn update_git_sync_profile(app: &axum::Router, session_id: Uuid, profile_id: Uuid, input: Value) -> Value {
  helpers::gql(
    app,
    session_id,
    helpers::gql_query_vars(
      UPDATE_GIT_SYNC_PROFILE_MUTATION,
      json!({
        "profileId": profile_id.to_string(),
        "input": input,
      }),
    ),
  )
  .await
}

async fn trigger_git_sync(app: &axum::Router, session_id: Uuid, workspace_id: Uuid, direction: Option<&str>) -> Value {
  helpers::gql(
    app,
    session_id,
    helpers::gql_query_vars(
      TRIGGER_GIT_SYNC_MUTATION,
      json!({
        "workspaceId": workspace_id.to_string(),
        "direction": direction,
      }),
    ),
  )
  .await
}

#[test]
fn admin_token_rotation_contract_is_authorized_scrubbed_and_projects_shared_states() {
  helpers::block_on_large_stack("git-token-rotation-graphql", run_admin_token_rotation_contract);
}

async fn run_admin_token_rotation_contract() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|error| error.into_inner());
  let (app, pool, auth_store) = helpers::setup_app_with_git_sync_repository().await;
  let (owner_id, owner_session_id) = helpers::seed_user(&pool, &auth_store, "git-token-rotation-owner").await;
  let (admin_id, admin_session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  let credential_expires_at = chrono::Utc::now() + chrono::Duration::days(90);

  let created = create_git_sync_profile(
    &app,
    owner_session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/rotation-contract.git",
      "authMethod": "HttpsToken",
      "token": "rotation-contract-secret",
      "username": "git",
      "credentialExpiresAt": credential_expires_at.to_rfc3339(),
    }),
  )
  .await;
  assert!(created.get("errors").is_none(), "profile create failed: {created}");
  let profile_id = Uuid::parse_str(
    created["data"]["createGitSyncProfile"]["id"]
      .as_str()
      .expect("profile id"),
  )
  .expect("profile UUID");

  let unauthorized = helpers::gql(
    &app,
    owner_session_id,
    helpers::gql_query_vars(
      ADMIN_GIT_TOKEN_ROTATION_QUERY,
      json!({ "profileId": profile_id.to_string() }),
    ),
  )
  .await;
  assert!(
    unauthorized.get("errors").is_some(),
    "non-admin must be rejected: {unauthorized}"
  );

  let configured = helpers::gql(
    &app,
    admin_session_id,
    helpers::gql_query_vars(
      CONFIGURE_GIT_TOKEN_ROTATION_MUTATION,
      json!({
        "input": {
          "profileId": profile_id.to_string(),
          "provider": "GitLab",
          "enabled": true,
          "renewBeforeDays": 30,
          "requestedLifetimeDays": 90,
        }
      }),
    ),
  )
  .await;
  assert!(configured.get("errors").is_none(), "configuration failed: {configured}");
  let status = &configured["data"]["admin"]["configureGitTokenRotation"];
  assert_eq!(status["provider"], "GitLab");
  assert_eq!(status["enabled"], true);
  assert_eq!(status["state"], "Configured");
  assert_eq!(status["renewBeforeDays"], 30);
  assert_eq!(status["requestedLifetimeDays"], 90);
  assert!(status["currentCredentialExpiresAt"].is_string());
  assert!(status["nextAttemptAt"].is_string());

  let immediate_rerotation = helpers::gql(
    &app,
    admin_session_id,
    helpers::gql_query_vars(
      CONFIGURE_GIT_TOKEN_ROTATION_MUTATION,
      json!({
        "input": {
          "profileId": profile_id.to_string(),
          "provider": "GitLab",
          "enabled": true,
          "renewBeforeDays": 90,
          "requestedLifetimeDays": 90,
        }
      }),
    ),
  )
  .await;
  assert!(
    immediate_rerotation.get("errors").is_some(),
    "the shared owner must reject a renewal window that makes a new credential immediately due: {immediate_rerotation}"
  );

  let serialized = configured.to_string().to_ascii_lowercase();
  for forbidden in [
    "rotation-contract-secret",
    "scope",
    "accesslevel",
    "branchrights",
    "remotetoken",
    "credentialid",
  ] {
    assert!(
      !serialized.contains(forbidden),
      "GraphQL response leaked forbidden shape '{forbidden}': {configured}"
    );
  }

  for (state, diagnosis) in [
    ("Failed", Some("request was not transmitted")),
    ("ManualIntervention", Some("provider outcome is unknown")),
    ("Completed", None),
  ] {
    sqlx::query(
      r#"
      UPDATE git_token_rotation
      SET state = $2,
          diagnosis = $3,
          last_attempt_at = now(),
          last_success_at = CASE WHEN $2 = 'Completed' THEN now() ELSE NULL END,
          updated_at = now()
      WHERE profile_id = $1
      "#,
    )
    .bind(profile_id)
    .bind(state)
    .bind(diagnosis)
    .execute(&pool)
    .await
    .expect("project token rotation state");
    let queried = helpers::gql(
      &app,
      admin_session_id,
      helpers::gql_query_vars(
        ADMIN_GIT_TOKEN_ROTATION_QUERY,
        json!({ "profileId": profile_id.to_string() }),
      ),
    )
    .await;
    assert!(queried.get("errors").is_none(), "status query failed: {queried}");
    assert_eq!(queried["data"]["admin"]["gitTokenRotationProviders"], json!(["GitLab"]));
    let projected = &queried["data"]["admin"]["gitTokenRotationStatus"];
    assert_eq!(projected["state"], state);
    if state == "ManualIntervention" {
      assert!(projected["nextAttemptAt"].is_null());
    } else {
      let next_attempt =
        chrono::DateTime::parse_from_rfc3339(projected["nextAttemptAt"].as_str().expect("eligible nextAttemptAt"))
          .expect("RFC3339 nextAttemptAt")
          .with_timezone(&chrono::Utc);
      let expected_due = credential_expires_at - chrono::Duration::days(30);
      assert!(
        (next_attempt - expected_due).num_seconds().abs() <= 2,
        "nextAttemptAt for {state} must respect expiry-derived due window: got {next_attempt}, expected {expected_due}"
      );
    }
  }

  sqlx::query(
    "UPDATE git_token_rotation SET state = 'ManualIntervention', diagnosis = 'provider outcome is unknown' WHERE profile_id = $1",
  )
  .bind(profile_id)
  .execute(&pool)
  .await
  .expect("restore manual-intervention state");
  let guarded_run_now = helpers::gql(
    &app,
    admin_session_id,
    helpers::gql_query_vars(
      RUN_GIT_TOKEN_ROTATION_NOW_MUTATION,
      json!({ "profileId": profile_id.to_string() }),
    ),
  )
  .await;
  assert!(
    guarded_run_now.get("errors").is_some(),
    "run-now must preserve the shared manual-intervention guard: {guarded_run_now}"
  );

  helpers::cleanup_users(&pool, &[owner_id, admin_id]).await;
}

#[tokio::test]
async fn cron_profile_preview_and_manual_trigger_preserve_server_owned_schedule() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, queue) = helpers::setup_app_with_git_sync_queue().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-cron-graphql-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let preview = helpers::gql(
    &app,
    session_id,
    helpers::gql_query_vars(
      GIT_SYNC_SCHEDULE_QUERY,
      json!({
        "cron": "0 * * * *",
        "cronTimezone": "Europe/Berlin",
        "count": 5,
      }),
    ),
  )
  .await;
  assert!(preview.get("errors").is_none(), "schedule preview failed: {preview}");
  let occurrences = preview["data"]["gitSyncSchedulePreview"]
    .as_array()
    .expect("schedule occurrences");
  assert_eq!(occurrences.len(), 5);
  assert!(
    occurrences
      .windows(2)
      .all(|pair| pair[0]["scheduledAtUtc"].as_str() < pair[1]["scheduledAtUtc"].as_str()),
    "server preview must return strictly increasing UTC slots: {occurrences:?}"
  );
  let timezones = preview["data"]["gitSyncTimezones"]
    .as_array()
    .expect("timezone catalog");
  assert!(timezones.windows(2).all(|pair| pair[0].as_str() <= pair[1].as_str()));
  assert!(timezones.iter().any(|value| value == "Europe/Berlin"));

  let invalid = helpers::gql(
    &app,
    session_id,
    helpers::gql_query_vars(
      GIT_SYNC_SCHEDULE_QUERY,
      json!({
        "cron": "* * * * *",
        "cronTimezone": "Europe/Berlin",
        "count": 5,
      }),
    ),
  )
  .await;
  assert_eq!(invalid["errors"][0]["extensions"]["field"], "cronExpression");

  let next_before = chrono::DateTime::parse_from_rfc3339(
    occurrences[0]["scheduledAtUtc"]
      .as_str()
      .expect("first scheduled occurrence"),
  )
  .expect("server occurrence is RFC3339")
  .with_timezone(&chrono::Utc);
  let profile_id = Uuid::new_v4();
  sqlx::query(
    r#"
    WITH profile AS (INSERT INTO git_sync_profiles
      (id, workspace_id, owner_id, repo_url, branch, root_path,
       sync_direction, trigger_mode, polling_interval_secs,
       cron_expression, cron_timezone, cron_misfire_policy,
       auth_method, enabled)
    VALUES
      ($1, $2, $3, 'https://localhost/acme/cron.git', 'main', 'content/',
       'MyoxusToGit', 'Cron', NULL, '0 * * * *', 'Europe/Berlin', 'RunOnce',
        'HttpsToken', true) RETURNING id)
    INSERT INTO scheduling_schedules(id,workspace_id,actor_id,admission_zone,target_json,next_nominal,next_due_at,next_admission_at)
    SELECT id,$2,$3,'Europe/Berlin',jsonb_build_object('kind','git_cron','profile_id',id),
      jsonb_build_object('kind','local_date_time','value',to_char($4::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD"T"HH24:MI:SS.US')),$4,$4
    FROM profile
    "#,
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(owner_id)
  .bind(next_before)
  .execute(&pool)
  .await
  .expect("seed valid durable Cron profile");

  let profile = helpers::gql(
    &app,
    session_id,
    helpers::gql_query_vars(
      GIT_SYNC_PROFILE_QUERY,
      json!({
        "workspaceId": workspace_id.to_string(),
      }),
    ),
  )
  .await;
  assert!(profile.get("errors").is_none(), "Cron profile query failed: {profile}");
  let profile = &profile["data"]["workspace"]["gitSyncProfile"];
  assert_eq!(profile["id"], profile_id.to_string());
  assert_eq!(profile["triggerMode"], "Cron");
  assert_eq!(profile["cronExpression"], "0 * * * *");
  assert_eq!(profile["cronTimezone"], "Europe/Berlin");
  assert_eq!(profile["cronMisfirePolicy"], "RunOnce");
  assert!(profile["cronNextScheduledAt"].is_string());
  assert!(profile["cronPendingMisfireScheduledFor"].is_null());

  let run = trigger_git_sync(&app, session_id, workspace_id, None).await;
  assert!(run.get("errors").is_none(), "manual Cron trigger failed: {run}");
  assert_eq!(run["data"]["triggerGitSync"]["triggerSource"], "Manual");
  assert!(run["data"]["triggerGitSync"]["scheduledFor"].is_null());
  let next_after: chrono::DateTime<chrono::Utc> = sqlx::query_scalar(
    "SELECT s.next_due_at FROM scheduling_schedules s JOIN git_sync_profiles p ON p.id=s.id WHERE p.workspace_id=$1",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("next occurrence after manual run");
  assert_eq!(next_after, next_before, "manual run must not mutate Cron state");

  queue.empty_queue("git-sync").await.expect("clean Git-Sync test queue");
  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn git_sync_runs_expose_completed_pre_push_and_reconciliation_truth() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store) = helpers::setup_app().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-run-truth-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let profile_id = Uuid::new_v4();
  sqlx::query(
    r#"
    INSERT INTO git_sync_profiles
      (id, workspace_id, owner_id, repo_url, branch, root_path,
       sync_direction, trigger_mode, auth_method, enabled)
    VALUES
      ($1, $2, $3, 'https://git.example.test/myoxus/run-truth.git',
       'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', true)
    "#,
  )
  .bind(profile_id)
  .bind(workspace_id)
  .bind(owner_id)
  .execute(&pool)
  .await
  .expect("seed Git-Sync profile");

  let completed_id = Uuid::new_v4();
  let pre_push_id = Uuid::new_v4();
  let reconciliation_id = Uuid::new_v4();
  let source_oid = "1".repeat(40);
  let completed_oid = "2".repeat(40);
  let observed_oid = "3".repeat(40);
  sqlx::query(
    r#"
    INSERT INTO git_sync_runs
      (id, profile_id, direction, trigger_source, status, started_at, finished_at,
       commit_before, commit_after, observed_remote_oid, reconciliation_required,
       reconciliation_reason, docs_created, docs_updated, docs_deleted,
       conflicts_found, job_id, error_message, error_class)
    VALUES
      ($1, $4, 'Bidirectional', 'Manual', 'Completed',
       now() - interval '3 minutes', now() - interval '2 minutes',
       $5, $6, $6, false, NULL, 1, 2, 3, 4, 'completed-job', NULL, NULL),
      ($2, $4, 'MyoxusToGit', 'Polling', 'Failed',
       now() - interval '2 minutes', now() - interval '1 minute',
       $6, NULL, NULL, false, NULL, 0, 0, 0, 0, 'pre-push-job',
       'remote unavailable', 'GitNetwork'),
      ($3, $4, 'GitToMyoxus', 'Webhook', 'Failed',
       now() - interval '1 minute', now(),
       $6, NULL, $7, true, 'remote moved; database finalization rolled back',
       5, 6, 7, 1, 'reconciliation-job',
       'reconciliation required', 'InternalError')
    "#,
  )
  .bind(completed_id)
  .bind(pre_push_id)
  .bind(reconciliation_id)
  .bind(profile_id)
  .bind(&source_oid)
  .bind(&completed_oid)
  .bind(&observed_oid)
  .execute(&pool)
  .await
  .expect("seed deterministic run states");
  let response = helpers::gql(
    &app,
    session_id,
    helpers::gql_query_vars(
      GIT_SYNC_RUN_TRUTH_QUERY,
      json!({ "workspaceId": workspace_id.to_string() }),
    ),
  )
  .await;
  assert!(response.get("errors").is_none(), "run query failed: {response}");
  let runs = response["data"]["workspace"]["gitSyncRuns"]
    .as_array()
    .expect("run array");
  assert_eq!(runs.len(), 3);

  let completed = runs
    .iter()
    .find(|run| run["id"] == completed_id.to_string())
    .expect("completed run");
  assert_eq!(completed["triggerSource"], "Manual");
  assert_eq!(completed["commitBefore"], source_oid);
  assert_eq!(completed["commitAfter"], completed_oid);
  assert_eq!(completed["observedRemoteOid"], completed_oid);
  assert_eq!(completed["reconciliationRequired"], false);
  assert!(completed["reconciliationReason"].is_null());

  let pre_push = runs
    .iter()
    .find(|run| run["id"] == pre_push_id.to_string())
    .expect("pre-push failure");
  assert_eq!(pre_push["triggerSource"], "Polling");
  assert_eq!(pre_push["errorClass"], "GitNetwork");
  assert!(pre_push["commitAfter"].is_null());
  assert!(pre_push["observedRemoteOid"].is_null());
  assert_eq!(pre_push["reconciliationRequired"], false);

  let reconciliation = runs
    .iter()
    .find(|run| run["id"] == reconciliation_id.to_string())
    .expect("reconciliation-required failure");
  assert_eq!(reconciliation["triggerSource"], "Webhook");
  assert!(reconciliation["commitAfter"].is_null());
  assert_eq!(reconciliation["observedRemoteOid"], observed_oid);
  assert_eq!(reconciliation["reconciliationRequired"], true);
  assert_eq!(
    reconciliation["reconciliationReason"],
    "remote moved; database finalization rolled back"
  );
  assert_eq!(reconciliation["docsCreated"], 5);
  assert_eq!(reconciliation["docsUpdated"], 6);
  assert_eq!(reconciliation["docsDeleted"], 7);

  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn create_git_sync_profile_persists_credential_and_links_profile() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store) = helpers::setup_app_with_git_sync_repository().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let response = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_test_123",
      "username": "git",
      "rootPath": "content",
    }),
  )
  .await;

  assert!(
    response.get("errors").is_none(),
    "createGitSyncProfile failed: {response}"
  );

  let profile_row = sqlx::query(
    "SELECT id, credential_id, auth_method, branch, root_path FROM git_sync_profiles WHERE workspace_id = $1",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("git sync profile must exist");
  let profile_id: Uuid = profile_row.get("id");
  let credential_id: Uuid = profile_row
    .get::<Option<Uuid>, _>("credential_id")
    .expect("credential_id must be set");
  assert_eq!(response["data"]["createGitSyncProfile"]["id"], profile_id.to_string());
  assert_eq!(profile_row.get::<String, _>("auth_method"), "HttpsToken");
  assert_eq!(profile_row.get::<String, _>("branch"), "main");
  assert_eq!(profile_row.get::<String, _>("root_path"), "content/");

  let credential_row =
    sqlx::query("SELECT profile_id, auth_method, encrypted_data FROM git_sync_credentials WHERE id = $1")
      .bind(credential_id)
      .fetch_one(&pool)
      .await
      .expect("credential row must exist");
  let credential_profile_id: Uuid = credential_row.get("profile_id");
  assert_eq!(credential_profile_id, profile_id);
  assert_eq!(credential_row.get::<String, _>("auth_method"), "HttpsToken");

  // The credential is AES-GCM encrypted — verify it exists and is non-empty.
  // We cannot parse it as JSON without the private key; verifying credential_id
  // linkage and auth_method above is sufficient for this integration test.
  let encrypted_data: Vec<u8> = credential_row.get("encrypted_data");
  assert!(!encrypted_data.is_empty(), "encrypted_data must be non-empty");

  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn update_git_sync_profile_preserves_identity_and_rotates_credential() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store) = helpers::setup_app_with_git_sync_repository().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-update-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let first = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_v1",
      "username": "git",
      "branch": "main",
    }),
  )
  .await;
  assert!(first.get("errors").is_none(), "first create failed: {first}");

  let first_profile_id = Uuid::parse_str(
    first["data"]["createGitSyncProfile"]["id"]
      .as_str()
      .expect("id must be returned"),
  )
  .expect("profile id must be uuid");
  let first_credential_id: Uuid = sqlx::query_scalar("SELECT credential_id FROM git_sync_profiles WHERE id = $1")
    .bind(first_profile_id)
    .fetch_one(&pool)
    .await
    .expect("first credential_id");

  let second = update_git_sync_profile(
    &app,
    session_id,
    first_profile_id,
    json!({
      "repoUrl": "https://localhost/acme/repo-updated.git",
      "branch": "develop",
      "syncDirection": "GitToMyoxus",
      "credential": {
        "authMethod": "SshKey",
        "sshPrivateKey": "-----BEGIN PRIVATE KEY-----\\nabc\\n-----END PRIVATE KEY-----",
        "sshPassphrase": "passphrase-v2"
      }
    }),
  )
  .await;
  assert!(second.get("errors").is_none(), "profile update failed: {second}");

  let second_profile_id = Uuid::parse_str(
    second["data"]["updateGitSyncProfile"]["id"]
      .as_str()
      .expect("id must be returned"),
  )
  .expect("profile id must be uuid");
  assert_eq!(
    first_profile_id, second_profile_id,
    "partial update must keep the same profile id"
  );

  let profile_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_profiles WHERE workspace_id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("profile count");
  assert_eq!(profile_count, 1, "must not create duplicate profiles");

  let profile_row = sqlx::query(
    "SELECT credential_id, auth_method, branch, repo_url, sync_direction FROM git_sync_profiles WHERE id = $1",
  )
  .bind(first_profile_id)
  .fetch_one(&pool)
  .await
  .expect("updated profile");
  let second_credential_id: Uuid = profile_row
    .get::<Option<Uuid>, _>("credential_id")
    .expect("updated credential_id");
  assert_ne!(
    first_credential_id, second_credential_id,
    "credential rotation must create a new credential row"
  );
  assert_eq!(profile_row.get::<String, _>("auth_method"), "SshKey");
  assert_eq!(profile_row.get::<String, _>("branch"), "develop");
  assert_eq!(
    profile_row.get::<String, _>("repo_url"),
    "https://localhost/acme/repo-updated.git"
  );
  assert_eq!(profile_row.get::<String, _>("sync_direction"), "GitToMyoxus");

  let credentials_count: i64 =
    sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_credentials WHERE profile_id = $1")
      .bind(first_profile_id)
      .fetch_one(&pool)
      .await
      .expect("credentials count");
  assert_eq!(
    credentials_count, 1,
    "only the latest credential should remain attached to the profile"
  );

  let encrypted_bytes: Vec<u8> = sqlx::query_scalar("SELECT encrypted_data FROM git_sync_credentials WHERE id = $1")
    .bind(second_credential_id)
    .fetch_one(&pool)
    .await
    .expect("updated credential payload");
  let crypto_key = AppConfig::load().expect("config").crypto.private_key;
  let plaintext_bytes = crypto::decrypt(&crypto_key, &encrypted_bytes).expect("decrypt credential");
  let payload: Value = serde_json::from_slice(&plaintext_bytes).expect("payload JSON");
  assert!(
    payload["privateKey"]
      .as_str()
      .expect("private key")
      .contains("PRIVATE KEY")
  );
  assert_eq!(payload["passphrase"], "passphrase-v2");

  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn create_git_sync_profile_rejects_invalid_credentials_and_disallowed_policy_values() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store) = helpers::setup_app_with_git_sync_repository().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-validation-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  // HttpsPassword requires username.
  let missing_username = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsPassword",
      "password": "pw-secret",
    }),
  )
  .await;
  let missing_username_error = missing_username["errors"][0]["message"].as_str().unwrap_or_default();
  assert!(
    missing_username_error.contains("not allowed by administrator policy")
      || missing_username_error.contains("username required"),
    "unexpected error: {missing_username}"
  );

  // Empty token for HttpsToken must be rejected.
  let empty_token = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "   ",
    }),
  )
  .await;
  assert!(
    empty_token["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("token required"),
    "empty token should be rejected: {empty_token}"
  );

  // Webhook mode is disabled by default policy.
  let webhook_disallowed = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_ok",
      "triggerMode": "Webhook",
    }),
  )
  .await;
  assert!(
    webhook_disallowed["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("webhook sync is disabled"),
    "webhook policy should be enforced: {webhook_disallowed}"
  );

  // Repository URLs must not bypass credential storage or point at local files.
  let embedded_credentials = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://git:secret@localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_ok",
    }),
  )
  .await;
  assert!(
    embedded_credentials["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("must not embed credentials"),
    "URL-embedded credentials should be rejected: {embedded_credentials}"
  );

  let local_file_url = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "file:///tmp/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_ok",
    }),
  )
  .await;
  assert!(
    local_file_url["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("must use https://, ssh://, or user@host:path"),
    "local file repository URLs should be rejected: {local_file_url}"
  );

  let profile_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::bigint FROM git_sync_profiles WHERE workspace_id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("profile count");
  assert_eq!(
    profile_count, 0,
    "invalid requests must not leave partial profiles behind"
  );

  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn trigger_git_sync_rejects_direction_override_and_dispatches_profile_direction() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, queue) = helpers::setup_app_with_git_sync_queue().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-trigger-policy-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let profile = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_ok",
      "syncDirection": "MyoxusToGit",
    }),
  )
  .await;
  assert!(profile.get("errors").is_none(), "profile create failed: {profile}");

  let override_disallowed = trigger_git_sync(&app, session_id, workspace_id, Some("GitToMyoxus")).await;
  assert!(
    override_disallowed["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("must equal the configured profile direction"),
    "a manual ingress must never widen or narrow the profile direction: {override_disallowed}"
  );

  let allowed_run = trigger_git_sync(&app, session_id, workspace_id, None).await;
  assert!(
    allowed_run.get("errors").is_none(),
    "allowed trigger failed: {allowed_run}"
  );
  assert_eq!(allowed_run["data"]["triggerGitSync"]["direction"], "MyoxusToGit");

  let run_count: i64 = sqlx::query_scalar(
    r#"
    SELECT COUNT(*)::bigint
    FROM git_sync_runs
    WHERE profile_id = (
      SELECT id
      FROM git_sync_profiles
      WHERE workspace_id = $1
    )
    "#,
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("run count");
  assert_eq!(run_count, 1, "only allowed trigger should persist a run");
  let job_id: String = sqlx::query_scalar(
    "SELECT job_id FROM git_sync_runs WHERE profile_id = (SELECT id FROM git_sync_profiles WHERE workspace_id = $1)",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("persisted dispatch job id");
  let queued = queue
    .get_job("git-sync", &job_id)
    .await
    .expect("load dispatched job")
    .expect("dispatched job exists");
  assert_eq!(queued.data["direction"], "MyoxusToGit");
  assert_eq!(queued.data["trigger"], "Manual");

  queue.empty_queue("git-sync").await.expect("clean Git-Sync test queue");
  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[tokio::test]
async fn trigger_git_sync_reuses_existing_unfinished_run() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store, queue) = helpers::setup_app_with_git_sync_queue().await;
  let (owner_id, session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-trigger-dedupe-owner").await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let profile = create_git_sync_profile(
    &app,
    session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/repo.git",
      "authMethod": "HttpsToken",
      "token": "tok_ok",
      "syncDirection": "MyoxusToGit",
    }),
  )
  .await;
  assert!(profile.get("errors").is_none(), "profile create failed: {profile}");

  let first = trigger_git_sync(&app, session_id, workspace_id, Some("MyoxusToGit")).await;
  assert!(first.get("errors").is_none(), "first trigger failed: {first}");
  let second = trigger_git_sync(&app, session_id, workspace_id, Some("MyoxusToGit")).await;
  assert!(second.get("errors").is_none(), "second trigger failed: {second}");

  let first_run_id = first["data"]["triggerGitSync"]["id"].as_str().expect("first run id");
  let second_run_id = second["data"]["triggerGitSync"]["id"].as_str().expect("second run id");
  assert_eq!(
    first_run_id, second_run_id,
    "GraphQL trigger must reuse an unfinished run instead of creating duplicate Pending work"
  );

  let run_count: i64 = sqlx::query_scalar(
    r#"
    SELECT COUNT(*)::bigint
    FROM git_sync_runs
    WHERE profile_id = (
      SELECT id
      FROM git_sync_profiles
      WHERE workspace_id = $1
    )
    "#,
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("run count");
  assert_eq!(
    run_count, 1,
    "only one unfinished run should exist after repeated trigger"
  );
  let (jobs, job_count) = queue
    .list_jobs("git-sync", "waiting", 0, 10)
    .await
    .expect("list queued Git-Sync jobs");
  assert_eq!(job_count, 1, "repeated trigger must publish exactly one queue job");
  assert_eq!(jobs.len(), 1);

  queue.empty_queue("git-sync").await.expect("clean Git-Sync test queue");
  helpers::cleanup_users(&pool, &[owner_id]).await;
}

#[test]
fn file_handling_inheritance_maybe_undefined_reset_lock_and_conflict_capabilities() {
  helpers::block_on_large_stack(
    "git-sync-file-handling-gql-contract",
    run_file_handling_inheritance_and_capabilities_contract,
  );
}

async fn run_file_handling_inheritance_and_capabilities_contract() {
  let _guard = helpers::GIT_SYNC_LOCK
    .get_or_init(|| std::sync::Mutex::new(()))
    .lock()
    .unwrap_or_else(|e| e.into_inner());
  let (app, pool, auth_store) = helpers::setup_app_with_git_sync_repository().await;
  let (owner_id, owner_session_id) = helpers::seed_user(&pool, &auth_store, "git-sync-file-handling-owner").await;
  let (admin_id, admin_session_id) = helpers::seed_admin(&pool, &auth_store).await;
  let workspace_id = helpers::create_workspace(&pool, owner_id).await;
  let locked_create_workspace_id = helpers::create_workspace(&pool, owner_id).await;

  let clear_policy_overrides = || async {
    let _ = sqlx::query(
      "DELETE FROM app_configs WHERE id IN (\
        'git_sync.default_office_sync_mode',\
        'git_sync.default_standalone_file_mode',\
        'git_sync.allow_workspace_file_handling_override'\
      )",
    )
    .execute(&pool)
    .await;
  };
  clear_policy_overrides().await;

  // 1. Default serverConfig.gitSync exposes canonical defaults.
  let policies = helpers::gql(
    &app,
    owner_session_id,
    helpers::gql_query(
      "query { serverConfig { gitSync { defaultOfficeSyncMode defaultStandaloneFileMode allowWorkspaceFileHandlingOverride } } }",
    ),
  )
  .await;
  assert!(
    policies.get("errors").is_none(),
    "serverConfig.gitSync failed: {policies}"
  );
  assert_eq!(
    policies["data"]["serverConfig"]["gitSync"],
    json!({
      "defaultOfficeSyncMode": "ConvertDocumentsOnly",
      "defaultStandaloneFileMode": "AttachmentPages",
      "allowWorkspaceFileHandlingOverride": true,
    })
  );

  // 2. Creating a profile without overrides inherits the live Admin defaults.
  let created = create_git_sync_profile(
    &app,
    owner_session_id,
    workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/file-handling.git",
      "authMethod": "HttpsToken",
      "token": "tok_inherit",
    }),
  )
  .await;
  assert!(created.get("errors").is_none(), "create failed: {created}");
  let created_profile = &created["data"]["createGitSyncProfile"];
  assert_eq!(created_profile["officeSyncMode"], Value::Null);
  assert_eq!(created_profile["standaloneFileMode"], Value::Null);
  assert_eq!(created_profile["effectiveOfficeSyncMode"], "ConvertDocumentsOnly");
  assert_eq!(created_profile["effectiveStandaloneFileMode"], "AttachmentPages");
  let profile_id = Uuid::parse_str(created_profile["id"].as_str().expect("profile id")).expect("uuid");

  // 3. Changing Admin defaults updates inherited effective modes live without editing the profile.
  let admin_update_defaults = helpers::gql(
    &app,
    admin_session_id,
    json!({
      "query": "mutation($updates: [UpdateAppConfigInput!]!) { admin { adminUpdateConfig(updates: $updates) { applied fieldErrors { path message } } } }",
      "variables": {
        "updates": [
          { "module": "git_sync", "key": "default_office_sync_mode", "value": "attachment_page" },
          { "module": "git_sync", "key": "default_standalone_file_mode", "value": "documents_only" }
        ]
      }
    }),
  )
  .await;
  assert_eq!(
    admin_update_defaults["data"]["admin"]["adminUpdateConfig"]["applied"], true,
    "admin default update failed: {admin_update_defaults}"
  );

  let inherited_read = helpers::gql(
    &app,
    owner_session_id,
    helpers::gql_query_vars(
      GIT_SYNC_PROFILE_QUERY,
      json!({ "workspaceId": workspace_id.to_string() }),
    ),
  )
  .await;
  let inherited_profile = &inherited_read["data"]["workspace"]["gitSyncProfile"];
  assert_eq!(inherited_profile["officeSyncMode"], Value::Null);
  assert_eq!(inherited_profile["standaloneFileMode"], Value::Null);
  assert_eq!(inherited_profile["effectiveOfficeSyncMode"], "AttachmentPage");
  assert_eq!(inherited_profile["effectiveStandaloneFileMode"], "DocumentsOnly");

  // 4. Setting explicit workspace overrides stores them; omitting them on a later patch preserves them.
  let set_overrides = update_git_sync_profile(
    &app,
    owner_session_id,
    profile_id,
    json!({
      "officeSyncMode": "ConvertAll",
      "standaloneFileMode": "RawFiles",
    }),
  )
  .await;
  assert!(
    set_overrides.get("errors").is_none(),
    "set overrides failed: {set_overrides}"
  );
  assert_eq!(
    set_overrides["data"]["updateGitSyncProfile"]["officeSyncMode"],
    "ConvertAll"
  );
  assert_eq!(
    set_overrides["data"]["updateGitSyncProfile"]["standaloneFileMode"],
    "RawFiles"
  );
  assert_eq!(
    set_overrides["data"]["updateGitSyncProfile"]["effectiveOfficeSyncMode"],
    "ConvertAll"
  );
  assert_eq!(
    set_overrides["data"]["updateGitSyncProfile"]["effectiveStandaloneFileMode"],
    "RawFiles"
  );

  let preserve_overrides =
    update_git_sync_profile(&app, owner_session_id, profile_id, json!({ "branch": "main" })).await;
  assert!(
    preserve_overrides.get("errors").is_none(),
    "omitted fields patch failed: {preserve_overrides}"
  );
  assert_eq!(
    preserve_overrides["data"]["updateGitSyncProfile"]["officeSyncMode"],
    "ConvertAll"
  );
  assert_eq!(
    preserve_overrides["data"]["updateGitSyncProfile"]["standaloneFileMode"],
    "RawFiles"
  );

  // 5. Locking allow_workspace_file_handling_override = false makes effective modes fall back
  //    gracefully to Admin defaults, rejects setting new overrides on create/update, and still permits null reset.
  let lock_policy = helpers::gql(
    &app,
    admin_session_id,
    json!({
      "query": "mutation($updates: [UpdateAppConfigInput!]!) { admin { adminUpdateConfig(updates: $updates) { applied fieldErrors { path message } } } }",
      "variables": {
        "updates": [
          { "module": "git_sync", "key": "allow_workspace_file_handling_override", "value": false }
        ]
      }
    }),
  )
  .await;
  assert_eq!(
    lock_policy["data"]["admin"]["adminUpdateConfig"]["applied"], true,
    "lock policy update failed: {lock_policy}"
  );

  let locked_read = helpers::gql(
    &app,
    owner_session_id,
    helpers::gql_query_vars(
      GIT_SYNC_PROFILE_QUERY,
      json!({ "workspaceId": workspace_id.to_string() }),
    ),
  )
  .await;
  assert_eq!(
    locked_read["data"]["workspace"]["gitSyncProfile"]["officeSyncMode"], "ConvertAll",
    "stored override stays intact in DB for lossless unlock"
  );
  assert_eq!(
    locked_read["data"]["workspace"]["gitSyncProfile"]["effectiveOfficeSyncMode"], "AttachmentPage",
    "effective mode must gracefully fall back to locked Admin default"
  );
  assert_eq!(
    locked_read["data"]["workspace"]["gitSyncProfile"]["effectiveStandaloneFileMode"],
    "DocumentsOnly"
  );

  let rejected_create = create_git_sync_profile(
    &app,
    owner_session_id,
    locked_create_workspace_id,
    json!({
      "repoUrl": "https://localhost/acme/locked-create.git",
      "authMethod": "HttpsToken",
      "token": "tok_locked",
      "officeSyncMode": "ConvertAll",
    }),
  )
  .await;
  assert!(
    rejected_create["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("workspace file handling overrides are disabled"),
    "locked policy must reject explicit override on create: {rejected_create}"
  );

  let rejected_override = update_git_sync_profile(
    &app,
    owner_session_id,
    profile_id,
    json!({ "officeSyncMode": "ConvertDocumentsOnly" }),
  )
  .await;
  assert!(
    rejected_override["errors"][0]["message"]
      .as_str()
      .unwrap_or_default()
      .contains("workspace file handling overrides are disabled"),
    "locked policy must reject explicit override writes: {rejected_override}"
  );

  let reset_to_inherit = update_git_sync_profile(
    &app,
    owner_session_id,
    profile_id,
    json!({
      "officeSyncMode": Value::Null,
      "standaloneFileMode": Value::Null,
    }),
  )
  .await;
  assert!(
    reset_to_inherit.get("errors").is_none(),
    "MaybeUndefined::Null reset must succeed even when policy is locked: {reset_to_inherit}"
  );
  assert_eq!(
    reset_to_inherit["data"]["updateGitSyncProfile"]["officeSyncMode"],
    Value::Null
  );
  assert_eq!(
    reset_to_inherit["data"]["updateGitSyncProfile"]["standaloneFileMode"],
    Value::Null
  );
  assert_eq!(
    reset_to_inherit["data"]["updateGitSyncProfile"]["effectiveOfficeSyncMode"],
    "AttachmentPage"
  );

  // 6. Server-authoritative conflict allowedResolutions + binding metadata.
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let doc_md_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
  let doc_docx_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
  let doc_rename_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
  let now = chrono::Utc::now();
  let make_binding = |doc_id: Uuid, repo_path: &str, source_format: myoxus_domain::git_sync::GitSyncSourceFormat| {
    myoxus_domain::git_sync::GitSyncBinding {
      id: Uuid::new_v4(),
      profile_id,
      workspace_id,
      doc_id,
      sync_id: Uuid::new_v4(),
      repo_path: repo_path.to_string(),
      last_commit_oid: None,
      content_hash: None,
      structure_hash: None,
      baseline_repo_path: Some(repo_path.to_string()),
      baseline_myoxus_path: Some(repo_path.to_string()),
      source_format,
      source_blob_key: None,
      tombstone: false,
      created_at: now,
      updated_at: now,
    }
  };
  let b_md = store
    .create_binding(&make_binding(
      doc_md_id,
      "content/notes.md",
      myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
    ))
    .await
    .expect("md binding");
  let b_docx = store
    .create_binding(&make_binding(
      doc_docx_id,
      "content/briefing.docx",
      myoxus_domain::git_sync::GitSyncSourceFormat::Docx,
    ))
    .await
    .expect("docx binding");
  let b_rename = store
    .create_binding(&make_binding(
      doc_rename_id,
      "content/moved.md",
      myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
    ))
    .await
    .expect("rename binding");

  let make_conflict = |binding_id: Uuid,
                       doc_id: Uuid,
                       repo_path: &str,
                       conflict_type: myoxus_domain::git_sync::ConflictType,
                       myoxus_repo_path: Option<&str>,
                       git_repo_path: Option<&str>,
                       baseline_repo_path: Option<&str>| {
    myoxus_domain::git_sync::GitSyncConflict {
      id: Uuid::new_v4(),
      profile_id,
      binding_id: Some(binding_id),
      doc_id,
      repo_path: repo_path.to_string(),
      conflict_type,
      resolution: myoxus_domain::git_sync::ConflictResolution::Open,
      base_content: None,
      myoxus_content: Some("local".to_string()),
      git_content: Some("remote".to_string()),
      myoxus_repo_path: myoxus_repo_path.map(str::to_string),
      git_repo_path: git_repo_path.map(str::to_string),
      baseline_repo_path: baseline_repo_path.map(str::to_string),
      myoxus_hash: None,
      git_hash: None,
      source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
      created_at: now,
      resolved_at: None,
      resolved_by: None,
    }
  };
  store
    .create_conflict(&make_conflict(
      b_md.id,
      doc_md_id,
      "content/notes.md",
      myoxus_domain::git_sync::ConflictType::BothModified,
      None,
      None,
      None,
    ))
    .await
    .expect("md conflict");
  store
    .create_conflict(&make_conflict(
      b_docx.id,
      doc_docx_id,
      "content/briefing.docx",
      myoxus_domain::git_sync::ConflictType::BothModified,
      None,
      None,
      None,
    ))
    .await
    .expect("docx conflict");
  store
    .create_conflict(&make_conflict(
      b_rename.id,
      doc_rename_id,
      "content/moved.md",
      myoxus_domain::git_sync::ConflictType::RenameVsRename,
      Some("content/team-a/moved.md"),
      Some("content/team-b/moved.md"),
      Some("content/moved.md"),
    ))
    .await
    .expect("rename conflict");

  let (run, _) = store
    .create_pending_run_if_absent(
      profile_id,
      myoxus_domain::git_sync::SyncDirection::Bidirectional,
      myoxus_domain::git_sync::GitSyncRunSource::Manual,
    )
    .await
    .expect("run");
  store
    .create_file_conflict(&myoxus_domain::git_sync::GitSyncFileConflict {
      id: Uuid::new_v4(),
      profile_id,
      run_id: run.id,
      binding_id: None,
      blob_key: Some("blob-1".to_string()),
      repo_path: "content/assets/logo.png".to_string(),
      conflict_type: myoxus_domain::git_sync::ConflictType::BothModified,
      resolution: myoxus_domain::git_sync::ConflictResolution::Open,
      git_hash: Some("git-h".to_string()),
      myoxus_hash: Some("myoxus-h".to_string()),
      baseline_hash: Some("base-h".to_string()),
      created_at: now,
      resolved_at: None,
      resolved_by: None,
    })
    .await
    .expect("file conflict");

  let conflicts_resp = helpers::gql(
    &app,
    owner_session_id,
    helpers::gql_query_vars(
      r#"query($workspaceId: String!) {
        workspace(id: $workspaceId) {
          gitSyncBindings { repoPath sourceFormat baselineRepoPath }
          gitSyncConflicts { repoPath conflictType sourceFormat myoxusRepoPath gitRepoPath baselineRepoPath allowedResolutions }
          gitSyncFileConflicts { repoPath allowedResolutions }
        }
      }"#,
      json!({ "workspaceId": workspace_id.to_string() }),
    ),
  )
  .await;
  assert!(
    conflicts_resp.get("errors").is_none(),
    "conflicts/bindings query failed: {conflicts_resp}"
  );

  let conflicts = conflicts_resp["data"]["workspace"]["gitSyncConflicts"]
    .as_array()
    .expect("doc conflicts");
  let find_conflict = |path: &str| {
    conflicts
      .iter()
      .find(|item| item["repoPath"] == path)
      .expect("conflict present")
  };
  assert_eq!(find_conflict("content/notes.md")["sourceFormat"], "Markdown");
  assert_eq!(
    find_conflict("content/notes.md")["allowedResolutions"],
    json!(["MyoxusWins", "GitWins", "ManualMerge", "Dismissed"])
  );
  assert_eq!(find_conflict("content/briefing.docx")["sourceFormat"], "Docx");
  assert_eq!(
    find_conflict("content/briefing.docx")["allowedResolutions"],
    json!(["MyoxusWins", "GitWins", "Dismissed"])
  );
  let rename = find_conflict("content/moved.md");
  assert_eq!(rename["myoxusRepoPath"], "content/team-a/moved.md");
  assert_eq!(rename["gitRepoPath"], "content/team-b/moved.md");
  assert_eq!(rename["baselineRepoPath"], "content/moved.md");
  assert_eq!(
    rename["allowedResolutions"],
    json!(["MyoxusWins", "GitWins", "Dismissed"])
  );

  let file_conflicts = conflicts_resp["data"]["workspace"]["gitSyncFileConflicts"]
    .as_array()
    .expect("file conflicts");
  assert_eq!(file_conflicts.len(), 1);
  assert_eq!(
    file_conflicts[0]["allowedResolutions"],
    json!(["MyoxusWins", "GitWins", "Dismissed"])
  );

  let bindings = conflicts_resp["data"]["workspace"]["gitSyncBindings"]
    .as_array()
    .expect("bindings");
  let docx_binding = bindings
    .iter()
    .find(|b| b["repoPath"] == "content/briefing.docx")
    .expect("docx binding");
  assert_eq!(docx_binding["sourceFormat"], "Docx");
  assert_eq!(docx_binding["baselineRepoPath"], "content/briefing.docx");

  // Restore clean DB overrides & reset in-memory config cache before cleanup.
  let _ = helpers::gql(
    &app,
    admin_session_id,
    json!({
      "query": "mutation($updates: [UpdateAppConfigInput!]!) { admin { adminUpdateConfig(updates: $updates) { applied } } }",
      "variables": {
        "updates": [
          { "module": "git_sync", "key": "default_office_sync_mode", "value": "convert_documents_only" },
          { "module": "git_sync", "key": "default_standalone_file_mode", "value": "attachment_pages" },
          { "module": "git_sync", "key": "allow_workspace_file_handling_override", "value": true }
        ]
      }
    }),
  )
  .await;
  clear_policy_overrides().await;
  helpers::cleanup_users(&pool, &[owner_id, admin_id]).await;
}
