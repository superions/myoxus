// SPDX-License-Identifier: AGPL-3.0-or-later
//! P113-AUDIT — Invariant tests for the admin audit log.
//!
//! Each test asserts on the `admin_audit_log` DB state after a mutation.
//! Naming: `inv_audit_{nn}_{description}`.
//!
//! INV-AUDIT-02: user creation → `user.create` row in `admin_audit_log`
//! INV-AUDIT-03: user deletion → `user.delete` row in `admin_audit_log`
//! INV-AUDIT-04: config update → `config.*` row with category='config'
//! INV-AUDIT-05: audit rows are ordered newest-first by `adminAuditLog` resolver
//! INV-AUDIT-06: `adminAuditLog` filter by category returns only matching rows
//! INV-AUDIT-07: `banUser` → `user.disable` row in `admin_audit_log`
//! INV-AUDIT-08: sensitive config values are not stored in audit log plaintext

use crate::helpers;
use serde_json::json;
use sqlx::Row;
use uuid::Uuid;

// ─── INV-AUDIT-02 ────────────────────────────────────────────────────────────
// After createUser succeeds, a row with event_key='user.create' and
// category='user' must exist in admin_audit_log.

#[tokio::test]
async fn inv_audit02_user_create_records_event() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  let email = format!("audit02-{}@example.test", Uuid::new_v4().simple());
  let create_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"mutation CU($e: String!) { admin { createUser(input: { email: $e }) { id email } } }"#,
      "variables": { "e": &email }
    }),
  )
  .await;
  assert!(create_resp.get("errors").is_none(), "createUser failed: {create_resp}");
  let user_id = create_resp["data"]["admin"]["createUser"]["id"]
    .as_str()
    .unwrap()
    .to_owned();
  let user_uuid = Uuid::parse_str(&user_id).unwrap();
  // Assert: audit row exists
  let row = sqlx::query(
    "SELECT event_key, category, new_value FROM admin_audit_log WHERE target_id = $1 AND event_key = 'user.create' LIMIT 1",
  )
  .bind(user_uuid.to_string())
  .fetch_optional(&pool)
  .await
  .expect("DB query");
  let row = row.expect("INV-AUDIT-02: no user.create row in admin_audit_log");
  assert_eq!(
    row.get::<String, _>("event_key"),
    "user.create",
    "INV-AUDIT-02: wrong event_key"
  );
  assert_eq!(row.get::<String, _>("category"), "user", "INV-AUDIT-02: wrong category");
  // new_value should contain the email
  let new_val: serde_json::Value = row.get("new_value");
  assert!(
    new_val["email"].as_str().map(|s| s.contains(&email)).unwrap_or(false),
    "INV-AUDIT-02: email missing from new_value"
  );
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(user_uuid.to_string())
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_uuid)
    .execute(&pool)
    .await
    .ok();
}

// ─── INV-AUDIT-03 ────────────────────────────────────────────────────────────
// After deleteUser succeeds, a row with event_key='user.delete' must exist in
// admin_audit_log. Verifies audit is recorded even though the user row is gone.

#[tokio::test]
async fn inv_audit03_user_delete_records_event() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  // Create a throwaway user directly
  let user_id = helpers::create_user(&pool, "audit03_del", false).await;
  let delete_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"mutation DU($id: String!) { admin { deleteUser(id: $id) { success } } }"#,
      "variables": { "id": user_id.to_string() }
    }),
  )
  .await;
  assert!(delete_resp.get("errors").is_none(), "deleteUser failed: {delete_resp}");
  assert_eq!(
    delete_resp["data"]["admin"]["deleteUser"]["success"], true,
    "INV-AUDIT-03: success must be true"
  );
  // Assert: audit row with user.delete exists (target_id = user_id as string)
  let row = sqlx::query(
    "SELECT event_key, category FROM admin_audit_log WHERE target_id = $1 AND event_key = 'user.delete' LIMIT 1",
  )
  .bind(user_id.to_string())
  .fetch_optional(&pool)
  .await
  .expect("DB query");
  let row = row.expect("INV-AUDIT-03: no user.delete row in admin_audit_log");
  assert_eq!(
    row.get::<String, _>("event_key"),
    "user.delete",
    "INV-AUDIT-03: wrong event_key"
  );
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(user_id.to_string())
    .execute(&pool)
    .await
    .ok();
}

// ─── INV-AUDIT-04 ────────────────────────────────────────────────────────────
// After adminUpdateConfig mutation, a row with category='config' must exist in
// admin_audit_log for the updated key.

#[tokio::test]
async fn inv_audit04_config_update_recorded() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  // Update a non-sensitive config key
  let config_key = "server.name";
  let config_val = format!("audit04-{}", Uuid::new_v4().simple());
  let update_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"mutation UAC($updates: [UpdateAppConfigInput!]!) {
        admin { adminUpdateConfig(updates: $updates) { applied fieldErrors { path message } } }
      }"#,
      "variables": {
        "updates": [{ "module": "server", "key": "name", "value": &config_val }]
      }
    }),
  )
  .await;
  assert!(
    update_resp.get("errors").is_none(),
    "adminUpdateConfig failed: {update_resp}"
  );
  assert_eq!(
    update_resp["data"]["admin"]["adminUpdateConfig"]["applied"], true,
    "INV-AUDIT-04: config update must be applied, got: {update_resp}"
  );
  // Assert the exact audit row for this mutation. Matching the unique value
  // keeps the full integration wrapper from passing on unrelated config rows.
  let row = sqlx::query(
    "SELECT event_key, category, new_value
       FROM admin_audit_log
      WHERE target_id = $1
        AND event_key = $2
        AND category = 'config'
        AND new_value = to_jsonb($3::text)
      ORDER BY created_at DESC
      LIMIT 1",
  )
  .bind(config_key)
  .bind("config.server.name.update")
  .bind(&config_val)
  .fetch_optional(&pool)
  .await
  .expect("DB query");
  let row = row.expect("INV-AUDIT-04: no config audit row in admin_audit_log");
  assert_eq!(
    row.get::<String, _>("category"),
    "config",
    "INV-AUDIT-04: wrong category"
  );
  let event_key: String = row.get("event_key");
  assert!(
    event_key.starts_with("config."),
    "INV-AUDIT-04: event_key should start with 'config.', got {event_key}"
  );
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1 AND category = 'config'")
    .bind(config_key)
    .execute(&pool)
    .await
    .expect("clean config audit rows");
  sqlx::query("DELETE FROM app_configs WHERE id = 'server.name'")
    .execute(&pool)
    .await
    .expect("clean server name override");
}

// ─── INV-AUDIT-05 ────────────────────────────────────────────────────────────
// `adminAuditLog` resolver returns entries newest-first.

#[tokio::test]
async fn inv_audit05_resolver_returns_newest_first() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  // Seed two audit rows with known ordering
  let tag = Uuid::new_v4().simple().to_string();
  sqlx::query(
    "INSERT INTO admin_audit_log (id, event_key, category, created_at) VALUES ($1, $2, 'workspace', now() - interval '2 seconds'), ($3, $4, 'workspace', now())",
  )
  .bind(Uuid::new_v4())
  .bind(format!("audit05-old-{tag}"))
  .bind(Uuid::new_v4())
  .bind(format!("audit05-new-{tag}"))
  .execute(&pool)
  .await
  .expect("seed");
  // Query resolver — filter by eventKeyPrefix to isolate our rows
  let list_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"query AL($prefix: String!) { admin { adminAuditLog(filter: { eventKeyPrefix: $prefix }, limit: 10, offset: 0) { eventKey createdAt } } }"#,
      "variables": { "prefix": "audit05-" }
    }),
  )
  .await;
  assert!(list_resp.get("errors").is_none(), "adminAuditLog failed: {list_resp}");
  let entries = list_resp["data"]["admin"]["adminAuditLog"].as_array().expect("array");
  assert!(entries.len() >= 2, "INV-AUDIT-05: expected ≥2 entries");
  let first_key = entries[0]["eventKey"].as_str().unwrap();
  assert!(
    first_key.contains("new"),
    "INV-AUDIT-05: newest entry must come first, got {first_key}"
  );
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE event_key LIKE 'audit05-%'")
    .execute(&pool)
    .await
    .ok();
}

// ─── INV-AUDIT-06 ────────────────────────────────────────────────────────────
// `adminAuditLog` filter by `category` returns only rows of that category.

#[tokio::test]
async fn inv_audit06_filter_by_category_is_exclusive() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  let tag = Uuid::new_v4().simple().to_string();
  // Seed two distinct, currently valid categories.
  sqlx::query(
    "INSERT INTO admin_audit_log (id, event_key, category, created_at) VALUES ($1, $2, 'config', now()), ($3, $4, 'workspace', now())",
  )
  .bind(Uuid::new_v4())
  .bind(format!("audit06-config-{tag}"))
  .bind(Uuid::new_v4())
  .bind(format!("audit06-workspace-{tag}"))
  .execute(&pool)
  .await
  .expect("seed");
  // Query with category=config filter
  let resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"query AL { admin { adminAuditLog(filter: { category: "config" }, limit: 100, offset: 0) { category } } }"#
    }),
  )
  .await;
  assert!(resp.get("errors").is_none(), "adminAuditLog failed: {resp}");
  let entries = resp["data"]["admin"]["adminAuditLog"].as_array().expect("array");
  for entry in entries {
    assert_eq!(
      entry["category"].as_str().unwrap(),
      "config",
      "INV-AUDIT-06: category filter leaked non-config entries"
    );
  }
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE event_key LIKE 'audit06-%'")
    .execute(&pool)
    .await
    .ok();
}

// ─── INV-AUDIT-07 ────────────────────────────────────────────────────────────
// After banUser succeeds, a row with event_key='user.disable' must exist in
// admin_audit_log, and the user's status column must be 'disabled'.

#[tokio::test]
async fn inv_audit07_ban_user_records_disable_and_sets_status() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  let user_id = helpers::create_user(&pool, "audit07_ban", false).await;
  let ban_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"mutation BU($id: String!) { admin { banUser(id: $id) { id } } }"#,
      "variables": { "id": user_id.to_string() }
    }),
  )
  .await;
  assert!(ban_resp.get("errors").is_none(), "banUser failed: {ban_resp}");
  // Invariant A: DB status is 'disabled'
  let status: String = sqlx::query_scalar("SELECT status FROM users WHERE id = $1")
    .bind(user_id)
    .fetch_one(&pool)
    .await
    .expect("status query");
  assert_eq!(status, "disabled", "INV-AUDIT-07: user.status should be 'disabled'");
  // Invariant B: audit row exists
  let row = sqlx::query(
    "SELECT event_key, category FROM admin_audit_log WHERE target_id = $1 AND event_key = 'user.disable' LIMIT 1",
  )
  .bind(user_id.to_string())
  .fetch_optional(&pool)
  .await
  .expect("audit query");
  let _ = row.expect("INV-AUDIT-07: no user.disable row in admin_audit_log");
  // Cleanup
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(user_id.to_string())
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .ok();
}

// ─── INV-AUDIT-08 ────────────────────────────────────────────────────────────
// Config updates for sensitive keys (e.g. SMTP password) must not store
// the plaintext value in admin_audit_log.

#[tokio::test]
async fn inv_audit08_sensitive_config_not_stored_in_audit() {
  let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
  let (_admin_id, admin_session) = helpers::seed_admin(&pool, &auth_store).await;
  let secret_val = format!("supersecret-{}", Uuid::new_v4().simple());
  // mail.smtp_pass is sensitive.
  let update_resp = helpers::gql(
    &app,
    admin_session,
    json!({
      "query": r#"
        mutation UAC($v: String!) {
          admin {
            adminUpdateConfig(updates: [
              { module: "mail", key: "smtp_user", value: "audit-test-user" },
              { module: "mail", key: "smtp_pass", value: $v }
            ]) {
              applied
              fieldErrors { path message }
            }
          }
        }
      "#,
      "variables": { "v": &secret_val }
    }),
  )
  .await;
  assert!(
    update_resp.get("errors").is_none(),
    "sensitive update failed: {update_resp}"
  );
  assert_eq!(
    update_resp["data"]["admin"]["adminUpdateConfig"]["applied"], true,
    "valid paired SMTP credentials must be accepted: {update_resp}"
  );
  // No audit row may contain the raw secret.
  let count: i64 = sqlx::query_scalar("SELECT count(*) FROM admin_audit_log WHERE new_value::text LIKE $1")
    .bind(format!("%{secret_val}%"))
    .fetch_one(&pool)
    .await
    .expect("count query");
  assert_eq!(
    count, 0,
    "INV-AUDIT-08: secret value found in admin_audit_log.new_value — must be redacted"
  );
  // Cleanup — remove the audit and config rows for this key.
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = 'mail.smtp_pass'")
    .execute(&pool)
    .await
    .expect("cleanup sensitive audit row");
  sqlx::query("DELETE FROM app_configs WHERE id IN ('mail.smtp_user', 'mail.smtp_pass')")
    .execute(&pool)
    .await
    .expect("cleanup sensitive config row");
}

// ─── INV-AUDIT-09 ────────────────────────────────────────────────────────────
// RetentionService::clean_audit_logs skips when retention_days == 0 and purges
// only expired rows when retention_days > 0.

#[tokio::test]
async fn inv_audit09_retention_purges_only_expired_rows_and_skips_when_zero() {
  let (_app, pool, _auth_store) = helpers::setup_app_with_audit().await;
  let tag = format!("audit09-ret-{}", Uuid::new_v4().simple());
  let old_id = Uuid::new_v4();
  let recent_id = Uuid::new_v4();

  sqlx::query(
    "INSERT INTO admin_audit_log (id, event_key, category, created_at)
     VALUES ($1, $2, 'config', NOW() - interval '60 days'),
            ($3, $4, 'config', NOW() - interval '1 day')",
  )
  .bind(old_id)
  .bind(format!("{tag}-old"))
  .bind(recent_id)
  .bind(format!("{tag}-recent"))
  .execute(&pool)
  .await
  .expect("seed retention rows");

  let retention = myoxus_application::maintenance::RetentionService::new(std::sync::Arc::new(
    myoxus_infrastructure::maintenance::SqlxRetentionRepository::new(pool.clone()),
  ));

  // retention_days == 0 disables cleanup completely.
  let deleted_zero = retention.clean_audit_logs(0).await.expect("retention=0");
  assert_eq!(deleted_zero, 0, "retention_days=0 must never purge rows");
  let old_present: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM admin_audit_log WHERE id = $1)")
    .bind(old_id)
    .fetch_one(&pool)
    .await
    .expect("check old row");
  assert!(old_present, "old row must remain when retention_days=0");

  // retention_days == 30 purges the 60-day-old row while retaining the 1-day-old row.
  let deleted_thirty = retention.clean_audit_logs(30).await.expect("retention=30");
  assert!(deleted_thirty >= 1, "expected at least 1 expired audit row purged");

  let remaining: (bool, bool) = sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM admin_audit_log WHERE id = $1),
            EXISTS(SELECT 1 FROM admin_audit_log WHERE id = $2)",
  )
  .bind(old_id)
  .bind(recent_id)
  .fetch_one(&pool)
  .await
  .expect("check post-purge rows");
  assert_eq!(remaining, (false, true), "only expired row must be deleted");

  sqlx::query("DELETE FROM admin_audit_log WHERE id = ANY($1)")
    .bind(vec![old_id, recent_id])
    .execute(&pool)
    .await
    .expect("cleanup audit09 retention rows");
}

// ─── INV-AUDIT-10 ────────────────────────────────────────────────────────────
// Durable SIEM watermark delivers both AuditRecorder::record and transactional
// PgAuditLogStore::record_in_tx events with HMAC-SHA256 signing, recursive
// sensitive-leaf redaction, retryable 5xx handling, and production SSRF denial.

#[tokio::test]
async fn inv_audit10_siem_watermark_delivers_recorder_and_in_tx_with_hmac_redaction_retry_and_ssrf_guard() {
  use axum::{Router, body::Bytes, extract::State, http::HeaderMap, http::StatusCode, routing::post};
  use hmac::{Hmac, KeyInit, Mac};
  use myoxus_application::audit::{
    AUDIT_REDACTED_VALUE, AuditActor, AuditCategory, AuditEvent, AuditExportRecord, AuditRecorder, AuditSiemSinkPort,
  };
  use myoxus_domain::audit::AuditCursor;
  use myoxus_infrastructure::audit::{HttpAuditSiemSink, PgAuditLogStore};
  use myoxus_worker::{Job, JobError, JobHandler};
  use sha2::Sha256;
  use std::collections::HashMap;
  use std::sync::{
    Arc,
    atomic::{AtomicUsize, Ordering},
  };
  use tokio::sync::{Mutex, RwLock};

  let (_app, pool, _auth_store) = helpers::setup_app_with_audit().await;
  let tag = format!("audit10-siem-{}", Uuid::new_v4().simple());
  let store = Arc::new(PgAuditLogStore::new(pool.clone()));

  // Position watermark at the current tail so only events from this test are claimed.
  let previous_watermark = store.siem_watermark().await.expect("read watermark");
  let baseline_tail: Option<(chrono::DateTime<chrono::Utc>, Uuid)> =
    sqlx::query_as("SELECT created_at, id FROM admin_audit_log ORDER BY created_at DESC, id DESC LIMIT 1")
      .fetch_optional(&pool)
      .await
      .expect("query tail");
  store
    .set_siem_watermark(baseline_tail.map(|(created_at, id)| AuditCursor { created_at, id }))
    .await
    .expect("seed watermark");

  // 1. Write one event through AuditRecorder::record and one through transactional record_in_tx.
  let recorder = AuditRecorder::new(store.clone());
  let secret_a = format!("topsecret-a-{}", Uuid::new_v4().simple());
  let secret_b = format!("topsecret-b-{}", Uuid::new_v4().simple());
  recorder
    .record(AuditEvent::mutation(
      format!("{tag}.recorder"),
      AuditCategory::Auth,
      None,
      AuditActor::scim_token(Uuid::new_v4()),
      None,
      Some(json!({
        "secret": secret_a,
        "credential_type": "scim_token",
        "nested": { "apiKey": secret_b, "safeField": "visible-recorder" }
      })),
    ))
    .await;

  let mut tx = pool.begin().await.expect("begin tx");
  PgAuditLogStore::record_in_tx(
    &mut tx,
    &AuditEvent::mutation(
      format!("{tag}.in_tx"),
      AuditCategory::Config,
      None,
      AuditActor::system(),
      None,
      Some(json!({ "password": "raw-tx-password", "safeTx": "visible-in-tx" })),
    ),
  )
  .await
  .expect("record_in_tx");
  tx.commit().await.expect("commit tx");

  // 2. Claim committed batch past watermark.
  let captured_entries: Arc<Mutex<Vec<myoxus_domain::audit::AuditEntry>>> = Arc::new(Mutex::new(Vec::new()));
  let sink_entries = captured_entries.clone();
  let drained = store
    .drain_siem_batch(100, |entries| {
      let sink_entries = sink_entries.clone();
      async move {
        sink_entries.lock().await.extend(entries);
        Ok(())
      }
    })
    .await
    .expect("drain_siem_batch");
  assert!(drained >= 2, "expected both recorder and in_tx rows to drain");

  let entries = captured_entries.lock().await.clone();
  let test_records: Vec<AuditExportRecord> = entries
    .iter()
    .filter(|e| e.event_key.starts_with(&tag))
    .map(AuditExportRecord::from)
    .collect();
  assert_eq!(
    test_records.len(),
    2,
    "watermark batch must include both AuditRecorder and record_in_tx rows"
  );

  // 3. Spin up local mock SIEM receiver returning 503 once, then 200.
  #[derive(Clone)]
  struct ReceiverState {
    attempts: Arc<AtomicUsize>,
    received: Arc<Mutex<Vec<(String, String, String, Vec<u8>)>>>,
  }
  let receiver_state = ReceiverState {
    attempts: Arc::new(AtomicUsize::new(0)),
    received: Arc::new(Mutex::new(Vec::new())),
  };
  let app_rx = Router::new()
    .route(
      "/siem",
      post(
        |State(st): State<ReceiverState>, headers: HeaderMap, body: Bytes| async move {
          let attempt = st.attempts.fetch_add(1, Ordering::SeqCst);
          if attempt == 0 {
            return StatusCode::SERVICE_UNAVAILABLE;
          }
          let ct = headers
            .get("content-type")
            .map(|v| v.to_str().expect("content-type ascii"))
            .unwrap_or("")
            .to_string();
          let ts = headers
            .get("x-myoxus-timestamp")
            .map(|v| v.to_str().expect("timestamp ascii"))
            .unwrap_or("")
            .to_string();
          let sig = headers
            .get("x-myoxus-signature-256")
            .map(|v| v.to_str().expect("signature ascii"))
            .unwrap_or("")
            .to_string();
          st.received.lock().await.push((ct, ts, sig, body.to_vec()));
          StatusCode::OK
        },
      ),
    )
    .with_state(receiver_state.clone());

  let listener = tokio::net::TcpListener::bind("127.0.0.1:0")
    .await
    .expect("bind loopback SIEM mock");
  let addr = listener.local_addr().expect("local addr");
  let server_handle = tokio::spawn(async move {
    let _ = axum::serve(listener, app_rx).await;
  });

  let signing_secret = "siem-hmac-test-secret";
  let endpoint_url = format!("http://{addr}/siem");
  let base_config = Arc::new(myoxus_api::config::AppConfig::load().expect("load baseline config"));
  let overrides = Arc::new(RwLock::new(myoxus_api::config_reload::ConfigOverrides::new(
    HashMap::from([
      ("audit.siem.enabled".to_string(), json!(true)),
      ("audit.siem.endpoint".to_string(), json!(endpoint_url)),
      ("audit.siem.secret".to_string(), json!(signing_secret)),
      ("audit.siem.timeout_seconds".to_string(), json!(5)),
    ]),
  )));

  let payload = myoxus_api::runtime::workers::audit_siem::AuditSiemBatchJobPayload {
    delivery_id: format!("audit-siem:{tag}"),
    records: test_records,
  };
  let job = Job {
    id: format!("job-{tag}"),
    name: myoxus_api::runtime::workers::audit_siem::AUDIT_SIEM_DELIVER_JOB.to_string(),
    data: serde_json::to_value(&payload).expect("serialize job"),
    opts: myoxus_worker::JobOptions {
      max_attempts: 5,
      ..Default::default()
    },
    timestamp: chrono::Utc::now().timestamp_millis(),
    attempts_made: 0,
    finished_on: None,
    failed_reason: None,
    heartbeat: None,
    return_value: None,
    trace_context: None,
  };

  // Production SSRF sink MUST reject loopback & metadata addresses permanently.
  let prod_sink: Arc<dyn AuditSiemSinkPort> = Arc::new(HttpAuditSiemSink::new(None).expect("prod sink"));
  let prod_handler = myoxus_api::runtime::workers::audit_siem::AuditSiemQueueHandler {
    config: base_config.clone(),
    config_overrides: overrides.clone(),
    sink: prod_sink,
  };
  let ssrf_err = prod_handler
    .process(&job)
    .await
    .expect_err("production SIEM sink must reject loopback endpoint");
  assert!(
    matches!(ssrf_err, JobError::Permanent(_)),
    "SSRF denial must be permanent, got: {ssrf_err:?}"
  );

  // Test loopback sink proves retryable 503 -> 200 delivery with verified HMAC & redaction.
  let loopback_sink: Arc<dyn AuditSiemSinkPort> =
    Arc::new(HttpAuditSiemSink::new_allowing_loopback(None).expect("loopback sink"));
  let handler = myoxus_api::runtime::workers::audit_siem::AuditSiemQueueHandler {
    config: base_config,
    config_overrides: overrides,
    sink: loopback_sink,
  };
  let first_attempt = handler
    .process(&job)
    .await
    .expect_err("first attempt receiving 503 must fail retryably");
  assert!(
    matches!(first_attempt, JobError::Retryable(_)),
    "503 must be retryable, got: {first_attempt:?}"
  );
  let second_attempt = handler
    .process(&job)
    .await
    .expect("second attempt must succeed")
    .expect("result payload");
  assert_eq!(second_attempt["delivered"], 2);
  assert_eq!(second_attempt["status"], 200);

  let received = receiver_state.received.lock().await;
  assert_eq!(received.len(), 1);
  let (ct, ts, sig, body) = &received[0];
  assert_eq!(ct, "application/x-ndjson");
  assert!(!ts.is_empty());

  // Verify HMAC-SHA256 signature over "{ts}.{body}"
  let mut mac = Hmac::<Sha256>::new_from_slice(signing_secret.as_bytes()).expect("hmac");
  mac.update(ts.as_bytes());
  mac.update(b".");
  mac.update(body);
  let expected_sig = format!("sha256={}", hex::encode(mac.finalize().into_bytes()));
  assert_eq!(sig, &expected_sig, "HMAC-SHA256 signature mismatch");

  let body_text = String::from_utf8(body.clone()).expect("utf8 ndjson");
  assert!(!body_text.contains(&secret_a), "secret_a leaked into SIEM payload");
  assert!(!body_text.contains(&secret_b), "secret_b leaked into SIEM payload");
  assert!(
    !body_text.contains("raw-tx-password"),
    "tx password leaked into SIEM payload"
  );
  let lines: Vec<serde_json::Value> = body_text
    .lines()
    .map(|line| serde_json::from_str(line).expect("valid ndjson line"))
    .collect();
  assert_eq!(lines.len(), 2);
  assert_eq!(lines[0]["event_key"], format!("{tag}.recorder"));
  assert_eq!(lines[0]["new_value"]["secret"], AUDIT_REDACTED_VALUE);
  assert_eq!(lines[0]["new_value"]["nested"]["apiKey"], AUDIT_REDACTED_VALUE);
  assert_eq!(lines[0]["new_value"]["nested"]["safeField"], "visible-recorder");
  assert_eq!(lines[0]["new_value"]["credential_type"], "scim_token");
  assert_eq!(lines[1]["event_key"], format!("{tag}.in_tx"));
  assert_eq!(lines[1]["new_value"]["password"], AUDIT_REDACTED_VALUE);
  assert_eq!(lines[1]["new_value"]["safeTx"], "visible-in-tx");

  server_handle.abort();
  store
    .set_siem_watermark(previous_watermark)
    .await
    .expect("restore SIEM watermark");
  sqlx::query("DELETE FROM admin_audit_log WHERE event_key LIKE $1")
    .bind(format!("{tag}%"))
    .execute(&pool)
    .await
    .expect("cleanup audit10 SIEM rows");
}
