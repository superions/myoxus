//! Final-schema and repository invariants owned by the migration suite.
//!
//! Historical replay and per-version checksum assertions intentionally do not
//! live here: the active contract is baseline 1000 plus append-only forward
//! migrations. Unsupported pre-baseline release ledgers are rejected by
//! `migration_baseline`.

use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;

#[path = "migrations_idempotent/database_membership.rs"]
mod database_membership;
#[path = "migrations_idempotent/database_read_path.rs"]
mod database_read_path;

async fn setup_pool() -> PgPool {
  let url = std::env::var("TEST_DATABASE_URL")
    .or_else(|_| std::env::var("DATABASE_URL"))
    .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_string());
  PgPoolOptions::new()
    .max_connections(2)
    .acquire_timeout(std::time::Duration::from_secs(30))
    .connect(&url)
    .await
    .expect("test DB connection failed")
}

#[tokio::test]
async fn inv_mig01_sqlx_migrate_is_idempotent_across_invocations() {
  let pool = setup_pool().await;

  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("first migrate run");

  let count_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
    .fetch_one(&pool)
    .await
    .expect("count migrations after first run");

  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("second migrate run must succeed (idempotent runner)");

  let count_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM _sqlx_migrations")
    .fetch_one(&pool)
    .await
    .expect("count migrations after second run");
  assert_eq!(
    count_before, count_after,
    "second run must not insert new rows in _sqlx_migrations (idempotent contract)"
  );
  let mut tx = pool.begin().await.expect("isolated status constraint probe");
  let error = sqlx::query(
    "UPDATE document_status_value SET okf_status='invalid' WHERE id='3ca4f1d5-0aa3-4efd-bee0-cdefe321f30a'",
  )
  .execute(&mut *tx)
  .await
  .expect_err("database must reject unknown OKF mappings");
  assert_eq!(
    error.as_database_error().and_then(|error| error.constraint()),
    Some("document_status_value_okf_status_check")
  );
  tx.rollback().await.expect("remove status constraint probe");
}

#[tokio::test]
async fn workspace_description_migration_enforces_the_empty_default_and_scalar_limit() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrate");
  let mut tx = pool.begin().await.expect("transaction");
  let user_id: Uuid =
    sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Description migration') RETURNING id")
      .bind(format!("description-migration-{}@test.invalid", Uuid::new_v4()))
      .fetch_one(&mut *tx)
      .await
      .expect("insert user");
  let workspace_id: Uuid = sqlx::query_scalar(
    "INSERT INTO workspaces (owner_user_id, name) VALUES ($1, 'Description migration') RETURNING id",
  )
  .bind(user_id)
  .fetch_one(&mut *tx)
  .await
  .expect("insert workspace");
  let description: String = sqlx::query_scalar("SELECT description FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await
    .expect("read default description");
  assert!(description.is_empty());

  let oversized = "😀".repeat(2001);
  let error = sqlx::query("UPDATE workspaces SET description = $2 WHERE id = $1")
    .bind(workspace_id)
    .bind(oversized)
    .execute(&mut *tx)
    .await
    .expect_err("database constraint must reject 2,001 Unicode scalars");
  assert_eq!(
    error.as_database_error().and_then(|error| error.constraint()),
    Some("workspaces_description_length")
  );
  tx.rollback().await.expect("rollback fixture");
}

#[tokio::test]
async fn inv_mig01_database_gantt_is_a_persistable_view_kind() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrate");

  let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Gantt migration') RETURNING id")
    .bind(format!("gantt-migration-{}@test.invalid", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .expect("insert user");
  let workspace_id: Uuid =
    sqlx::query_scalar("INSERT INTO workspaces (owner_user_id, name) VALUES ($1, 'Gantt migration') RETURNING id")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("insert workspace");
  let database_id: Uuid = sqlx::query_scalar(
    "INSERT INTO workspace_databases (workspace_id, title, created_by, updated_by) VALUES ($1, 'Gantt migration', $2, $2) RETURNING id",
  )
  .bind(workspace_id)
  .bind(user_id)
  .fetch_one(&pool)
  .await
  .expect("insert database");

  sqlx::query(
    "INSERT INTO workspace_database_views (database_id, name, view_kind, config_json, position) VALUES ($1, 'Gantt', 'gantt', '{\"kind\":\"gantt\"}'::jsonb, 0)",
  )
  .bind(database_id)
  .execute(&pool)
  .await
  .expect("Gantt view kind must pass the canonical constraint");
  let invalid = sqlx::query(
    "INSERT INTO workspace_database_views (database_id, name, view_kind, config_json, position) VALUES ($1, 'Unknown', 'unknown', '{\"kind\":\"unknown\"}'::jsonb, 1)",
  )
  .bind(database_id)
  .execute(&pool)
  .await;
  assert!(invalid.is_err(), "unknown view kinds must remain rejected");

  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .expect("delete Gantt migration workspace fixture");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("delete Gantt migration user fixture");
}

#[tokio::test]
async fn inv_mig01_v2_pdf_tables_present() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrate");
  let mut tx = pool.begin().await.expect("begin isolated PDF schema fixture");

  // --- seed minimal users and workspace -------------------------------------------------------
  let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'Test PDF') RETURNING id")
    .bind(format!("pdf-v2-test-{}@test.invalid", Uuid::new_v4()))
    .fetch_one(&mut *tx)
    .await
    .expect("insert user");

  let ws_id: Uuid =
    sqlx::query_scalar("INSERT INTO workspaces (owner_user_id, name) VALUES ($1, 'PDF V2 WS') RETURNING id")
      .bind(user_id)
      .fetch_one(&mut *tx)
      .await
      .expect("insert workspace");

  // --- pdf_templates --------------------------------------------------------------------------
  let tpl_id: Uuid = sqlx::query_scalar(
    r#"INSERT INTO pdf_templates (slug, name, version, schema_version, manifest, created_by)
       VALUES ($1, 'Test Template', '1.0.0', '2.0', '{"id":"test.tpl","schema_version":"2.0"}'::jsonb, $2)
       RETURNING id"#,
  )
  .bind(format!("test-tpl-{}", Uuid::new_v4()))
  .bind(user_id)
  .fetch_one(&mut *tx)
  .await
  .expect("insert pdf_templates");

  // --- pdf_template_files ---------------------------------------------------------------------
  sqlx::query(
    "INSERT INTO pdf_template_files (template_id, file_path, blob_key, content_hash)
     VALUES ($1, 'preamble.typ', 'pdf-templates/test/preamble.typ', 'abc123')",
  )
  .bind(tpl_id)
  .execute(&mut *tx)
  .await
  .expect("insert pdf_template_files");

  // Workspace creation may already assign the installed default template.
  sqlx::query("UPDATE pdf_workspace_template_assignments SET is_default = false WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .expect("prepare the test-owned default assignment");

  // --- pdf_workspace_template_assignments (first default) ------------------------------------
  sqlx::query(
    "INSERT INTO pdf_workspace_template_assignments (workspace_id, template_id, is_default, assigned_by)
     VALUES ($1, $2, true, $3)",
  )
  .bind(ws_id)
  .bind(tpl_id)
  .bind(user_id)
  .execute(&mut *tx)
  .await
  .expect("insert first assignment (default)");

  // --- split document branding and PDF export settings ---------------------------------------
  sqlx::query(
    "INSERT INTO document_brand_profiles (scope, workspace_id, footer_text, color_palette_key, updated_by)
     VALUES ('workspace', $1, 'Migration invariant footer', 'balanced', $2)",
  )
  .bind(ws_id)
  .bind(user_id)
  .execute(&mut *tx)
  .await
  .expect("insert document_brand_profiles");

  sqlx::query(
    "INSERT INTO pdf_export_settings (scope, workspace_id, default_template_id, ligatures_enabled, updated_by)
     VALUES ('workspace', $1, $2, true, $3)",
  )
  .bind(ws_id)
  .bind(tpl_id)
  .bind(user_id)
  .execute(&mut *tx)
  .await
  .expect("insert pdf_export_settings");

  let ligatures: bool = sqlx::query_scalar("SELECT ligatures_enabled FROM pdf_export_settings WHERE workspace_id = $1")
    .bind(ws_id)
    .fetch_one(&mut *tx)
    .await
    .expect("select pdf export settings");
  assert!(ligatures, "ligatures_enabled must default to true");

  // --- pdf_fonts ------------------------------------------------------------------------------
  let font_sha = format!("sha256-{}", Uuid::new_v4().simple());
  sqlx::query(
    "INSERT INTO pdf_fonts (family_name, style, weight, blob_key, sha256, license, uploaded_by)
     VALUES ('TestFont', 'Regular', 400, 'pdf-fonts/test.otf', $1, 'OFL-1.1', $2)",
  )
  .bind(&font_sha)
  .bind(user_id)
  .execute(&mut *tx)
  .await
  .expect("insert pdf_fonts");

  let status: String = sqlx::query_scalar("SELECT license_status FROM pdf_fonts WHERE sha256 = $1")
    .bind(&font_sha)
    .fetch_one(&mut *tx)
    .await
    .expect("select font");
  assert_eq!(status, "pending", "license_status must default to 'pending'");

  // --- partial unique index: second is_default=true for same workspace must fail -------------
  let tpl2_id: Uuid = sqlx::query_scalar(
    r#"INSERT INTO pdf_templates (slug, name, version, schema_version, manifest, created_by)
       VALUES ($1, 'Test Template 2', '1.0.0', '2.0', '{}'::jsonb, $2)
       RETURNING id"#,
  )
  .bind(format!("test-tpl-2-{}", Uuid::new_v4()))
  .bind(user_id)
  .fetch_one(&mut *tx)
  .await
  .expect("insert second template");

  let mut duplicate = sqlx::Acquire::begin(&mut tx)
    .await
    .expect("begin expected constraint failure");
  let dup_result = sqlx::query(
    "INSERT INTO pdf_workspace_template_assignments (workspace_id, template_id, is_default, assigned_by)
     VALUES ($1, $2, true, $3)",
  )
  .bind(ws_id)
  .bind(tpl2_id)
  .bind(user_id)
  .execute(&mut *duplicate)
  .await;

  duplicate
    .rollback()
    .await
    .expect("rollback expected duplicate assignment");
  assert_eq!(
    dup_result
      .as_ref()
      .err()
      .and_then(sqlx::Error::as_database_error)
      .and_then(|error| error.code())
      .as_deref(),
    Some("23505"),
    "inserting a second is_default=true row for the same workspace must violate uniq_default_per_ws"
  );

  // --- FK CASCADE: deleting workspace must remove split owner rows ----------------------------
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .expect("delete workspace");

  let brand_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_brand_profiles WHERE workspace_id = $1")
    .bind(ws_id)
    .fetch_one(&mut *tx)
    .await
    .expect("count document branding after cascade");
  assert_eq!(brand_count, 0, "CASCADE DELETE must remove document_brand_profiles row");

  let settings_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM pdf_export_settings WHERE workspace_id = $1")
    .bind(ws_id)
    .fetch_one(&mut *tx)
    .await
    .expect("count pdf export settings after cascade");
  assert_eq!(settings_count, 0, "CASCADE DELETE must remove pdf_export_settings row");

  let assign_count: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM pdf_workspace_template_assignments WHERE workspace_id = $1")
      .bind(ws_id)
      .fetch_one(&mut *tx)
      .await
      .expect("count assignments after cascade");
  assert_eq!(
    assign_count, 0,
    "CASCADE DELETE must remove pdf_workspace_template_assignments rows"
  );

  tx.rollback().await.expect("remove all PDF schema fixture data");
}

// ---------------------------------------------------------------------------
// P-PDF-TPL-01-08  inv_mig02_v2_idempotent
// ---------------------------------------------------------------------------
// A second migrate!().run() call must not insert additional rows into
// the canonical baseline ledger.
#[tokio::test]
async fn inv_mig01_v3_doc_version_tables_present() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrate");

  // Seed: user + workspace + doc
  let user_id: Uuid = sqlx::query_scalar("INSERT INTO users (email, name) VALUES ($1, 'DocVer Test') RETURNING id")
    .bind(format!("docver-mig-{}@test.invalid", Uuid::new_v4()))
    .fetch_one(&pool)
    .await
    .expect("insert user");

  let ws_id: Uuid =
    sqlx::query_scalar("INSERT INTO workspaces (owner_user_id, name) VALUES ($1, 'DocVer WS') RETURNING id")
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("insert workspace");

  let doc_id: Uuid =
    sqlx::query_scalar("INSERT INTO docs (workspace_id, title) VALUES ($1, 'DocVer Doc') RETURNING id")
      .bind(ws_id)
      .fetch_one(&pool)
      .await
      .expect("insert doc");

  // Seed: doc_history (id is BIGINT GENERATED ALWAYS AS IDENTITY)
  let history_id: i64 =
    sqlx::query_scalar("INSERT INTO doc_histories (doc_id, workspace_id, snapshot) VALUES ($1, $2, $3) RETURNING id")
      .bind(doc_id)
      .bind(ws_id)
      .bind(b"snapshot-bytes" as &[u8])
      .fetch_one(&pool)
      .await
      .expect("insert doc_history");

  // Insert a document_version row
  let version_id: Uuid = sqlx::query_scalar(
    r#"INSERT INTO document_version
       (doc_id, workspace_id, doc_history_id, label, created_by)
       VALUES ($1, $2, $3, 'v1.0', $4)
       RETURNING id"#,
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(history_id)
  .bind(user_id)
  .fetch_one(&pool)
  .await
  .expect("insert document_version");

  // Assert: SELECT confirms the row
  let found_label: String = sqlx::query_scalar("SELECT label FROM document_version WHERE id = $1")
    .bind(version_id)
    .fetch_one(&pool)
    .await
    .expect("select document_version");
  assert_eq!(found_label, "v1.0", "label must round-trip");

  // Assert: UNIQUE(doc_id, label) — second insert with same label must fail
  let dup_result = sqlx::query(
    "INSERT INTO document_version (doc_id, workspace_id, doc_history_id, label, created_by)
     VALUES ($1, $2, $3, 'v1.0', $4)",
  )
  .bind(doc_id)
  .bind(ws_id)
  .bind(history_id)
  .bind(user_id)
  .execute(&pool)
  .await;
  assert!(
    dup_result.is_err(),
    "UNIQUE(doc_id, label) must reject duplicate label for the same doc"
  );

  // Assert: CASCADE delete — delete the doc, document_version must be gone
  sqlx::query("DELETE FROM docs WHERE id = $1")
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("delete doc");

  let version_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM document_version WHERE doc_id = $1")
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("count versions after cascade");
  assert_eq!(version_count, 0, "CASCADE DELETE must remove document_version rows");

  // Assert: doc_histories row is also gone because the doc was deleted (its FK
  // to docs is ON DELETE CASCADE). The doc_version FK to doc_histories is
  // ON DELETE RESTRICT, but since we deleted the doc_version first (via the
  // doc CASCADE), the doc_histories row is now also gone via its own CASCADE.
  let history_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM doc_histories WHERE id = $1")
    .bind(history_id)
    .fetch_one(&pool)
    .await
    .expect("count histories after cascade");
  assert_eq!(
    history_count, 0,
    "doc_histories must also cascade-delete when doc is deleted"
  );

  // Cleanup
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .ok();
}

#[tokio::test]
async fn link_color_migration_preserves_custom_schemas_and_existing_overrides() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrate");
  let mut tx = pool.begin().await.expect("transaction");
  let id = Uuid::new_v4();
  sqlx::query("INSERT INTO color_schemas (id, slug, name, origin) VALUES ($1, $2, 'Link migration', 'custom')")
    .bind(id)
    .bind(format!("link-migration-{id}"))
    .execute(&mut *tx)
    .await
    .expect("custom schema");
  sqlx::query("INSERT INTO color_schema_values (schema_id, mode, token_key, value) VALUES ($1, 'light', 'accent-primary', '#123456'), ($1, 'dark', 'accent-primary', '#abcdef'), ($1, 'dark', 'link-default', '#fedcba')")
    .bind(id).execute(&mut *tx).await.expect("pre-migration values");
  for _ in 0..2 {
    sqlx::raw_sql(include_str!("../migrations/1010_theme_link_color.sql"))
      .execute(&mut *tx)
      .await
      .expect("backfill");
  }
  let values: Vec<(String, String)> = sqlx::query_as(
    "SELECT mode, value FROM color_schema_values WHERE schema_id = $1 AND token_key = 'link-default' ORDER BY mode",
  )
  .bind(id)
  .fetch_all(&mut *tx)
  .await
  .expect("links");
  assert_eq!(
    values,
    vec![("dark".into(), "#fedcba".into()), ("light".into(), "#123456".into())]
  );
  tx.rollback().await.expect("remove test schema");
}

#[tokio::test]
async fn inv_mig01_document_change_pending_tables_enforce_unique_windows_and_cascade() {
  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrate pending windows");
  let mut tx = pool.begin().await.expect("isolated pending schema fixture");
  let user = Uuid::new_v4();
  let workspace = Uuid::new_v4();
  let doc = Uuid::new_v4();
  let batch = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,name) VALUES($1,$2,'Migration batch')")
    .bind(user)
    .bind(format!("batch-{user}@myoxus.test"))
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("INSERT INTO workspaces(id,owner_user_id,name) VALUES($1,$2,'Pending window migration')")
    .bind(workspace)
    .bind(user)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by) VALUES($1,$2,$3,'Pending window',$4)")
    .bind(doc)
    .bind(workspace)
    .bind(doc.to_string())
    .bind(user)
    .execute(&mut *tx)
    .await
    .unwrap();
  let insert = "INSERT INTO document_change_batches(id,doc_id,workspace_id,started_at,last_changed_at,due_at,first_sequence,last_sequence) VALUES($1,$2,$3,now(),now(),now()+interval '10 minutes',1,1)";
  sqlx::query(insert)
    .bind(batch)
    .bind(doc)
    .bind(workspace)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO document_change_batch_actors(batch_id,user_id,first_sequence,last_sequence) VALUES($1,$2,1,1)",
  )
  .bind(batch)
  .bind(user)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("SAVEPOINT duplicate_window")
    .execute(&mut *tx)
    .await
    .unwrap();
  let duplicate = sqlx::query(insert)
    .bind(Uuid::new_v4())
    .bind(doc)
    .bind(workspace)
    .execute(&mut *tx)
    .await
    .expect_err("one active window per document");
  assert_eq!(
    duplicate.as_database_error().and_then(|error| error.code()).as_deref(),
    Some("23505")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT duplicate_window")
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("UPDATE document_change_batches SET sealed_at=now() WHERE id=$1")
    .bind(batch)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(insert)
    .bind(Uuid::new_v4())
    .bind(doc)
    .bind(workspace)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("DELETE FROM docs WHERE id=$1")
    .bind(doc)
    .execute(&mut *tx)
    .await
    .unwrap();
  let batches: i64 = sqlx::query_scalar("SELECT count(*) FROM document_change_batches WHERE doc_id=$1")
    .bind(doc)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
  let actors: i64 = sqlx::query_scalar("SELECT count(*) FROM document_change_batch_actors WHERE batch_id=$1")
    .bind(batch)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
  assert_eq!(batches, 0);
  assert_eq!(actors, 0);
  tx.rollback().await.expect("remove isolated pending schema fixture");
}

#[tokio::test]
async fn inv_mig01_text_doc_schema_triggers_and_accounting() {
  use futures_util::FutureExt;
  use myoxus_application::doc::DocService;
  use myoxus_application::workspace_content_operation::control::WorkspaceContentGraphSourcePort;
  use myoxus_application::workspace_content_operation::{
    WorkspaceContentOperationRequest, WorkspaceContentOperationSelection,
  };
  use myoxus_domain::workspace_content_operation::{
    WorkspaceContentOperationKind, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
  };
  use myoxus_infrastructure::doc::SqlxDocStore;
  use myoxus_infrastructure::workspace_content_operation::PgWorkspaceContentGraphSource;
  use std::sync::Arc;

  let pool = setup_pool().await;
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrate text doc schema");
  let mut tx = pool.begin().await.expect("isolated text doc schema fixture");

  let user_id = Uuid::new_v4();
  let ws_id = Uuid::new_v4();
  let other_ws_id = Uuid::new_v4();
  let userspace_doc_id = Uuid::new_v4();
  let text_doc_a = Uuid::new_v4();
  let text_doc_b = Uuid::new_v4();
  let text_doc_c = Uuid::new_v4();
  let workbook_doc_id = Uuid::new_v4();

  sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'TextDoc Migration')")
    .bind(user_id)
    .bind(format!("textdoc-mig-{user_id}@myoxus.test"))
    .execute(&mut *tx)
    .await
    .unwrap();
  for ws in [ws_id, other_ws_id] {
    sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'TextDoc WS')")
      .bind(ws)
      .bind(user_id)
      .execute(&mut *tx)
      .await
      .unwrap();
    sqlx::query("INSERT INTO workspace_storage_stats (workspace_id, snapshot_size, blob_size) VALUES ($1, 0, 0)")
      .bind(ws)
      .execute(&mut *tx)
      .await
      .unwrap();
  }
  sqlx::query(
    "INSERT INTO docs (id, userspace_owner_id, external_id, title, created_by)
     VALUES ($1, $2, $3, 'Userspace doc', $2)",
  )
  .bind(userspace_doc_id)
  .bind(user_id)
  .bind(userspace_doc_id.to_string())
  .execute(&mut *tx)
  .await
  .unwrap();

  // 1. docs_editor_kind_scope_check enforces workspace-scoped content/template docs.
  sqlx::query("SAVEPOINT sp_userspace_editor_kind")
    .execute(&mut *tx)
    .await
    .unwrap();
  let userspace_err = sqlx::query(
    "INSERT INTO docs (id, userspace_owner_id, external_id, title, editor_kind, created_by)
     VALUES ($1, $2, $3, 'Invalid userspace text doc', 'text_document', $2)",
  )
  .bind(Uuid::new_v4())
  .bind(user_id)
  .bind(Uuid::new_v4().to_string())
  .execute(&mut *tx)
  .await
  .expect_err("userspace doc must be rejected from editor_kind = text_document");
  assert_eq!(
    userspace_err.as_database_error().and_then(|e| e.constraint()),
    Some("docs_editor_kind_scope_check")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT sp_userspace_editor_kind")
    .execute(&mut *tx)
    .await
    .unwrap();

  for (doc_id, ws, editor_kind) in [
    (text_doc_a, ws_id, "text_document"),
    (text_doc_b, ws_id, "text_document"),
    (text_doc_c, ws_id, "text_document"),
    (workbook_doc_id, ws_id, "workbook"),
  ] {
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, editor_kind, created_by)
       VALUES ($1, $2, $3, 'Workspace doc', $4, $5)",
    )
    .bind(doc_id)
    .bind(ws)
    .bind(doc_id.to_string())
    .bind(editor_kind)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  }

  // 2. Deferred FK allows document_text_docs before document_text_doc_packages in same tx.
  let pkg_a1 = Uuid::new_v4();
  let pkg_a2 = Uuid::new_v4();
  let pkg_a3 = Uuid::new_v4();
  let pkg_b1 = Uuid::new_v4();
  let pkg_c1 = Uuid::new_v4();
  let pkg_c2 = Uuid::new_v4();
  let pkg_c3 = Uuid::new_v4();
  let pkg_c4 = Uuid::new_v4();
  let pkg_c5 = Uuid::new_v4();
  let sha = vec![0xABu8; 32];
  let shared_key = "text-doc-packages/shared-key";
  let unique_key_2 = "text-doc-packages/unique-key-2";
  let unique_key_3 = "text-doc-packages/unique-key-3";
  let unique_key_c1 = "text-doc-packages/unique-key-c1";
  let unique_key_c3 = "text-doc-packages/unique-key-c3";
  let unique_key_c5 = "text-doc-packages/unique-key-c5";

  sqlx::query(
    "INSERT INTO document_text_docs (doc_id, original_package_id, head_package_id, created_at, updated_at)
     VALUES ($1, $2, $2, now(), now())",
  )
  .bind(text_doc_a)
  .bind(pkg_a1)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 1000, 'docx', 'docx', now())",
  )
  .bind(text_doc_a)
  .bind(pkg_a1)
  .bind(shared_key)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();

  // BEFORE UPDATE immutability trigger on document_text_doc_packages.
  sqlx::query("SAVEPOINT sp_immutable").execute(&mut *tx).await.unwrap();
  let immutable_err =
    sqlx::query("UPDATE document_text_doc_packages SET package_bytes = 2000 WHERE doc_id = $1 AND package_id = $2")
      .bind(text_doc_a)
      .bind(pkg_a1)
      .execute(&mut *tx)
      .await
      .expect_err("document_text_doc_packages rows must be immutable");
  assert!(immutable_err.to_string().contains("immutable"));
  sqlx::query("ROLLBACK TO SAVEPOINT sp_immutable")
    .execute(&mut *tx)
    .await
    .unwrap();

  // docs.editor_kind is immutable and workspace_id cannot be cleared on a text_document.
  sqlx::query("SAVEPOINT sp_editor_kind_immutable")
    .execute(&mut *tx)
    .await
    .unwrap();
  let kind_err = sqlx::query("UPDATE docs SET editor_kind = 'standard' WHERE id = $1")
    .bind(text_doc_a)
    .execute(&mut *tx)
    .await
    .expect_err("docs.editor_kind must be immutable");
  assert!(kind_err.to_string().contains("immutable"));
  sqlx::query("ROLLBACK TO SAVEPOINT sp_editor_kind_immutable")
    .execute(&mut *tx)
    .await
    .unwrap();

  sqlx::query("SAVEPOINT sp_docs_clear_ws")
    .execute(&mut *tx)
    .await
    .unwrap();
  let docs_clear_err = sqlx::query("UPDATE docs SET workspace_id = NULL, userspace_owner_id = $1 WHERE id = $2")
    .bind(user_id)
    .bind(text_doc_a)
    .execute(&mut *tx)
    .await
    .expect_err("clearing docs.workspace_id for a text document must fail");
  assert_eq!(
    docs_clear_err.as_database_error().and_then(|e| e.constraint()),
    Some("docs_editor_kind_scope_check")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT sp_docs_clear_ws")
    .execute(&mut *tx)
    .await
    .unwrap();

  // 3. Composite FKs reject cross-kind satellite inserts on BOTH document_workbooks AND document_text_docs.
  let wb_rev = Uuid::new_v4();
  sqlx::query("INSERT INTO document_workbooks (doc_id, original_revision_id, head_revision_id) VALUES ($1, $2, $2)")
    .bind(workbook_doc_id)
    .bind(wb_rev)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(
    r#"INSERT INTO workbook_revisions (doc_id, revision_id, package, sheets, calculation, signed, created_at)
       VALUES ($1, $2, '\x01020304'::bytea, '[{"id":"00000000-0000-0000-0000-000000000001","name":"Sheet1"}]'::jsonb, '{}'::jsonb, false, now())"#,
  )
  .bind(workbook_doc_id)
  .bind(wb_rev)
  .execute(&mut *tx)
  .await
  .unwrap();

  sqlx::query("SAVEPOINT sp_excl_wb").execute(&mut *tx).await.unwrap();
  sqlx::query("INSERT INTO document_workbooks (doc_id, original_revision_id, head_revision_id) VALUES ($1, $2, $2)")
    .bind(text_doc_a)
    .bind(Uuid::new_v4())
    .execute(&mut *tx)
    .await
    .unwrap();
  let wb_err = sqlx::query("SET CONSTRAINTS document_workbooks_doc_id_editor_kind_fkey IMMEDIATE")
    .execute(&mut *tx)
    .await
    .expect_err("document_workbooks composite FK must reject text_document row");
  assert_eq!(
    wb_err.as_database_error().and_then(|e| e.constraint()),
    Some("document_workbooks_doc_id_editor_kind_fkey")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT sp_excl_wb")
    .execute(&mut *tx)
    .await
    .unwrap();

  sqlx::query("SAVEPOINT sp_excl_td").execute(&mut *tx).await.unwrap();
  sqlx::query(
    "INSERT INTO document_text_docs (doc_id, original_package_id, head_package_id, created_at, updated_at)
     VALUES ($1, $2, $2, now(), now())",
  )
  .bind(workbook_doc_id)
  .bind(Uuid::new_v4())
  .execute(&mut *tx)
  .await
  .unwrap();
  let td_err = sqlx::query("SET CONSTRAINTS document_text_docs_doc_id_editor_kind_fkey IMMEDIATE")
    .execute(&mut *tx)
    .await
    .expect_err("document_text_docs composite FK must reject workbook row");
  assert_eq!(
    td_err.as_database_error().and_then(|e| e.constraint()),
    Some("document_text_docs_doc_id_editor_kind_fkey")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT sp_excl_td")
    .execute(&mut *tx)
    .await
    .unwrap();

  // 4. workspace_snapshot_bytes counts unique object_keys once (even across zero-copy docs).
  sqlx::query(
    "INSERT INTO document_text_docs (doc_id, original_package_id, head_package_id, created_at, updated_at)
     VALUES ($1, $2, $2, now(), now())",
  )
  .bind(text_doc_b)
  .bind(pkg_b1)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 1000, 'docx', 'docx', now())",
  )
  .bind(text_doc_b)
  .bind(pkg_b1)
  .bind(shared_key)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  let ws_bytes: i64 = sqlx::query_scalar("SELECT workspace_snapshot_bytes($1)")
    .bind(ws_id)
    .fetch_one(&mut *tx)
    .await
    .unwrap();
  assert_eq!(
    ws_bytes,
    4 + 1000,
    "shared object_key must be counted once alongside workbook bytes"
  );

  // 5. release_text_doc_package retains shared object_key stats until last workspace reference leaves.
  sqlx::query(
    "UPDATE workspace_storage_stats SET snapshot_size = workspace_snapshot_bytes($1) WHERE workspace_id = $1",
  )
  .bind(ws_id)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 2500, 'docx', 'docx', now())",
  )
  .bind(text_doc_a)
  .bind(pkg_a2)
  .bind(unique_key_2)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + 2500 WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2, edited = true WHERE doc_id = $1")
    .bind(text_doc_a)
    .bind(pkg_a2)
    .execute(&mut *tx)
    .await
    .unwrap();
  // pkg_a1 is still original_package_id so it must remain.
  let pkg_a1_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM document_text_doc_packages WHERE doc_id = $1 AND package_id = $2)",
  )
  .bind(text_doc_a)
  .bind(pkg_a1)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert!(pkg_a1_exists);

  // Pin pkg_a2 in doc_histories + doc_history_blob_pins, then advance head to pkg_a3.
  let history_id: i64 = sqlx::query_scalar(
    "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, text_doc_package_id, text_doc_is_original)
     VALUES ($1, $2, '\x01'::bytea, $3, false) RETURNING id",
  )
  .bind(text_doc_a)
  .bind(ws_id)
  .bind(pkg_a2)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO doc_history_blob_pins (doc_id, history_id, blob_workspace_id, blob_key)
     VALUES ($1, $2, $3, 'img/pinned.png')",
  )
  .bind(text_doc_a)
  .bind(history_id)
  .bind(ws_id)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 3000, 'docx', 'docx', now())",
  )
  .bind(text_doc_a)
  .bind(pkg_a3)
  .bind(unique_key_3)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + 3000 WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2 WHERE doc_id = $1")
    .bind(text_doc_a)
    .bind(pkg_a3)
    .execute(&mut *tx)
    .await
    .unwrap();
  // pkg_a2 must stay pinned by doc_histories until the history row is deleted.
  let pkg_a2_pinned: bool = sqlx::query_scalar(
    "SELECT EXISTS (SELECT 1 FROM document_text_doc_packages WHERE doc_id = $1 AND package_id = $2)",
  )
  .bind(text_doc_a)
  .bind(pkg_a2)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert!(pkg_a2_pinned);

  sqlx::query("DELETE FROM doc_histories WHERE id = $1")
    .bind(history_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  let (pkg_a2_after, pin_count, stats_size, recomputed_size): (bool, i64, i64, i64) = sqlx::query_as(
    "SELECT
       EXISTS (SELECT 1 FROM document_text_doc_packages WHERE doc_id = $1 AND package_id = $2),
       (SELECT count(*) FROM doc_history_blob_pins WHERE history_id = $3),
       (SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $4),
       workspace_snapshot_bytes($4)",
  )
  .bind(text_doc_a)
  .bind(pkg_a2)
  .bind(history_id)
  .bind(ws_id)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert!(
    !pkg_a2_after,
    "unreferenced package must be removed after history delete"
  );
  assert_eq!(pin_count, 0, "blob pins must cascade on history delete");
  assert_eq!(stats_size, recomputed_size);
  assert_eq!(stats_size, 4 + 1000 + 3000);

  // Releasing a non-original package sharing `shared_key` deletes the package row without dropping stats.
  sqlx::query(
    "INSERT INTO document_text_docs (doc_id, original_package_id, head_package_id, created_at, updated_at)
     VALUES ($1, $2, $2, now(), now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c1)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 500, 'docx', 'docx', now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c1)
  .bind(unique_key_c1)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + 500 WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 1000, 'docx', 'docx', now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c2)
  .bind(shared_key)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2, edited = true WHERE doc_id = $1")
    .bind(text_doc_c)
    .bind(pkg_c2)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 700, 'docx', 'docx', now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c3)
  .bind(unique_key_c3)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + 700 WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2 WHERE doc_id = $1")
    .bind(text_doc_c)
    .bind(pkg_c3)
    .execute(&mut *tx)
    .await
    .unwrap();
  let (pkg_c2_exists, stats_shared, recomputed_shared): (bool, i64, i64) = sqlx::query_as(
    "SELECT
       EXISTS (SELECT 1 FROM document_text_doc_packages WHERE doc_id = $1 AND package_id = $2),
       (SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $3),
       workspace_snapshot_bytes($3)",
  )
  .bind(text_doc_c)
  .bind(pkg_c2)
  .bind(ws_id)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert!(
    !pkg_c2_exists,
    "released shared non-original package row must be deleted"
  );
  assert_eq!(stats_shared, recomputed_shared);
  assert_eq!(
    stats_shared,
    4 + 1000 + 3000 + 500 + 700,
    "shared object_key bytes stay accounted while other docs reference shared_key"
  );

  // Deleting docs cascades cleanly even with active doc_histories + text_doc_package_id + blob pins.
  let history_a3: i64 = sqlx::query_scalar(
    "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, text_doc_package_id, text_doc_is_original)
     VALUES ($1, $2, '\x02'::bytea, $3, false) RETURNING id",
  )
  .bind(text_doc_a)
  .bind(ws_id)
  .bind(pkg_a3)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO doc_history_blob_pins (doc_id, history_id, blob_workspace_id, blob_key)
     VALUES ($1, $2, $3, 'img/cascade.png')",
  )
  .bind(text_doc_a)
  .bind(history_a3)
  .bind(ws_id)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("DELETE FROM docs WHERE id = $1")
    .bind(text_doc_a)
    .execute(&mut *tx)
    .await
    .unwrap();
  let (remaining_a, remaining_histories_a, remaining_pins_a): (i64, i64, i64) = sqlx::query_as(
    "SELECT
       (SELECT count(*) FROM document_text_doc_packages WHERE doc_id = $1),
       (SELECT count(*) FROM doc_histories WHERE doc_id = $1),
       (SELECT count(*) FROM doc_history_blob_pins WHERE doc_id = $1 OR history_id = $2)",
  )
  .bind(text_doc_a)
  .bind(history_a3)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert_eq!(remaining_a, 0);
  assert_eq!(
    remaining_histories_a, 0,
    "doc_histories must cascade to 0 on docs delete"
  );
  assert_eq!(
    remaining_pins_a, 0,
    "doc_history_blob_pins must cascade to 0 on docs delete"
  );

  // Once the last workspace reference to `shared_key` leaves, snapshot_size drops by its bytes.
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 1000, 'docx', 'docx', now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c4)
  .bind(shared_key)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2 WHERE doc_id = $1")
    .bind(text_doc_c)
    .bind(pkg_c4)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("DELETE FROM docs WHERE id = $1")
    .bind(text_doc_b)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query(
    "UPDATE workspace_storage_stats SET snapshot_size = workspace_snapshot_bytes($1) WHERE workspace_id = $1",
  )
  .bind(ws_id)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO document_text_doc_packages
     (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
     VALUES ($1, $2, $3, $4, 200, 'docx', 'docx', now())",
  )
  .bind(text_doc_c)
  .bind(pkg_c5)
  .bind(unique_key_c5)
  .bind(&sha)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + 200 WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&mut *tx)
    .await
    .unwrap();
  sqlx::query("UPDATE document_text_docs SET head_package_id = $2 WHERE doc_id = $1")
    .bind(text_doc_c)
    .bind(pkg_c5)
    .execute(&mut *tx)
    .await
    .unwrap();
  let (pkg_c4_exists, stats_after_last, recomputed_after_last): (bool, i64, i64) = sqlx::query_as(
    "SELECT
       EXISTS (SELECT 1 FROM document_text_doc_packages WHERE doc_id = $1 AND package_id = $2),
       (SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $3),
       workspace_snapshot_bytes($3)",
  )
  .bind(text_doc_c)
  .bind(pkg_c4)
  .bind(ws_id)
  .fetch_one(&mut *tx)
  .await
  .unwrap();
  assert!(!pkg_c4_exists, "last shared_key package row must be deleted");
  assert_eq!(stats_after_last, recomputed_after_last);
  assert_eq!(
    stats_after_last,
    4 + 500 + 200,
    "snapshot_size must drop when last workspace reference to shared_key leaves"
  );

  // 6. Widened XWS staging & compensations checks accept 'text_doc_package'; mappings remains unchanged.
  let op_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO workspace_content_operations (id, idempotency_id, actor_id, kind, source_workspace_id, target_workspace_id, status, manifest_hash)
     VALUES ($1, $2, $3, 'copy', $4, $5, 'queued', repeat('a', 64))",
  )
  .bind(op_id)
  .bind(Uuid::new_v4())
  .bind(user_id)
  .bind(ws_id)
  .bind(other_ws_id)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO workspace_content_operation_staging
     (operation_id, sequence, resource_workspace_id, resource_kind, resource_id, object_key, content_hash, size_bytes)
     VALUES ($1, 0, $2, 'text_doc_package', $3, $4, repeat('b', 64), 1000)",
  )
  .bind(op_id)
  .bind(ws_id)
  .bind(pkg_b1.to_string())
  .bind(shared_key)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query(
    "INSERT INTO workspace_content_operation_compensations
     (operation_id, sequence, kind, target_workspace_id, target_kind, target_id)
     VALUES ($1, 0, 'delete_text_doc_package', $2, 'text_doc_package', $3)",
  )
  .bind(op_id)
  .bind(other_ws_id)
  .bind(shared_key)
  .execute(&mut *tx)
  .await
  .unwrap();
  sqlx::query("SAVEPOINT sp_mappings_reject")
    .execute(&mut *tx)
    .await
    .unwrap();
  let mapping_err = sqlx::query(
    "INSERT INTO workspace_content_operation_mappings
     (operation_id, source_workspace_id, source_kind, source_id, target_workspace_id, target_kind, target_id)
     VALUES ($1, $2, 'text_doc_package', 's', $3, 'text_doc_package', 't')",
  )
  .bind(op_id)
  .bind(ws_id)
  .bind(other_ws_id)
  .execute(&mut *tx)
  .await
  .expect_err("workspace_content_operation_mappings must remain unchanged");
  assert_eq!(
    mapping_err.as_database_error().and_then(|e| e.constraint()),
    Some("workspace_content_operation_mappings_source_kind_check")
  );
  sqlx::query("ROLLBACK TO SAVEPOINT sp_mappings_reject")
    .execute(&mut *tx)
    .await
    .unwrap();

  tx.rollback().await.expect("remove isolated text doc schema fixture");

  // 7. XWS PgWorkspaceContentGraphSource admits TextDocument selections (`WD-04e`).
  let g_user = Uuid::new_v4();
  let g_src_ws = Uuid::new_v4();
  let g_dst_ws = Uuid::new_v4();
  let g_doc = Uuid::new_v4();
  let g_pkg = Uuid::new_v4();
  let g_ext = format!("textdoc-xws-{g_doc}");

  let result = std::panic::AssertUnwindSafe(async {
    sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'TextDoc XWS')")
      .bind(g_user)
      .bind(format!("textdoc-xws-{g_user}@myoxus.test"))
      .execute(&pool)
      .await
      .unwrap();
    for ws in [g_src_ws, g_dst_ws] {
      sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'TextDoc XWS WS')")
        .bind(ws)
        .bind(g_user)
        .execute(&pool)
        .await
        .unwrap();
    }
    let mut gtx = pool.begin().await.unwrap();
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, editor_kind, created_by)
       VALUES ($1, $2, $3, 'TextDoc XWS', 'text_document', $4)",
    )
    .bind(g_doc)
    .bind(g_src_ws)
    .bind(&g_ext)
    .bind(g_user)
    .execute(&mut *gtx)
    .await
    .unwrap();
    sqlx::query(
      "INSERT INTO document_text_docs (doc_id, original_package_id, head_package_id, created_at, updated_at)
       VALUES ($1, $2, $2, now(), now())",
    )
    .bind(g_doc)
    .bind(g_pkg)
    .execute(&mut *gtx)
    .await
    .unwrap();
    sqlx::query(
      "INSERT INTO document_text_doc_packages
       (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
       VALUES ($1, $2, 'text-doc-packages/xws-guard', $3, 512, 'docx', 'docx', now())",
    )
    .bind(g_doc)
    .bind(g_pkg)
    .bind(&sha)
    .execute(&mut *gtx)
    .await
    .unwrap();
    gtx.commit().await.unwrap();

    let graph_source =
      PgWorkspaceContentGraphSource::new(pool.clone(), DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
    let req = WorkspaceContentOperationRequest {
      kind: WorkspaceContentOperationKind::Link,
      source_workspace_id: g_src_ws,
      target_workspace_id: g_dst_ws,
      selection: WorkspaceContentOperationSelection::Resources {
        resources: vec![
          WorkspaceContentResourceRef::new(g_src_ws, WorkspaceContentResourceKind::Document, g_ext).unwrap(),
        ],
      },
      copy_document_acl: false,
      extract_workspace_name: None,
      git_sync_choice: None,
      link_entry_id: None,
      link_parent_id: None,
      link_index: None,
    };
    let prepared = graph_source
      .prepare(g_user, Uuid::new_v4(), &req, Vec::new())
      .await
      .expect("WD-04e: graph_source must admit TextDocument selections");
    assert!(
      prepared
        .input
        .resources
        .iter()
        .any(|r| r.permission_resource_id == Some(g_doc)),
      "prepared graph must include selected TextDocument"
    );
  })
  .catch_unwind()
  .await;

  let _ = sqlx::query("DELETE FROM workspaces WHERE id = ANY($1)")
    .bind(&[g_src_ws, g_dst_ws][..])
    .execute(&pool)
    .await;
  let _ = sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(g_user)
    .execute(&pool)
    .await;

  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}
