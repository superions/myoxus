// SPDX-License-Identifier: AGPL-3.0-or-later

//! Release-boundary tests for baseline 1000 and its append-only forward chain.
//! Every database created here is isolated and removed.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use futures_util::FutureExt;
use sha2::{Digest, Sha384};
use sqlx::PgPool;
use sqlx::postgres::{PgConnectOptions, PgPoolOptions};
use uuid::Uuid;

const BASELINE: &str = include_str!("../migrations/1000_myoxus_schema_baseline.sql");
const GANTT_VIEW_KIND: &str = include_str!("../migrations/1001_database_gantt_view_kind.sql");
const GIT_TOKEN_ROTATION: &str = include_str!("../migrations/1002_git_token_rotation.sql");
const WORKSPACE_TAG_RETIRED_IDS: &str = include_str!("../migrations/1003_workspace_tag_retired_ids.sql");
const WORKSPACE_TAG_SEARCH_PAYLOAD: &str = include_str!("../migrations/1004_workspace_tag_search_payload.sql");

const MEETING_WORK_AREAS: &str = include_str!("../migrations/1007_meeting_work_areas.sql");
const ONBOARDING_LEARNING_GUIDES: &str = include_str!("../migrations/1008_onboarding_learning_guides.sql");
const THEME_LINK_COLOR: &str = include_str!("../migrations/1010_theme_link_color.sql");
const WORKSPACE_PUBLIC_DESCRIPTION: &str = include_str!("../migrations/1011_workspace_public_description.sql");
const DOCUMENT_METADATA_PROJECTION_FRESHNESS: &str =
  include_str!("../migrations/1012_document_metadata_projection_freshness.sql");
const DOCUMENT_HISTORY_EDIT_CAPTURE_SETTINGS: &str =
  include_str!("../migrations/1013_document_history_edit_capture_settings.sql");
const DOCUMENT_HISTORY_PROVENANCE: &str = include_str!("../migrations/1014_document_history_provenance.sql");
const DOCUMENT_EDIT_CAPTURE_DUE_STATE: &str = include_str!("../migrations/1015_document_edit_capture_due_state.sql");
const DOCUMENT_HISTORY_CAPTURE_REQUESTS: &str =
  include_str!("../migrations/1016_document_history_capture_requests.sql");
const DOCUMENT_METADATA_INDEX_REVISION: &str = include_str!("../migrations/1017_document_metadata_index_revision.sql");
const DATABASE_PAGE_INVENTORY_REVISION: &str = include_str!("../migrations/1018_database_page_inventory_revision.sql");
const GIT_SYNC_HISTORY_CAPTURE: &str = include_str!("../migrations/1019_git_sync_history_capture.sql");
const CALENDAR_DETACHED_DELETE_INTENTS: &str = include_str!("../migrations/1020_calendar_detached_delete_intents.sql");
const WORKSPACE_IMPORT_SELECTED_FORMAT: &str = include_str!("../migrations/1021_workspace_import_selected_format.sql");
const MCP_DOCUMENT_WRITE_RECOVERY: &str = include_str!("../migrations/1022_mcp_document_write_recovery.sql");
const WORKSPACE_TRANSFER_INTEGRITY: &str = include_str!("../migrations/1023_workspace_transfer_integrity.sql");
const TERMINAL_ACCOUNT_IDENTITY: &str = include_str!("../migrations/1024_terminal_account_identity.sql");
const WORKSPACE_CONTENT_ERROR_PHASE: &str = include_str!("../migrations/1025_workspace_content_error_phase.sql");
const WORKSPACE_CONTENT_DIAGNOSTIC_CAUSES: &str =
  include_str!("../migrations/1026_workspace_content_diagnostic_causes.sql");
const WORKSPACE_CONTENT_MERGED_TAG_MAPPINGS: &str =
  include_str!("../migrations/1027_workspace_content_merged_tag_mappings.sql");
const DOCUMENT_CHANGE_BATCHES: &str = include_str!("../migrations/1031_document_change_batches.sql");
const HISTORY_REFERENCE_ORIGIN: &str = include_str!("../migrations/1030_history_reference_origin.sql");
const WORKSPACE_CONTENT_PRECISE_CONDITIONS: &str =
  include_str!("../migrations/1032_workspace_content_precise_conditions.sql");
const CALENDAR_MAIL_INTENT: &str = include_str!("../migrations/1033_calendar_mail_intent.sql");
const CALENDAR_MAIL_SCOPE_INDEX: &str = include_str!("../migrations/1034_calendar_mail_scope_index.sql");
const MCP_DOCUMENT_PAYLOAD_FORMAT: &str = include_str!("../migrations/1038_mcp_document_payload_format.sql");
const DOCUMENT_STATUS_OKF_MAPPING: &str = include_str!("../migrations/1039_document_status_okf_mapping.sql");
const WORKSPACE_CONTENT_WORKSPACE_DELETION: &str =
  include_str!("../migrations/1040_workspace_content_workspace_deletion.sql");
const DATABASE_TASK_NOTIFICATION_INTENT: &str =
  include_str!("../migrations/1042_database_task_notification_intent.sql");
const DATABASE_TASK_CAPTURE: &str = include_str!("../migrations/1041_database_task_capture.sql");
const MANAGED_DATABASE_SCHEMA: &str = include_str!("../migrations/1043_managed_database_schema.sql");
const TASK_MOVE_CONSTRAINTS: &str = include_str!("../migrations/1044_task_move_constraints.sql");
const WORKSPACE_STARTER_APPLICATIONS: &str = include_str!("../migrations/1045_workspace_starter_applications.sql");
const TEMPLATE_DEFAULT_RELEASE_OWNERSHIP: &str =
  include_str!("../migrations/1046_template_default_release_ownership.sql");
const TEMPLATE_REVISION_PUBLICATION_OWNERSHIP: &str =
  include_str!("../migrations/1047_template_revision_publication_ownership.sql");
const DATABASE_ROW_TEMPLATE_REVISIONS: &str = include_str!("../migrations/1048_database_row_template_revisions.sql");
const WORKSPACE_PROJECT_STARTERS: &str = include_str!("../migrations/1049_workspace_project_starters.sql");
const WORKSPACE_PROJECT_COMPONENTS: &str = include_str!("../migrations/1050_workspace_project_components.sql");
const WORKSPACE_PROJECT_PURPOSE: &str = include_str!("../migrations/1051_workspace_project_purpose.sql");
const CONTEXT_DOCUMENT_STARTERS: &str = include_str!("../migrations/1052_context_document_starters.sql");
const WORKSPACE_AUTOMATION_RUNTIME: &str = include_str!("../migrations/1053_workspace_automation_runtime.sql");
const CONTEXT_DOCUMENT_WORKFLOWS: &str = include_str!("../migrations/1054_context_document_workflows.sql");
const DOCUMENT_REVIEW_WORKFLOWS: &str = include_str!("../migrations/1055_document_review_workflows.sql");
const WORKSPACE_AUTOMATION_SIGNAL_OUTBOX: &str =
  include_str!("../migrations/1056_workspace_automation_signal_outbox.sql");
const TASK_HANDOVER_WORKFLOWS: &str = include_str!("../migrations/1057_task_handover_workflows.sql");
const TASK_ASSISTANCE: &str = include_str!("../migrations/1059_task_assistance.sql");
const WORKSPACE_SETUP_WORKFLOWS: &str = include_str!("../migrations/1060_workspace_setup_workflows.sql");
const WORKSPACE_OVERVIEW_SETTINGS: &str = include_str!("../migrations/1061_workspace_overview_settings.sql");
const DOCUMENT_INITIAL_METADATA_PROJECTION: &str =
  include_str!("../migrations/1062_document_initial_metadata_projection.sql");
const COPILOT_RESPONSE_ANCHORS: &str = include_str!("../migrations/1063_copilot_response_anchors.sql");
const COPILOT_CONTEXT_METADATA: &str = include_str!("../migrations/1064_copilot_context_metadata.sql");
const COPILOT_CONTEXT_INGESTION_DUE: &str = include_str!("../migrations/1065_copilot_context_ingestion_due.sql");
const COPILOT_EMBEDDING_DIMENSIONS: &str = include_str!("../migrations/1066_copilot_embedding_dimensions.sql");
const GIT_SYNC_PROFILE_SCOPES: &str = include_str!("../migrations/1067_git_sync_profile_scopes.sql");
const GIT_SYNC_SHARED_CREDENTIAL_LIFETIME: &str =
  include_str!("../migrations/1068_git_sync_shared_credential_lifetime.sql");
const WORKSPACE_CONTENT_EXTRACT_GIT_PLAN: &str =
  include_str!("../migrations/1069_workspace_content_extract_git_plan.sql");
const WORKSPACE_CONTENT_EXTRACT_GIT_PENDING: &str =
  include_str!("../migrations/1070_workspace_content_extract_git_pending.sql");
const WORKSPACE_CONTENT_EXTRACT_GIT_GUARDS: &str =
  include_str!("../migrations/1071_workspace_content_extract_git_guards.sql");
const WORKSPACE_CONTENT_EXTRACT_GIT_COMMIT: &str =
  include_str!("../migrations/1072_workspace_content_extract_git_commit.sql");
const GIT_SYNC_VERIFIED_EXTRACT_CAPTURE: &str =
  include_str!("../migrations/1073_git_sync_verified_extract_capture.sql");
const WORKSPACE_CONTENT_EXTRACT_PROFILE_ADMISSION: &str =
  include_str!("../migrations/1074_workspace_content_extract_profile_admission.sql");
const EXTRACT_DISCONNECT_PROFILE_REPAIR: &str =
  include_str!("../migrations/1075_extract_disconnect_profile_repair.sql");
const WORKSPACE_CONTENT_GIT_UNDO_RECEIPT: &str =
  include_str!("../migrations/1076_workspace_content_git_undo_receipt.sql");
const GIT_SYNC_OPEN_CONFLICT_IDENTITY: &str = include_str!("../migrations/1077_git_sync_open_conflict_identity.sql");
const SCHEDULING_ADMISSION: &str = include_str!("../migrations/1078_scheduling_admission.sql");
const TASK_RECURRENCE_SERIES: &str = include_str!("../migrations/1079_task_recurrence_series.sql");
const TASK_RECURRENCE_COMPLETION: &str = include_str!("../migrations/1080_task_recurrence_completion.sql");
const GUIDE_TEMPLATE_STATE: &str = include_str!("../migrations/1081_guide_template_state.sql");
const TASK_RECURRENCE_LIFECYCLE: &str = include_str!("../migrations/1082_task_recurrence_lifecycle.sql");
const CALENDAR_TIMING_DEFINITIONS: &str = include_str!("../migrations/1083_calendar_timing_definitions.sql");
const CALENDAR_SERIES_BOUNDARIES: &str = include_str!("../migrations/1084_calendar_series_boundaries.sql");
const CALENDAR_PAUSE_INTERVALS: &str = include_str!("../migrations/1085_calendar_pause_intervals.sql");
const CALENDAR_SOURCE_CONTEXT: &str = include_str!("../migrations/1086_calendar_source_context.sql");
const DOCUMENT_REVIEW_PLANNING: &str = include_str!("../migrations/1087_document_review_planning.sql");
const DOCUMENT_REVIEW_CYCLE_ADMISSION: &str = include_str!("../migrations/1088_document_review_cycle_admission.sql");
const DOCUMENT_REVIEW_GENERATION: &str = include_str!("../migrations/1089_document_review_generation.sql");
const CALENDAR_REMINDER_ADMISSION: &str = include_str!("../migrations/1090_calendar_reminder_admission.sql");
const DATABASE_REMINDER_ADMISSION: &str = include_str!("../migrations/1091_database_reminder_admission.sql");
const GIT_CRON_ADMISSION: &str = include_str!("../migrations/1092_git_cron_admission.sql");
const GIT_POLLING_ADMISSION: &str = include_str!("../migrations/1093_git_polling_admission.sql");
const GIT_ROTATION_ADMISSION: &str = include_str!("../migrations/1094_git_rotation_admission.sql");
const REGISTERED_JOB_IMPORT: &str = include_str!("../migrations/1095_registered_job_import.sql");
const REGISTERED_JOB_ADMISSION: &str = include_str!("../migrations/1096_registered_job_admission.sql");
const DOCUMENT_FIELD_SEARCH_REFRESH: &str = include_str!("../migrations/1097_document_field_search_refresh.sql");
const AUTOMATION_EFFECT_CONSOLIDATION: &str = include_str!("../migrations/1058_automation_effect_consolidation.sql");
const AUTOMATION_JOB_IDENTITY: &str = include_str!("../migrations/1037_workspace_automation_job_identity.sql");
const AUDIO_JOB_ATTEMPTS: &str = include_str!("../migrations/1036_audio_job_attempts.sql");
const AUDIO_JOB_RESULTS: &str = include_str!("../migrations/1035_audio_job_results.sql");
const DATABASE_TEMPLATE_OWNED_CONTENT: &str = include_str!("../migrations/1029_database_template_owned_content.sql");
const DOCUMENT_GRAPH_REFERENCE_SCOPE: &str = include_str!("../migrations/1028_document_graph_reference_scope.sql");
const PAGE_REGISTRATION_EVIDENCE: &str = include_str!("../migrations/1009_page_registration_evidence.sql");

const MEETING_TEMPLATE_PRESENTATION: &str = include_str!("../migrations/1006_meeting_template_presentation.sql");

const MEETING_ONBOARDING_TEMPLATES: &str = include_str!("../migrations/1005_meeting_onboarding_templates.sql");

const SEED_TABLES: &[&str] = &[
  "app_configs",
  "app_server_branding",
  "document_audience_definition",
  "document_classification_definition",
  "document_metadata_field_definition",
  "document_metadata_global_epoch",
  "document_retention_policy_definition",
  "document_status_schema",
  "document_status_transition",
  "document_status_value",
  "document_type_definition",
  "document_version_policy",
  "language_definition",
  "organization",
  "organization_document_audience_default",
  "organization_document_metadata_epoch",
  "organization_document_metadata_policy",
  "organization_document_settings",
  "organization_identity",
  "organization_policy",
  "organization_unit_type",
  "template_catalog_entries",
  "template_default_policies",
];

fn sha384(bytes: &[u8]) -> Vec<u8> {
  Sha384::digest(bytes).to_vec()
}

#[test]
fn source_inventory_allows_only_baseline_and_forward_migrations() {
  let root = Path::new(env!("CARGO_MANIFEST_DIR"));
  let active_directory = root.join("migrations");
  for entry in std::fs::read_dir(&active_directory).expect("read active migration directory") {
    let path = entry.expect("read active migration entry").path();
    assert!(path.is_file(), "active migration inventory must contain files only");
    assert_eq!(
      path.extension().and_then(|extension| extension.to_str()),
      Some("sql"),
      "active migration inventory must contain SQL migrations only: {}",
      path.display()
    );
  }

  let active = sql_files(&active_directory);
  assert!(!active.is_empty());
  assert_eq!(
    active[0].file_name().and_then(|name| name.to_str()),
    Some("1000_myoxus_schema_baseline.sql")
  );
  let mut previous = 999_i64;
  for path in &active {
    let version = migration_version(path);
    assert!(version > previous, "active forward migrations must be monotone");
    previous = version;
  }

  assert!(!BASELINE.contains("COPY "));
  assert!(!BASELINE.contains("CREATE INDEX CONCURRENTLY"));
  let inserted: BTreeSet<&str> = BASELINE
    .lines()
    .filter_map(|line| line.strip_prefix("INSERT INTO public."))
    .filter_map(|line| line.split_whitespace().next())
    .collect();
  assert_eq!(inserted, SEED_TABLES.iter().copied().collect::<BTreeSet<_>>());

  let forbidden_macro = format!("sqlx::{}!", "migrate");
  let forbidden_missing = ["ignore", "missing"].join("_");
  let mut macro_owners = Vec::new();
  for path in rust_files(root.parent().expect("server crates directory")) {
    let source = std::fs::read_to_string(&path).expect("read Rust source");
    let compact = source.split_whitespace().collect::<String>();
    // Reject SQLx configuration, not an unrelated template parser's local
    // include-ignore binding with the same name.
    assert!(
      !source.contains(&format!("set_{forbidden_missing}"))
        && !compact.contains(&format!(".{forbidden_missing}="))
        && !compact.contains(&format!("{forbidden_missing}:")),
      "{} enables missing migrations",
      path.display()
    );
    if source.contains(&forbidden_macro) {
      macro_owners.push(path);
    }
  }
  assert_eq!(macro_owners, [root.join("src/migrations.rs")]);
}

fn sql_files(directory: &Path) -> Vec<PathBuf> {
  let mut files: Vec<PathBuf> = std::fs::read_dir(directory)
    .expect("read migration directory")
    .map(|entry| entry.expect("read migration entry").path())
    .filter(|path| path.extension().is_some_and(|extension| extension == "sql"))
    .collect();
  files.sort();
  files
}

fn rust_files(directory: &Path) -> Vec<PathBuf> {
  let mut result = Vec::new();
  let mut pending = vec![directory.to_path_buf()];
  while let Some(path) = pending.pop() {
    for entry in std::fs::read_dir(path).expect("read source directory") {
      let path = entry.expect("read source entry").path();
      if path.is_dir() {
        pending.push(path);
      } else if path.extension().is_some_and(|extension| extension == "rs") {
        result.push(path);
      }
    }
  }
  result.sort();
  result
}

fn migration_version(path: &Path) -> i64 {
  let name = path
    .file_name()
    .and_then(|name| name.to_str())
    .expect("migration filename must be UTF-8");
  let (version, _) = name
    .split_once('_')
    .expect("migration filename must contain an underscore");
  version
    .parse()
    .expect("migration filename starts with a numeric version")
}

struct DatabaseHarness {
  admin: PgPool,
  options: PgConnectOptions,
  names: Vec<String>,
}

impl DatabaseHarness {
  async fn new() -> Result<Self, sqlx::Error> {
    let url = std::env::var("TEST_DATABASE_URL")
      .or_else(|_| std::env::var("DATABASE_URL"))
      .unwrap_or_else(|_| "postgres://myoxus_test:myoxus_test@localhost:5434/myoxus_test".to_owned());
    let options = PgConnectOptions::from_str(&url).expect("TEST_DATABASE_URL must be PostgreSQL");
    let admin = PgPoolOptions::new()
      .max_connections(1)
      .connect_with(options.clone())
      .await?;
    Ok(Self {
      admin,
      options,
      names: Vec::new(),
    })
  }

  async fn create(&mut self, role: &str) -> Result<PgPool, sqlx::Error> {
    let name = format!("myoxus_migrations_{role}_{}", Uuid::new_v4().simple());
    sqlx::query(sqlx::AssertSqlSafe(format!(r#"CREATE DATABASE "{name}""#)))
      .execute(&self.admin)
      .await?;
    self.names.push(name.clone());
    PgPoolOptions::new()
      .max_connections(4)
      .connect_with(self.options.clone().database(&name))
      .await
  }

  async fn cleanup(self, pools: Vec<PgPool>) -> Result<(), sqlx::Error> {
    for pool in pools {
      pool.close().await;
    }
    for name in self.names.iter().rev() {
      sqlx::query("SELECT pg_terminate_backend(pid) FROM pg_stat_activity WHERE datname = $1")
        .bind(name)
        .execute(&self.admin)
        .await?;
      sqlx::query(sqlx::AssertSqlSafe(format!(r#"DROP DATABASE IF EXISTS "{name}""#)))
        .execute(&self.admin)
        .await?;
    }
    self.admin.close().await;
    Ok(())
  }
}

async fn create_migrations_table(pool: &PgPool) -> Result<(), sqlx::Error> {
  sqlx::raw_sql(
    "CREATE TABLE _sqlx_migrations (version BIGINT PRIMARY KEY, description TEXT NOT NULL, installed_on TIMESTAMPTZ NOT NULL DEFAULT now(), success BOOLEAN NOT NULL, checksum BYTEA NOT NULL, execution_time BIGINT NOT NULL)",
  )
  .execute(pool)
  .await?;
  Ok(())
}

async fn install_baseline_1000(pool: &PgPool) -> Result<(), sqlx::Error> {
  sqlx::raw_sql(BASELINE).execute(pool).await?;
  create_migrations_table(pool).await?;
  sqlx::query(
    "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time) VALUES (1000, 'myoxus schema baseline', TRUE, $1, 0)",
  )
  .bind(sha384(BASELINE.as_bytes()))
  .execute(pool)
  .await?;
  Ok(())
}

async fn seed_stale_database_tag_search_payload(pool: &PgPool) -> Result<Uuid, sqlx::Error> {
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let database_id = Uuid::new_v4();
  let text_field_id = Uuid::new_v4();
  let row_id = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'Tag search migration')")
    .bind(user_id)
    .bind(format!("tag-search-migration-{user_id}@test.invalid"))
    .execute(pool)
    .await?;
  sqlx::query(
    "INSERT INTO workspaces (id, owner_user_id, name, owner_principal_type, owner_principal_id, created_by_user_id) VALUES ($1, $2, 'Tag search migration', 'user', $2, $2)",
  )
  .bind(workspace_id)
  .bind(user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_databases (id, workspace_id, title, created_by, updated_by) VALUES ($1, $2, 'Tag search migration', $3, $3)",
  )
  .bind(database_id)
  .bind(workspace_id)
  .bind(user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_fields (id, database_id, name, field_type, position) VALUES ($1, $2, 'Summary', 'text', 0)",
  )
  .bind(text_field_id)
  .bind(database_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_rows (id, database_id, title, position, created_by, updated_by) VALUES ($1, $2, 'Visible row', 0, $3, $3)",
  )
  .bind(row_id)
  .bind(database_id)
  .bind(user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_cell_values (row_id, field_id, database_id, value_json, updated_by) VALUES ($1, $2, $3, to_jsonb('Visible payload'::text), $4)",
  )
  .bind(row_id)
  .bind(text_field_id)
  .bind(database_id)
  .bind(user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_row_search (workspace_id, database_id, row_id, workspace_tags, title, search_text) VALUES ($1, $2, $3, '[]'::jsonb, 'Visible row', 'Visible payload retired-tag-id RetiredTag retired-tag tag.red')",
  )
  .bind(workspace_id)
  .bind(database_id)
  .bind(row_id)
  .execute(pool)
  .await?;
  Ok(row_id)
}

async fn ledger_snapshot(pool: &PgPool) -> Vec<(i64, String, bool, Vec<u8>)> {
  sqlx::query_as("SELECT version,description,success,checksum FROM _sqlx_migrations ORDER BY version")
    .fetch_all(pool)
    .await
    .expect("read migration ledger")
}

async fn relation_snapshot(pool: &PgPool) -> Vec<String> {
  sqlx::query_scalar(
    "SELECT c.relname FROM pg_class c JOIN pg_namespace n ON n.oid=c.relnamespace WHERE n.nspname='public' AND c.relkind IN ('r','p','v','m','S') ORDER BY c.relname",
  )
  .fetch_all(pool)
  .await
  .expect("read public relation inventory")
}

fn expected_ledger() -> Vec<(i64, &'static str, Vec<u8>)> {
  vec![
    (1000, "myoxus schema baseline", sha384(BASELINE.as_bytes())),
    (1001, "database gantt view kind", sha384(GANTT_VIEW_KIND.as_bytes())),
    (1002, "git token rotation", sha384(GIT_TOKEN_ROTATION.as_bytes())),
    (
      1003,
      "workspace tag retired ids",
      sha384(WORKSPACE_TAG_RETIRED_IDS.as_bytes()),
    ),
    (
      1004,
      "workspace tag search payload",
      sha384(WORKSPACE_TAG_SEARCH_PAYLOAD.as_bytes()),
    ),
    (
      1005,
      "meeting onboarding templates",
      sha384(MEETING_ONBOARDING_TEMPLATES.as_bytes()),
    ),
    (
      1006,
      "meeting template presentation",
      sha384(MEETING_TEMPLATE_PRESENTATION.as_bytes()),
    ),
    (1007, "meeting work areas", sha384(MEETING_WORK_AREAS.as_bytes())),
    (
      1008,
      "onboarding learning guides",
      sha384(ONBOARDING_LEARNING_GUIDES.as_bytes()),
    ),
    (
      1009,
      "page registration evidence",
      sha384(PAGE_REGISTRATION_EVIDENCE.as_bytes()),
    ),
    (1010, "theme link color", sha384(THEME_LINK_COLOR.as_bytes())),
    (
      1011,
      "workspace public description",
      sha384(WORKSPACE_PUBLIC_DESCRIPTION.as_bytes()),
    ),
    (
      1012,
      "document metadata projection freshness",
      sha384(DOCUMENT_METADATA_PROJECTION_FRESHNESS.as_bytes()),
    ),
    (
      1013,
      "document history edit capture settings",
      sha384(DOCUMENT_HISTORY_EDIT_CAPTURE_SETTINGS.as_bytes()),
    ),
    (
      1014,
      "document history provenance",
      sha384(DOCUMENT_HISTORY_PROVENANCE.as_bytes()),
    ),
    (
      1015,
      "document edit capture due state",
      sha384(DOCUMENT_EDIT_CAPTURE_DUE_STATE.as_bytes()),
    ),
    (
      1016,
      "document history capture requests",
      sha384(DOCUMENT_HISTORY_CAPTURE_REQUESTS.as_bytes()),
    ),
    (
      1017,
      "document metadata index revision",
      sha384(DOCUMENT_METADATA_INDEX_REVISION.as_bytes()),
    ),
    (
      1018,
      "database page inventory revision",
      sha384(DATABASE_PAGE_INVENTORY_REVISION.as_bytes()),
    ),
    (
      1019,
      "git sync history capture",
      sha384(GIT_SYNC_HISTORY_CAPTURE.as_bytes()),
    ),
    (
      1020,
      "calendar detached delete intents",
      sha384(CALENDAR_DETACHED_DELETE_INTENTS.as_bytes()),
    ),
    (
      1021,
      "workspace import selected format",
      sha384(WORKSPACE_IMPORT_SELECTED_FORMAT.as_bytes()),
    ),
    (
      1022,
      "mcp document write recovery",
      sha384(MCP_DOCUMENT_WRITE_RECOVERY.as_bytes()),
    ),
    (
      1023,
      "workspace transfer integrity",
      sha384(WORKSPACE_TRANSFER_INTEGRITY.as_bytes()),
    ),
    (
      1024,
      "terminal account identity",
      sha384(TERMINAL_ACCOUNT_IDENTITY.as_bytes()),
    ),
    (
      1025,
      "workspace content error phase",
      sha384(WORKSPACE_CONTENT_ERROR_PHASE.as_bytes()),
    ),
    (
      1026,
      "workspace content diagnostic causes",
      sha384(WORKSPACE_CONTENT_DIAGNOSTIC_CAUSES.as_bytes()),
    ),
    (
      1027,
      "workspace content merged tag mappings",
      sha384(WORKSPACE_CONTENT_MERGED_TAG_MAPPINGS.as_bytes()),
    ),
    (
      1028,
      "document graph reference scope",
      sha384(DOCUMENT_GRAPH_REFERENCE_SCOPE.as_bytes()),
    ),
    (
      1029,
      "database template owned content",
      sha384(DATABASE_TEMPLATE_OWNED_CONTENT.as_bytes()),
    ),
    (
      1030,
      "history reference origin",
      sha384(HISTORY_REFERENCE_ORIGIN.as_bytes()),
    ),
    (
      1031,
      "document change batches",
      sha384(DOCUMENT_CHANGE_BATCHES.as_bytes()),
    ),
    (
      1032,
      "workspace content precise conditions",
      sha384(WORKSPACE_CONTENT_PRECISE_CONDITIONS.as_bytes()),
    ),
    (1033, "calendar mail intent", sha384(CALENDAR_MAIL_INTENT.as_bytes())),
    (
      1034,
      "calendar mail scope index",
      sha384(CALENDAR_MAIL_SCOPE_INDEX.as_bytes()),
    ),
    (1035, "audio job results", sha384(AUDIO_JOB_RESULTS.as_bytes())),
    (1036, "audio job attempts", sha384(AUDIO_JOB_ATTEMPTS.as_bytes())),
    (
      1037,
      "workspace automation job identity",
      sha384(AUTOMATION_JOB_IDENTITY.as_bytes()),
    ),
    (
      1038,
      "mcp document payload format",
      sha384(MCP_DOCUMENT_PAYLOAD_FORMAT.as_bytes()),
    ),
    (
      1039,
      "document status okf mapping",
      sha384(DOCUMENT_STATUS_OKF_MAPPING.as_bytes()),
    ),
    (
      1040,
      "workspace content workspace deletion",
      sha384(WORKSPACE_CONTENT_WORKSPACE_DELETION.as_bytes()),
    ),
    (1041, "database task capture", sha384(DATABASE_TASK_CAPTURE.as_bytes())),
    (
      1042,
      "database task notification intent",
      sha384(DATABASE_TASK_NOTIFICATION_INTENT.as_bytes()),
    ),
    (
      1043,
      "managed database schema",
      sha384(MANAGED_DATABASE_SCHEMA.as_bytes()),
    ),
    (1044, "task move constraints", sha384(TASK_MOVE_CONSTRAINTS.as_bytes())),
    (
      1045,
      "workspace starter applications",
      sha384(WORKSPACE_STARTER_APPLICATIONS.as_bytes()),
    ),
    (
      1046,
      "template default release ownership",
      sha384(TEMPLATE_DEFAULT_RELEASE_OWNERSHIP.as_bytes()),
    ),
    (
      1047,
      "template revision publication ownership",
      sha384(TEMPLATE_REVISION_PUBLICATION_OWNERSHIP.as_bytes()),
    ),
    (
      1048,
      "database row template revisions",
      sha384(DATABASE_ROW_TEMPLATE_REVISIONS.as_bytes()),
    ),
    (
      1049,
      "workspace project starters",
      sha384(WORKSPACE_PROJECT_STARTERS.as_bytes()),
    ),
    (
      1050,
      "workspace project components",
      sha384(WORKSPACE_PROJECT_COMPONENTS.as_bytes()),
    ),
    (
      1051,
      "workspace project purpose",
      sha384(WORKSPACE_PROJECT_PURPOSE.as_bytes()),
    ),
    (
      1052,
      "context document starters",
      sha384(CONTEXT_DOCUMENT_STARTERS.as_bytes()),
    ),
    (
      1053,
      "workspace automation runtime",
      sha384(WORKSPACE_AUTOMATION_RUNTIME.as_bytes()),
    ),
    (
      1054,
      "context document workflows",
      sha384(CONTEXT_DOCUMENT_WORKFLOWS.as_bytes()),
    ),
    (
      1055,
      "document review workflows",
      sha384(DOCUMENT_REVIEW_WORKFLOWS.as_bytes()),
    ),
    (
      1056,
      "workspace automation signal outbox",
      sha384(WORKSPACE_AUTOMATION_SIGNAL_OUTBOX.as_bytes()),
    ),
    (
      1057,
      "task handover workflows",
      sha384(TASK_HANDOVER_WORKFLOWS.as_bytes()),
    ),
    (
      1058,
      "automation effect consolidation",
      sha384(AUTOMATION_EFFECT_CONSOLIDATION.as_bytes()),
    ),
    (1059, "task assistance", sha384(TASK_ASSISTANCE.as_bytes())),
    (
      1060,
      "workspace setup workflows",
      sha384(WORKSPACE_SETUP_WORKFLOWS.as_bytes()),
    ),
    (
      1061,
      "workspace overview settings",
      sha384(WORKSPACE_OVERVIEW_SETTINGS.as_bytes()),
    ),
    (
      1062,
      "document initial metadata projection",
      sha384(DOCUMENT_INITIAL_METADATA_PROJECTION.as_bytes()),
    ),
    (
      1063,
      "copilot response anchors",
      sha384(COPILOT_RESPONSE_ANCHORS.as_bytes()),
    ),
    (
      1064,
      "copilot context metadata",
      sha384(COPILOT_CONTEXT_METADATA.as_bytes()),
    ),
    (
      1065,
      "copilot context ingestion due",
      sha384(COPILOT_CONTEXT_INGESTION_DUE.as_bytes()),
    ),
    (
      1066,
      "copilot embedding dimensions",
      sha384(COPILOT_EMBEDDING_DIMENSIONS.as_bytes()),
    ),
    (
      1067,
      "git sync profile scopes",
      sha384(GIT_SYNC_PROFILE_SCOPES.as_bytes()),
    ),
    (
      1068,
      "git sync shared credential lifetime",
      sha384(GIT_SYNC_SHARED_CREDENTIAL_LIFETIME.as_bytes()),
    ),
    (
      1069,
      "workspace content extract git plan",
      sha384(WORKSPACE_CONTENT_EXTRACT_GIT_PLAN.as_bytes()),
    ),
    (
      1070,
      "workspace content extract git pending",
      sha384(WORKSPACE_CONTENT_EXTRACT_GIT_PENDING.as_bytes()),
    ),
    (
      1071,
      "workspace content extract git guards",
      sha384(WORKSPACE_CONTENT_EXTRACT_GIT_GUARDS.as_bytes()),
    ),
    (
      1072,
      "workspace content extract git commit",
      sha384(WORKSPACE_CONTENT_EXTRACT_GIT_COMMIT.as_bytes()),
    ),
    (
      1073,
      "git sync verified extract capture",
      sha384(GIT_SYNC_VERIFIED_EXTRACT_CAPTURE.as_bytes()),
    ),
    (
      1074,
      "workspace content extract profile admission",
      sha384(WORKSPACE_CONTENT_EXTRACT_PROFILE_ADMISSION.as_bytes()),
    ),
    (
      1075,
      "extract disconnect profile repair",
      sha384(EXTRACT_DISCONNECT_PROFILE_REPAIR.as_bytes()),
    ),
    (
      1076,
      "workspace content git undo receipt",
      sha384(WORKSPACE_CONTENT_GIT_UNDO_RECEIPT.as_bytes()),
    ),
    (
      1077,
      "git sync open conflict identity",
      sha384(GIT_SYNC_OPEN_CONFLICT_IDENTITY.as_bytes()),
    ),
    (1078, "scheduling admission", sha384(SCHEDULING_ADMISSION.as_bytes())),
    (
      1079,
      "task recurrence series",
      sha384(TASK_RECURRENCE_SERIES.as_bytes()),
    ),
    (
      1080,
      "task recurrence completion",
      sha384(TASK_RECURRENCE_COMPLETION.as_bytes()),
    ),
    (1081, "guide template state", sha384(GUIDE_TEMPLATE_STATE.as_bytes())),
    (
      1082,
      "task recurrence lifecycle",
      sha384(TASK_RECURRENCE_LIFECYCLE.as_bytes()),
    ),
    (
      1083,
      "calendar timing definitions",
      sha384(CALENDAR_TIMING_DEFINITIONS.as_bytes()),
    ),
    (
      1084,
      "calendar series boundaries",
      sha384(CALENDAR_SERIES_BOUNDARIES.as_bytes()),
    ),
    (
      1085,
      "calendar pause intervals",
      sha384(CALENDAR_PAUSE_INTERVALS.as_bytes()),
    ),
    (
      1086,
      "calendar source context",
      sha384(CALENDAR_SOURCE_CONTEXT.as_bytes()),
    ),
    (
      1087,
      "document review planning",
      sha384(DOCUMENT_REVIEW_PLANNING.as_bytes()),
    ),
    (
      1088,
      "document review cycle admission",
      sha384(DOCUMENT_REVIEW_CYCLE_ADMISSION.as_bytes()),
    ),
    (
      1089,
      "document review generation",
      sha384(DOCUMENT_REVIEW_GENERATION.as_bytes()),
    ),
    (
      1090,
      "calendar reminder admission",
      sha384(CALENDAR_REMINDER_ADMISSION.as_bytes()),
    ),
    (
      1091,
      "database reminder admission",
      sha384(DATABASE_REMINDER_ADMISSION.as_bytes()),
    ),
    (1092, "git cron admission", sha384(GIT_CRON_ADMISSION.as_bytes())),
    (1093, "git polling admission", sha384(GIT_POLLING_ADMISSION.as_bytes())),
    (
      1094,
      "git rotation admission",
      sha384(GIT_ROTATION_ADMISSION.as_bytes()),
    ),
    (1095, "registered job import", sha384(REGISTERED_JOB_IMPORT.as_bytes())),
    (
      1096,
      "registered job admission",
      sha384(REGISTERED_JOB_ADMISSION.as_bytes()),
    ),
    (
      1097,
      "document field search refresh",
      sha384(DOCUMENT_FIELD_SEARCH_REFRESH.as_bytes()),
    ),
    (
      1098,
      "document index responsible",
      sha384(include_bytes!("../migrations/1098_document_index_responsible.sql")),
    ),
    (
      1099,
      "workspace content folder links",
      sha384(include_bytes!("../migrations/1099_workspace_content_folder_links.sql")),
    ),
    (
      1100,
      "workspace effective roles",
      sha384(include_bytes!("../migrations/1100_workspace_effective_roles.sql")),
    ),
    (
      1101,
      "ou manager roles",
      sha384(include_bytes!("../migrations/1101_ou_manager_roles.sql")),
    ),
    (
      1102,
      "private document storage",
      sha384(include_bytes!("../migrations/1102_private_document_storage.sql")),
    ),
    (
      1103,
      "unit workspace relationship",
      sha384(include_bytes!("../migrations/1103_unit_workspace_relationship.sql")),
    ),
    (
      1104,
      "sync activity",
      sha384(include_bytes!("../migrations/1104_sync_activity.sql")),
    ),
    (
      1105,
      "retire obsolete storage",
      sha384(include_bytes!("../migrations/1105_retire_obsolete_storage.sql")),
    ),
    (
      1106,
      "retire legacy storage",
      sha384(include_bytes!("../migrations/1106_retire_legacy_storage.sql")),
    ),
    (
      1107,
      "computed cells",
      sha384(include_bytes!("../migrations/1107_computed_cells.sql")),
    ),
    (
      1108,
      "workspace revisions",
      sha384(include_bytes!("../migrations/1108_workspace_revisions.sql")),
    ),
    (
      1109,
      "calendar dispatch",
      sha384(include_bytes!("../migrations/1109_calendar_dispatch.sql")),
    ),
    (
      1110,
      "catalog default policy",
      sha384(include_bytes!("../migrations/1110_catalog_default_policy.sql")),
    ),
    (
      1111,
      "workspace version settings",
      sha384(include_bytes!("../migrations/1111_workspace_version_settings.sql")),
    ),
    (
      1112,
      "workspace publications",
      sha384(include_bytes!("../migrations/1112_workspace_publications.sql")),
    ),
    (
      1113,
      "remove public render artifacts",
      sha384(include_bytes!("../migrations/1113_remove_public_render_artifacts.sql")),
    ),
    (
      1114,
      "workspace tag identities",
      sha384(include_bytes!("../migrations/1114_workspace_tag_identities.sql")),
    ),
    (
      1115,
      "git sync document baselines",
      sha384(include_bytes!("../migrations/1115_git_sync_document_baselines.sql")),
    ),
    (
      1116,
      "git sync bindings",
      sha384(include_bytes!("../migrations/1116_git_sync_bindings.sql")),
    ),
    (
      1117,
      "document graph navigation order",
      sha384(include_bytes!("../migrations/1117_document_graph_navigation_order.sql")),
    ),
    (
      1118,
      "document blob usage",
      sha384(include_bytes!("../migrations/1118_document_blob_usage.sql")),
    ),
    (
      1119,
      "qualify document blob keys",
      sha384(include_bytes!("../migrations/1119_qualify_document_blob_keys.sql")),
    ),
    (
      1120,
      "scope document field refresh",
      sha384(include_bytes!("../migrations/1120_scope_document_field_refresh.sql")),
    ),
    (
      1121,
      "mcp api key created outbox",
      sha384(include_bytes!("../migrations/1121_mcp_api_key_created_outbox.sql")),
    ),
    (
      1122,
      "doc preview excerpts",
      sha384(include_bytes!("../migrations/1122_doc_preview_excerpts.sql")),
    ),
    (
      1123,
      "mcp oauth grants",
      sha384(include_bytes!("../migrations/1123_mcp_oauth_grants.sql")),
    ),
    (
      1124,
      "performance indexes and triggers",
      sha384(include_bytes!(
        "../migrations/1124_performance_indexes_and_triggers.sql"
      )),
    ),
    (
      1125,
      "search reconcile indexes",
      sha384(include_bytes!("../migrations/1125_search_reconcile_indexes.sql")),
    ),
    (
      1126,
      "doc kind and template cutover",
      sha384(include_bytes!("../migrations/1126_doc_kind_and_template_cutover.sql")),
    ),
    (
      1127,
      "overview and database row ownership",
      sha384(include_bytes!(
        "../migrations/1127_overview_and_database_row_ownership.sql"
      )),
    ),
    (
      1128,
      "workspace import okf bundle",
      sha384(include_bytes!("../migrations/1128_workspace_import_okf_bundle.sql")),
    ),
    (
      1129,
      "doc kind and okf hardening",
      sha384(include_bytes!("../migrations/1129_doc_kind_and_okf_hardening.sql")),
    ),
    (
      1130,
      "workspace import cleanup guard",
      sha384(include_bytes!("../migrations/1130_workspace_import_cleanup_guard.sql")),
    ),
    (
      1131,
      "git sync hierarchy and file sync",
      sha384(include_bytes!(
        "../migrations/1131_git_sync_hierarchy_and_file_sync.sql"
      )),
    ),
    (
      1132,
      "git sync file handling inheritance",
      sha384(include_bytes!(
        "../migrations/1132_git_sync_file_handling_inheritance.sql"
      )),
    ),
    (
      1133,
      "document workbooks",
      sha384(include_bytes!("../migrations/1133_document_workbooks.sql")),
    ),
    (
      1134,
      "workbook history",
      sha384(include_bytes!("../migrations/1134_workbook_history.sql")),
    ),
    (
      1135,
      "workbook import receipts",
      sha384(include_bytes!("../migrations/1135_workbook_import_receipts.sql")),
    ),
    (
      1136,
      "workbook commands",
      sha384(include_bytes!("../migrations/1136_workbook_commands.sql")),
    ),
    (
      1137,
      "calc table anchors",
      sha384(include_bytes!("../migrations/1137_calc_table_anchors.sql")),
    ),
    (
      1138,
      "calc table history",
      sha384(include_bytes!("../migrations/1138_calc_table_history.sql")),
    ),
    (
      1139,
      "presentation primary mode",
      sha384(include_bytes!("../migrations/1139_presentation_primary_mode.sql")),
    ),
    (
      1140,
      "git sync file baselines and promotions",
      sha384(include_bytes!(
        "../migrations/1140_git_sync_file_baselines_and_promotions.sql"
      )),
    ),
    (
      1141,
      "saml sso foundation",
      sha384(include_bytes!("../migrations/1141_saml_sso_foundation.sql")),
    ),
    (
      1142,
      "user mfa totp",
      sha384(include_bytes!("../migrations/1142_user_mfa_totp.sql")),
    ),
    (
      1143,
      "user webauthn credentials",
      sha384(include_bytes!("../migrations/1143_user_webauthn_credentials.sql")),
    ),
    (
      1144,
      "workspace import notion confluence",
      sha384(include_bytes!(
        "../migrations/1144_workspace_import_notion_confluence.sql"
      )),
    ),
    (
      1145,
      "scim provisioning",
      sha384(include_bytes!("../migrations/1145_scim_provisioning.sql")),
    ),
    (
      1146,
      "audit siem watermark",
      sha384(include_bytes!("../migrations/1146_audit_siem_watermark.sql")),
    ),
    (
      1147,
      "searchable guide search index",
      sha384(include_bytes!("../migrations/1147_searchable_guide_search_index.sql")),
    ),
    (
      1148,
      "glirulus 2 1 schema",
      sha384(include_bytes!("../migrations/1148_glirulus_2_1_schema.sql")),
    ),
    (
      1149,
      "document review v1 production",
      sha384(include_bytes!("../migrations/1149_document_review_v1_production.sql")),
    ),
    (
      1150,
      "document review follow up index",
      sha384(include_bytes!("../migrations/1150_document_review_follow_up_index.sql")),
    ),
    (
      1151,
      "document review status transitions",
      sha384(include_bytes!(
        "../migrations/1151_document_review_status_transitions.sql"
      )),
    ),
    (
      1152,
      "meeting scheduling and protocols",
      sha384(include_bytes!(
        "../migrations/1152_meeting_scheduling_and_protocols.sql"
      )),
    ),
    (
      1153,
      "document word docs",
      sha384(include_bytes!("../migrations/1153_document_word_docs.sql")),
    ),
    (
      1154,
      "comments word external author",
      sha384(include_bytes!("../migrations/1154_comments_word_external_author.sql")),
    ),
    (
      1155,
      "template slot overrides",
      sha384(include_bytes!("../migrations/1155_template_slot_overrides.sql")),
    ),
    (
      1156,
      "docs editor kind and text doc consolidation",
      sha384(include_bytes!(
        "../migrations/1156_docs_editor_kind_and_text_doc_consolidation.sql"
      )),
    ),
    (
      1157,
      "email document type seed",
      sha384(include_bytes!("../migrations/1157_email_document_type_seed.sql")),
    ),
  ]
}

async fn assert_current_ledger(pool: &PgPool) {
  let actual = ledger_snapshot(pool).await;
  let expected = expected_ledger();
  assert_eq!(actual.len(), expected.len());
  for ((version, description, success, checksum), expected) in actual.iter().zip(expected) {
    assert_eq!(
      (*version, description.as_str(), *success),
      (expected.0, expected.1, true)
    );
    assert_eq!(checksum.as_slice(), expected.2.as_slice());
  }
}

async fn assert_forward_schema(pool: &PgPool) {
  let scope_contract: (bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       (SELECT column_default LIKE '%git-sync-manifest.json%' FROM information_schema.columns
        WHERE table_schema='public' AND table_name='git_sync_profiles' AND column_name='manifest_path'),
       (SELECT column_default LIKE '%0%' FROM information_schema.columns
        WHERE table_schema='public' AND table_name='git_sync_profiles' AND column_name='scope_revision'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='git_sync_scope_exclusions'::regclass
         AND conname='git_sync_scope_exclusions_profile_id_fkey' AND confdeltype='c'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='git_sync_scope_exclusions'::regclass
         AND conname='git_sync_scope_exclusions_destination_profile_id_fkey' AND confdeltype='n'),
       NOT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='git_sync_scope_exclusions'::regclass
         AND conname LIKE '%originating_operation%' AND contype <> 'n')",
  )
  .fetch_one(pool)
  .await
  .expect("read Git-Sync profile scope migration contract");
  assert_eq!(scope_contract, (true, true, true, true, true));
  let lifetime_guard: bool = sqlx::query_scalar(
    "SELECT EXISTS(SELECT 1 FROM pg_constraint
     WHERE conrelid = 'git_sync_profiles'::regclass
       AND conname = 'git_sync_profiles_active_credential_fkey'
       AND condeferrable AND condeferred AND convalidated AND confdeltype = 'a')",
  )
  .fetch_one(pool)
  .await
  .expect("read shared credential lifetime guard");
  assert!(lifetime_guard);
  let contextual_receipt_contract:(bool,bool)=sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
      AND conname='workspace_starter_applications_operation_check' AND convalidated AND pg_get_constraintdef(oid) LIKE '%prepare_documents%'),
     EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
      AND conname='workspace_starter_applications_context_documents_check' AND convalidated
      AND pg_get_constraintdef(oid) LIKE '%projectCreated%' AND pg_get_constraintdef(oid) LIKE '%false%'
      AND pg_get_constraintdef(oid) LIKE '%target%' AND pg_get_constraintdef(oid) LIKE '%jsonb_array_length%')"
  ).fetch_one(pool).await.expect("same ledger supports bounded documents without a Project ACK");
  assert_eq!(contextual_receipt_contract, (true, true));
  let starter_columns: Vec<(String, String, String)> = sqlx::query_as(
    "SELECT column_name, data_type, is_nullable FROM information_schema.columns
     WHERE table_schema='public' AND table_name='workspace_starter_applications'
       AND column_name IN ('project_plan','project_result_ids','project_admission','project_state','project_progress','workspace_plan')
     ORDER BY column_name",
  )
  .fetch_all(pool)
  .await
  .expect("read optional Project plans and component progress on the existing Workspace ledger");
  assert_eq!(
    starter_columns,
    [
      ("project_admission", "jsonb", "YES"),
      ("project_plan", "jsonb", "YES"),
      ("project_progress", "jsonb", "YES"),
      ("project_result_ids", "jsonb", "YES"),
      ("project_state", "text", "YES"),
      ("workspace_plan", "jsonb", "YES"),
    ]
    .map(|(name, kind, nullable)| (name.to_owned(), kind.to_owned(), nullable.to_owned()))
  );
  let starter_identity_contract: (bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM pg_index WHERE indexrelid='workspace_starter_applications_created_workspace_unique'::regclass
       AND indrelid='workspace_starter_applications'::regclass AND indisunique
       AND pg_get_indexdef(indexrelid) LIKE '%(workspace_id)%'
       AND pg_get_expr(indpred,indrelid) LIKE '%operation = %create_workspace%'),
     NOT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
       AND conname='workspace_starter_applications_workspace_id_key'),
     EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
       AND contype='p' AND pg_get_constraintdef(oid)='PRIMARY KEY (actor_id, operation, request_id)')",
  )
  .fetch_one(pool)
  .await
  .expect("read operation-scoped request identity and allocation-only Workspace uniqueness");
  assert_eq!(starter_identity_contract, (true, true, true));
  let starter_plan_contract: (bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
       AND conname='workspace_starter_applications_operation_check' AND convalidated
       AND pg_get_constraintdef(oid) LIKE '%create_workspace%' AND pg_get_constraintdef(oid) LIKE '%create_project%'),
     EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
       AND conname='workspace_starter_applications_workspace_plan_check' AND convalidated
       AND pg_get_constraintdef(oid) LIKE '%create_workspace%' AND pg_get_constraintdef(oid) LIKE '%4194304%'),
     EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='workspace_starter_applications'::regclass
       AND conname='workspace_starter_applications_project_shape' AND convalidated
       AND pg_get_constraintdef(oid) LIKE '%workspace_plan%project%'
       AND pg_get_constraintdef(oid) LIKE '%project_result_ids IS NOT NULL%'
       AND pg_get_constraintdef(oid) LIKE '%project_admission IS NOT NULL%'
       AND pg_get_constraintdef(oid) LIKE '%project_progress IS NOT NULL%'
       AND pg_get_constraintdef(oid) LIKE '%stop_requested%'
       AND pg_get_constraintdef(oid) LIKE '%32768%'
       AND pg_get_constraintdef(oid) LIKE '%8192%'
       AND pg_get_constraintdef(oid) LIKE '%131072%')",
  )
  .fetch_one(pool)
  .await
  .expect("read bounded composed/unbound Project plans and mandatory native progress guards");
  assert_eq!(starter_plan_contract, (true, true, true));

  let capture_contract: (bool, bool, i64, i64) = sqlx::query_as(
    "SELECT to_regclass('public.database_row_source_links') IS NOT NULL, to_regclass('public.database_task_capture_receipts') IS NOT NULL, (SELECT count(*) FROM pg_constraint WHERE conrelid='database_task_capture_receipts'::regclass AND contype='f' AND confrelid IN ('users'::regclass,'workspaces'::regclass) AND confdeltype='c'), (SELECT count(*) FROM pg_constraint WHERE conrelid='database_task_capture_receipts'::regclass AND contype='f' AND confrelid IN ('workspace_database_rows'::regclass,'workspace_databases'::regclass,'docs'::regclass))",
  ).fetch_one(pool).await.expect("capture tables and purge-surviving receipt foreign keys");
  assert_eq!(capture_contract, (true, true, 2, 0));

  let okf_contract: (bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM information_schema.columns WHERE table_name='document_status_value' AND column_name='okf_status' AND is_nullable='NO' AND column_default LIKE '%draft%'), EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='document_status_value'::regclass AND conname='document_status_value_okf_status_check' AND convalidated), NOT EXISTS(SELECT 1 FROM document_status_value WHERE okf_status <> CASE WHEN key IN ('current','approved','released','active') THEN 'stable' WHEN key IN ('outdated','superseded','obsolete','archived') THEN 'deprecated' ELSE 'draft' END)",
  ).fetch_one(pool).await.expect("constrained OKF column and initial preset mappings");
  assert_eq!(okf_contract, (true, true, true));
  let terminal_contract: (bool, bool, bool) = sqlx::query_as("SELECT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='users'::regclass AND conname='users_deleted_account_shape' AND convalidated), EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='sessions'::regclass AND tgname='guard_account_user_id' AND tgenabled='O'), NOT EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid IN ('comments'::regclass,'comment_attachments'::regclass,'workspace_invite_links'::regclass) AND tgfoid='guard_operational_account_reference()'::regprocedure)")
    .fetch_one(pool).await.expect("terminal identity and operational-only guard schema");
  assert_eq!(terminal_contract, (true, true, true));

  let forward_contract: (bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS (SELECT 1 FROM pg_constraint WHERE conname='workspace_database_views_view_kind_check' AND convalidated AND pg_get_constraintdef(oid) LIKE '%gantt%'), to_regclass('public.git_token_rotation') IS NOT NULL, to_regclass('public.workspace_tag_identities') IS NOT NULL, EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspaces' AND column_name='description' AND is_nullable='NO' AND column_default IS NOT NULL), EXISTS (SELECT 1 FROM pg_constraint WHERE conname='workspaces_description_length' AND convalidated AND pg_get_constraintdef(oid) LIKE '%char_length(description) <= 2000%')",
  )
  .fetch_one(pool)
  .await
  .expect("read regular forward-migration contract");
  assert_eq!(forward_contract, (true, true, true, true, true));
  let calendar_delete_contract: (bool, bool) = sqlx::query_as(
    "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='calendar_pending_writes' AND column_name='event_id' AND is_nullable='YES'), EXISTS (SELECT 1 FROM pg_constraint WHERE conname='calendar_pending_writes_detached_delete_check' AND convalidated)",
  )
  .fetch_one(pool)
  .await
  .expect("read detached calendar delete migration contract");
  assert_eq!(calendar_delete_contract, (true, true));
  let history_capture_contract: (bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='document_workspace_settings' AND column_name='edit_capture_enabled' AND is_nullable='YES'), EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='document_workspace_settings' AND column_name='edit_capture_interval_ms' AND is_nullable='YES'), EXISTS (SELECT 1 FROM pg_constraint WHERE conname='document_workspace_settings_edit_capture_interval_ms_check' AND convalidated)",
  )
  .fetch_one(pool)
  .await
  .expect("read document-history edit-capture migration contract");
  assert_eq!(history_capture_contract, (true, true, true));
  let history_provenance_contract: (bool, bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='doc_histories' AND column_name='origin' AND is_nullable='YES'), EXISTS (SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='doc_histories' AND column_name='actor_id' AND is_nullable='YES'), EXISTS (SELECT 1 FROM pg_constraint WHERE conname='doc_histories_origin_check' AND convalidated), EXISTS (SELECT 1 FROM pg_constraint WHERE conname='doc_histories_actor_id_fkey' AND confdeltype='n')",
  )
  .fetch_one(pool)
  .await
  .expect("read document-history provenance migration contract");
  assert_eq!(history_provenance_contract, (true, true, true, true));
  let edit_capture_due_contract: (bool, bool, bool, bool) = sqlx::query_as(
    "SELECT to_regclass('public.document_edit_capture_state') IS NOT NULL,
            to_regclass('public.document_edit_capture_state_due_idx') IS NOT NULL,
            to_regclass('public.document_edit_capture_runtime') IS NOT NULL,
            EXISTS (SELECT 1 FROM pg_constraint WHERE conname='document_edit_capture_state_doc_id_fkey' AND confdeltype='c')",
  )
  .fetch_one(pool)
  .await
  .expect("read document edit-capture due-state contract");
  assert_eq!(edit_capture_due_contract, (true, true, true, true));
  let performance_index_contract: (bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT to_regclass('public.idx_doc_preview_excerpts_doc_id') IS NOT NULL,
            to_regclass('public.idx_workspace_template_instances_ws_doc_id') IS NOT NULL,
            to_regclass('public.idx_page_registration_evidence_ws_state') IS NOT NULL,
            to_regclass('public.idx_outbox_events_pending_broadcast_agg') IS NOT NULL,
            to_regclass('public.idx_docs_created_by') IS NOT NULL,
            to_regclass('public.idx_docs_updated_by') IS NOT NULL,
            to_regclass('public.idx_docs_responsible_user_id') IS NOT NULL,
            pg_get_functiondef('public.invalidate_document_blob_usage()'::regprocedure) LIKE '%NEW.doc_id = NEW.workspace_id%'",
  )
  .fetch_one(pool)
  .await
  .expect("read performance index and blob usage trigger contract");
  assert_eq!(
    performance_index_contract,
    (true, true, true, true, true, true, true, true)
  );
  let search_reconcile_index_contract: (bool, bool, bool) = sqlx::query_as(
    "SELECT to_regclass('public.idx_search_content_doc_id') IS NOT NULL,
            to_regclass('public.idx_docs_search_ineligible_id') IS NOT NULL,
            to_regclass('public.idx_page_registration_evidence_moved_doc') IS NOT NULL",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1125 search reconcile index contract");
  assert_eq!(search_reconcile_index_contract, (true, true, true));
  let doc_kind_contract: (bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.docs'::regclass AND conname='docs_doc_kind_check' AND convalidated),
            EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.docs'::regclass AND conname='docs_system_kind_invariant' AND convalidated),
            to_regclass('public.idx_docs_workspace_live_kind') IS NOT NULL,
            EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='docs_01_materialize_external_id'),
            EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='docs_02_classify_system_doc_kind'),
            EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='docs_03_guard_doc_kind_transition'),
            EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.document_template_state'::regclass AND conname='document_template_state_doc_id_doc_kind_fkey' AND condeferrable AND condeferred AND confdeltype='c' AND convalidated),
            EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='trg_docs_assert_template_state_exists')
              AND EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.document_template_state'::regclass AND tgname='trg_document_template_state_assert_not_orphaned_template')",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1126 doc_kind and template cutover contract");
  assert_eq!(doc_kind_contract, (true, true, true, true, true, true, true, true));
  let overview_and_row_contract: (bool, bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT to_regclass('public.workspace_overview_documents') IS NOT NULL,
            to_regclass('public.legacy_overview_migration_queue') IS NOT NULL,
            EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_overview_documents'::regclass AND conname='workspace_overview_documents_doc_fk' AND condeferrable AND condeferred AND confdeltype='a' AND convalidated),
            to_regclass('public.uq_workspace_overview_documents_root_live') IS NOT NULL
              AND to_regclass('public.uq_workspace_overview_documents_folder_live') IS NOT NULL,
            EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspace_database_rows' AND column_name='owns_content_doc' AND is_nullable='NO')
              AND EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspace_database_rows' AND column_name='owned_doc_kind' AND is_generated='ALWAYS'),
            EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_database_rows'::regclass AND conname='workspace_database_rows_doc_id_fkey' AND condeferrable AND condeferred AND confdeltype='a' AND convalidated)
              AND EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_database_rows'::regclass AND conname='workspace_database_rows_owned_doc_fkey' AND condeferrable AND condeferred AND confdeltype='a' AND convalidated),
            to_regclass('public.uq_workspace_database_rows_owned_doc') IS NOT NULL,
            EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='trg_docs_clear_attached_database_rows_on_delete'),
            EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_profiles' AND column_name='force_full_projection' AND is_nullable='NO')",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1127 overview and database row ownership contract");
  assert_eq!(
    overview_and_row_contract,
    (true, true, true, true, true, true, true, true, true)
  );
  let okf_import_contract: (bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspace_imports' AND column_name='target_mode' AND is_nullable='NO'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspace_imports' AND column_name='target_folder_id' AND is_nullable='YES'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='workspace_imports' AND column_name='placement_mode' AND is_nullable='NO'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_imports'::regclass AND conname='workspace_imports_selected_format_check' AND pg_get_constraintdef(oid) LIKE '%okf_bundle%' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_imports'::regclass AND conname='workspace_imports_existing_target_guard' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_imports'::regclass AND conname='workspace_imports_existing_format_guard' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_imports'::regclass AND conname='workspace_imports_new_workspace_folder_guard' AND convalidated),
       EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.workspaces'::regclass AND tgname='trg_workspaces_cancel_existing_imports_on_delete')",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1128 workspace import okf bundle contract");
  assert_eq!(okf_import_contract, (true, true, true, true, true, true, true, true));
  let hardening_contract: (bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.docs'::regclass AND conname='chk_docs_public_mode_non_sentinel' AND convalidated),
       EXISTS(SELECT 1 FROM pg_trigger WHERE tgrelid='public.docs'::regclass AND tgname='trg_docs_clear_attached_database_rows_on_delete' AND pg_get_triggerdef(oid) LIKE '%<> ''database_row''%'),
       EXISTS(SELECT 1 FROM pg_proc WHERE proname='document_metadata_rematerialize_workspace_defaults' AND pg_get_functiondef(oid) LIKE '%doc_kind IN (''content'', ''template'')%'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.workspace_imports'::regclass AND conname='workspace_imports_existing_target_guard' AND pg_get_constraintdef(oid) LIKE '%cleanup_required%' AND convalidated)",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1129 doc_kind and okf hardening contract");
  assert_eq!(hardening_contract, (true, true, true, true));
  let git_sync_hierarchy_contract: (bool, bool, bool, bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_bindings'::regclass AND conname='git_sync_binding_shape' AND pg_get_constraintdef(oid) LIKE '%binary_document%' AND convalidated),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_document_bindings' AND column_name='source_format' AND column_default LIKE '%markdown%'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_document_bindings' AND column_name='baseline_myoxus_path'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.blobs'::regclass AND conname='chk_blobs_extracted_search_text_size' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_profiles'::regclass AND conname='chk_git_sync_profiles_office_sync_mode' AND pg_get_constraintdef(oid) LIKE '%convert_documents_only%' AND convalidated),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_profiles' AND column_name='office_sync_mode' AND is_nullable='YES'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_profiles' AND column_name='standalone_file_mode' AND is_nullable='YES'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_profiles'::regclass AND conname='chk_git_sync_profiles_standalone_file_mode' AND convalidated),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_runs' AND column_name='file_diagnostics_json' AND is_nullable='NO'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_conflicts' AND column_name='myoxus_repo_path'),
       EXISTS(SELECT 1 FROM pg_indexes WHERE schemaname='public' AND tablename='git_sync_bindings' AND indexname='idx_git_sync_bindings_source_blob_key')",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1131/1132 git sync hierarchy and file handling inheritance contract");
  assert_eq!(
    git_sync_hierarchy_contract,
    (true, true, true, true, true, true, true, true, true, true, true)
  );
  let git_sync_baselines_and_promotions_contract: (bool, bool, bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_file_baselines' AND column_name='repo_path' AND is_nullable='NO'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_file_baselines'::regclass AND conname='git_sync_file_baselines_repo_path_nonempty' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_file_baselines'::regclass AND conname='git_sync_file_baselines_profile_id_repo_path_key' AND contype='u' AND convalidated),
       NOT EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_file_baselines'::regclass AND conname='git_sync_file_baselines_profile_id_blob_key_key'),
       EXISTS(SELECT 1 FROM information_schema.columns WHERE table_schema='public' AND table_name='git_sync_blob_promotions' AND column_name='run_id' AND is_nullable='YES'),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_blob_promotions'::regclass AND conname='git_sync_blob_promotions_run_id_fkey' AND confdeltype='r' AND convalidated),
       EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='public.git_sync_blob_promotions'::regclass AND conname='git_sync_blob_promotions_run_id_final_key_key' AND contype='u' AND convalidated),
       to_regclass('public.idx_git_sync_blob_promotions_recovery') IS NOT NULL",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1140 per-path file baselines and nullable promotion run_id contract");
  assert_eq!(
    git_sync_baselines_and_promotions_contract,
    (true, true, true, true, true, true, true, true)
  );
  let saml_member_source_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS(
       SELECT 1
         FROM pg_enum e
         JOIN pg_type t ON t.oid = e.enumtypid
         JOIN pg_namespace n ON n.oid = t.typnamespace
        WHERE n.nspname = 'public'
          AND t.typname = 'organization_unit_member_source'
          AND e.enumlabel = 'saml'
     )",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1141 organization_unit_member_source saml enum value");
  assert!(saml_member_source_exists);
  let mfa_triggers: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'public' AND c.relname IN ('user_mfa_totp', 'user_mfa_recovery_codes', 'user_webauthn_credentials', 'scim_user_mappings') AND t.tgname = 'guard_account_user_id' AND NOT t.tgisinternal",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1142/1143/1145 operational account guard triggers");
  assert_eq!(mfa_triggers, 4);
  let scim_token_guard_triggers: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM pg_trigger t JOIN pg_class c ON c.oid = t.tgrelid JOIN pg_namespace n ON n.oid = c.relnamespace WHERE n.nspname = 'public' AND c.relname = 'scim_tokens' AND NOT t.tgisinternal",
  )
  .fetch_one(pool)
  .await
  .expect("verify scim_tokens.created_by has no operational account trigger");
  assert_eq!(scim_token_guard_triggers, 0);
  let audit_siem_watermark_row: (i64, bool) = sqlx::query_as(
    "SELECT (SELECT count(*) FROM public.audit_siem_watermark WHERE id = 1),
            to_regclass('public.idx_admin_audit_log_created_id') IS NOT NULL",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1146 audit_siem_watermark singleton and composite cursor index");
  assert_eq!(audit_siem_watermark_row, (1, true));
  let guide_search_migration: (String, String) = sqlx::query_as(
    "SELECT pg_get_indexdef('public.idx_docs_search_ineligible_id'::regclass),
            pg_get_functiondef('public.enqueue_document_field_search_refresh(uuid, uuid, uuid)'::regprocedure)",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1147 searchable guide index and refresh function");
  assert!(
    guide_search_migration.0.contains("'guide'"),
    "idx_docs_search_ineligible_id must exempt guide docs: {}",
    guide_search_migration.0
  );
  assert!(
    guide_search_migration.1.contains("'guide'"),
    "enqueue_document_field_search_refresh must include guide docs: {}",
    guide_search_migration.1
  );
  let glirulus_2_1_schema: (String, String, String, bool, bool, bool, Option<String>) = sqlx::query_as(
    "SELECT
       (SELECT data_type FROM information_schema.columns WHERE table_schema='public' AND table_name='sayiir_workflow_claims' AND column_name='generation'),
       (SELECT data_type FROM information_schema.columns WHERE table_schema='public' AND table_name='sayiir_workflow_snapshots' AND column_name='history_version'),
       (SELECT data_type FROM information_schema.columns WHERE table_schema='public' AND table_name='sayiir_workflow_snapshot_history' AND column_name='version'),
       to_regclass('public.idx_snapshots_atsignal_ready') IS NOT NULL,
       to_regclass('public.idx_events_unconsumed') IS NOT NULL,
       to_regclass('public.idx_snapshots_dispatch_oldest') IS NOT NULL,
       obj_description('public.sayiir_workflow_snapshots'::regclass, 'pg_class')",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1148 Glirulus 2.1.0 schema alignment");
  assert_eq!(
    glirulus_2_1_schema,
    (
      "bigint".to_string(),
      "bigint".to_string(),
      "bigint".to_string(),
      true,
      true,
      true,
      Some("myoxus-runtime-schema:2;glirulus:2.1.0".to_string()),
    )
  );
  let document_review_v1_schema: (i64, bool, bool, bool, String, String) = sqlx::query_as(
    "SELECT
       (SELECT count(*) FROM information_schema.columns
        WHERE table_schema='public' AND table_name='workspace_automation_runs'
          AND column_name IN (
            'review_source_doc_id',
            'review_reviewer_id',
            'review_snapshot_history_id',
            'review_approved_version_id',
            'review_approved_version_history_id',
            'review_approved_version_label',
            'review_automation_outcomes_json'
          )),
       to_regclass('public.workspace_automation_review_source_doc') IS NOT NULL,
       to_regclass('public.workspace_automation_review_reviewer_queue') IS NOT NULL,
       to_regclass('public.workspace_automation_review_requester_queue') IS NOT NULL,
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.scheduling_schedules'::regclass
          AND conname='scheduling_target_shape' AND convalidated),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.outbox_events'::regclass
          AND conname='chk_outbox_events_event_type' AND convalidated)",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1149 document review production schema");
  assert_eq!(document_review_v1_schema.0, 7);
  assert!(document_review_v1_schema.1);
  assert!(document_review_v1_schema.2);
  assert!(document_review_v1_schema.3);
  assert!(document_review_v1_schema.4.contains("'document_review_reminder'"));
  assert!(document_review_v1_schema.4.contains("'calendar_protocol'"));
  assert!(document_review_v1_schema.5.contains("'document_review_notification'"));
  assert!(document_review_v1_schema.5.contains("'document_review_reminder_due'"));
  assert!(document_review_v1_schema.5.contains("'mcp_api_key_created'"));
  let meeting_scheduling_schema: (bool, bool, bool, bool, bool, bool, bool, String, String, String) = sqlx::query_as(
    "SELECT
       EXISTS(SELECT 1 FROM information_schema.columns
        WHERE table_schema='public' AND table_name='calendar_accounts'
          AND column_name='share_free_busy' AND data_type='boolean'
          AND is_nullable='NO' AND column_default='false'),
       EXISTS(SELECT 1 FROM information_schema.columns
        WHERE table_schema='public' AND table_name='calendar_event_source_links'
          AND column_name='occurrence_start' AND data_type='timestamp with time zone'
          AND is_nullable='YES'),
       to_regclass('public.calendar_event_source_links_minutes_occurrence_uidx') IS NOT NULL,
       to_regclass('public.calendar_event_source_links_minutes_single_uidx') IS NOT NULL,
       to_regclass('public.calendar_protocol_definitions') IS NOT NULL,
       EXISTS(SELECT 1 FROM pg_trigger
        WHERE tgrelid='public.calendar_protocol_definitions'::regclass
          AND tgname='calendar_protocol_definition_deleted' AND NOT tgisinternal),
       EXISTS(SELECT 1 FROM pg_constraint
        WHERE conrelid='public.calendar_protocol_definitions'::regclass
          AND conname='calendar_protocol_definitions_confirmed_by_fkey'
          AND confdeltype='n' AND convalidated),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.workspace_automation_runs'::regclass
          AND conname='workspace_automation_runs_origin_shape' AND convalidated),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.workspace_automation_runs'::regclass
          AND conname='workspace_automation_scheduling_origin' AND convalidated),
       (SELECT generation_expression FROM information_schema.columns
        WHERE table_schema='public' AND table_name='workspace_automation_runs'
          AND column_name='scheduling_generation')",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1152 meeting scheduling and protocols schema");
  assert_eq!(
    (
      meeting_scheduling_schema.0,
      meeting_scheduling_schema.1,
      meeting_scheduling_schema.2,
      meeting_scheduling_schema.3,
      meeting_scheduling_schema.4,
      meeting_scheduling_schema.5,
      meeting_scheduling_schema.6,
    ),
    (true, true, true, true, true, true, true)
  );
  assert!(meeting_scheduling_schema.7.contains("'calendar_protocol'"));
  assert!(meeting_scheduling_schema.8.contains("'calendar_protocol'"));
  assert!(meeting_scheduling_schema.9.contains("calendarProtocol"));
  let import_selected_format_def: String = sqlx::query_scalar(
    "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'workspace_imports_selected_format_check' AND convalidated",
  )
  .fetch_one(pool)
  .await
  .expect("read migration 1144 workspace_imports_selected_format_check");
  assert!(import_selected_format_def.contains("'notion_zip'"));
  assert!(import_selected_format_def.contains("'confluence_zip'"));
  let import_existing_guard_def: String = sqlx::query_scalar(
    "SELECT pg_get_constraintdef(oid) FROM pg_constraint WHERE conname = 'workspace_imports_existing_format_guard' AND convalidated",
  )
  .fetch_one(pool)
  .await
  .expect("read workspace_imports_existing_format_guard");
  assert!(import_existing_guard_def.contains("'okf_bundle'"));
  assert!(!import_existing_guard_def.contains("'notion_zip'"));
  assert!(!import_existing_guard_def.contains("'confluence_zip'"));
  let guide_contract: Vec<(String, i32, String)> = sqlx::query_as(
    "SELECT e.slug, e.builder_version, e.provisioning_mode FROM template_catalog_entries e WHERE e.source = 'builtin' AND e.apply_to_new_workspaces IS NOT NULL AND e.slug IN ('agile-retro', 'agile-standup', 'databases-guide-myoxus', 'getting-started-myoxus', 'meeting-notes', 'meeting-templates-myoxus', 'using-folders-myoxus', 'welcome-myoxus') ORDER BY e.slug",
  )
  .fetch_all(pool)
  .await
  .expect("read meeting and onboarding registry contracts");
  assert_eq!(
    guide_contract,
    [
      ("agile-retro", 4, "managed_until_local_edit"),
      ("agile-standup", 4, "managed_until_local_edit"),
      ("databases-guide-myoxus", 2, "seed_once"),
      ("getting-started-myoxus", 4, "seed_once"),
      ("meeting-notes", 4, "managed_until_local_edit"),
      ("meeting-templates-myoxus", 3, "seed_once"),
      ("using-folders-myoxus", 3, "seed_once"),
      ("welcome-myoxus", 4, "seed_once"),
    ]
    .map(|(slug, version, policy)| (slug.to_owned(), version, policy.to_owned()))
  );
  let text_doc_schema: (
    bool,
    bool,
    bool,
    bool,
    bool,
    bool,
    i64,
    String,
    String,
    String,
    String,
    String,
  ) = sqlx::query_as(
    "SELECT
       to_regclass('public.document_text_docs') IS NOT NULL,
       to_regclass('public.document_text_doc_packages') IS NOT NULL,
       to_regclass('public.document_text_doc_packages_object_key_idx') IS NOT NULL,
       to_regclass('public.doc_history_blob_pins') IS NOT NULL,
       to_regclass('public.doc_history_blob_pins_blob_idx') IS NOT NULL,
       to_regclass('public.doc_histories_text_doc_package') IS NOT NULL,
       (SELECT count(*) FROM information_schema.columns
        WHERE table_schema='public' AND table_name='doc_histories'
          AND column_name IN ('text_doc_package_id', 'text_doc_is_original')),
       pg_get_functiondef('public.workspace_snapshot_bytes(uuid)'::regprocedure),
       pg_get_functiondef('public.release_text_doc_package(uuid, uuid)'::regprocedure),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.workspace_content_operation_staging'::regclass
          AND conname='workspace_content_operation_staging_resource_kind_check' AND convalidated),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.workspace_content_operation_compensations'::regclass
          AND conname='workspace_content_operation_compensations_target_kind_check' AND convalidated),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.workspace_content_operation_mappings'::regclass
          AND conname='workspace_content_operation_mappings_target_kind_check' AND convalidated)",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1156 document_text_docs schema");
  assert_eq!(
    (
      text_doc_schema.0,
      text_doc_schema.1,
      text_doc_schema.2,
      text_doc_schema.3,
      text_doc_schema.4,
      text_doc_schema.5,
      text_doc_schema.6,
    ),
    (true, true, true, true, true, true, 2)
  );
  assert!(text_doc_schema.7.contains("document_text_doc_packages"));
  assert!(text_doc_schema.8.contains("workspace_storage_stats"));
  assert!(text_doc_schema.9.contains("'text_doc_package'"));
  assert!(text_doc_schema.10.contains("'text_doc_package'"));
  assert!(!text_doc_schema.11.contains("'text_doc_package'"));
  assert!(!text_doc_schema.11.contains("'word_doc_package'"));

  let editor_kind_schema: (bool, bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       to_regclass('public.idx_docs_workspace_live_kind_editor') IS NOT NULL,
       to_regclass('public.document_word_docs') IS NULL,
       to_regclass('public.document_word_doc_packages') IS NULL,
       to_regprocedure('public.enforce_doc_editor_exclusivity()') IS NULL,
       EXISTS (
         SELECT 1 FROM pg_trigger
         WHERE tgrelid = 'public.docs'::regclass
           AND tgname = 'docs_04_guard_editor_kind_transition'
           AND NOT tgisinternal
       ),
       EXISTS (
         SELECT 1 FROM pg_constraint
         WHERE conname IN (
           'docs_editor_kind_check',
           'docs_editor_kind_scope_check',
           'docs_id_editor_kind_key',
           'document_workbooks_doc_id_editor_kind_fkey',
           'document_text_docs_doc_id_editor_kind_fkey'
         ) AND convalidated
       )",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1156 docs.editor_kind schema");
  assert_eq!(editor_kind_schema, (true, true, true, true, true, true));

  let comment_ext_schema: (String, Option<String>, bool, bool, bool) = sqlx::query_as(
    "SELECT
       (SELECT is_nullable FROM information_schema.columns
        WHERE table_schema='public' AND table_name='comments' AND column_name='author_id'),
       (SELECT pg_get_constraintdef(oid) FROM pg_constraint
        WHERE conrelid='public.comments'::regclass
          AND conname='comments_author_or_external_check' AND convalidated),
       (SELECT count(*) = 2 FROM information_schema.columns
        WHERE table_schema='public' AND table_name='comments'
          AND column_name IN ('external_author', 'text_doc_durable_id')),
       to_regclass('public.comments_doc_text_doc_durable_id_uidx') IS NOT NULL,
       EXISTS (
         SELECT 1 FROM pg_constraint
         WHERE conrelid='public.comments'::regclass
           AND conname='comments_author_id_fkey' AND convalidated
       )",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1156 comments_doc_text_doc_durable_id schema");
  assert_eq!(comment_ext_schema.0, "YES");
  assert!(comment_ext_schema.1.is_some());
  assert!(comment_ext_schema.2);
  assert!(comment_ext_schema.3);
  assert!(comment_ext_schema.4);

  // Verify migration 1157: built-in `email` business document type seeded cleanly.
  let email_doc_type: (Uuid, String, Option<String>, Option<String>, bool, bool) = sqlx::query_as(
    "SELECT id, label, description, icon, is_active, is_suggested
     FROM document_type_definition
     WHERE key = 'email'",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1157 email document_type_definition seed");
  assert_eq!(
    email_doc_type.0,
    Uuid::parse_str("9d7e3a12-4c8b-4e6f-a1b2-7f4e9c2d8105").expect("static email type uuid")
  );
  assert_eq!(email_doc_type.1, "E-Mail");
  assert_eq!(
    email_doc_type.2.as_deref(),
    Some("Importierte oder archivierte E-Mail-Korrespondenz.")
  );
  assert_eq!(email_doc_type.3.as_deref(), Some("mail"));
  assert!(email_doc_type.4);
  assert!(email_doc_type.5);

  // Verify migration 1155: single sparse-override table with 0 stock rows,
  // scope CHECK ('mail','html'), composite PK (scope, slot_path), and FK ON DELETE SET NULL.
  let slot_override_schema: (bool, i64, bool, bool, bool) = sqlx::query_as(
    "SELECT
       to_regclass('public.template_slot_overrides') IS NOT NULL,
       (SELECT count(*) FROM template_slot_overrides),
       EXISTS (
         SELECT 1 FROM pg_constraint
         WHERE conrelid='public.template_slot_overrides'::regclass
           AND contype='p'
           AND pg_get_constraintdef(oid) = 'PRIMARY KEY (scope, slot_path)'
       ),
       EXISTS (
         SELECT 1 FROM pg_constraint
         WHERE conrelid='public.template_slot_overrides'::regclass
           AND contype='c' AND convalidated
           AND pg_get_constraintdef(oid) LIKE '%mail%'
           AND pg_get_constraintdef(oid) LIKE '%html%'
       ),
       EXISTS (
         SELECT 1 FROM pg_constraint
         WHERE conrelid='public.template_slot_overrides'::regclass
           AND contype='f' AND confdeltype='n' AND convalidated
       )",
  )
  .fetch_one(pool)
  .await
  .expect("verify migration 1155 template_slot_overrides schema");
  assert!(slot_override_schema.0, "template_slot_overrides table must exist");
  assert_eq!(
    slot_override_schema.1, 0,
    "template_slot_overrides must contain 0 stock rows after migration"
  );
  assert!(
    slot_override_schema.2,
    "composite PRIMARY KEY (scope, slot_path) must exist"
  );
  assert!(slot_override_schema.3, "scope CHECK constraint must be validated");
  assert!(slot_override_schema.4, "updated_by FK must use ON DELETE SET NULL");
}

#[tokio::test]
async fn fresh_database_reaches_current_schema_idempotently() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("fresh").await?;
    pools.push(pool.clone());
    let empty = myoxus_infrastructure::migrations::inspect(&pool).await.unwrap();
    assert_eq!(empty.ledger_class, "empty");
    assert_eq!(empty.highest_applied, None);
    assert_eq!(empty.pending_versions.first(), Some(&1000));
    assert!(
      relation_snapshot(&pool).await.is_empty(),
      "inspection must not create even the ledger"
    );
    myoxus_infrastructure::migrations::run(&pool).await.unwrap();
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;
    let relations = relation_snapshot(&pool).await;
    let ledger = ledger_snapshot(&pool).await;
    let current = myoxus_infrastructure::migrations::inspect(&pool).await.unwrap();
    assert!(current.pending_versions.is_empty());
    assert_eq!(current.highest_applied, ledger.last().map(|entry| entry.0));
    assert_eq!(ledger_snapshot(&pool).await, ledger);
    assert_eq!(relation_snapshot(&pool).await, relations);

    myoxus_infrastructure::migrations::run(&pool).await.unwrap();
    assert_current_ledger(&pool).await;
    assert_eq!(relation_snapshot(&pool).await, relations);

    // Verify DKO-01 runtime DB invariants on a fresh schema:
    // 1. System docs and guides skip business-metadata defaults.
    // 2. System transitions are forbidden; guide transitions require set_config.
    // 3. `docs.doc_kind = 'template'` <-> `document_template_state` is 1:1 deferred.
    let ws = Uuid::new_v4();
    let user = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id, email, name) VALUES ($1, $2, 'DKO1')")
      .bind(user)
      .bind(format!("dko1-{user}@test.invalid"))
      .execute(&pool)
      .await?;
    sqlx::query("INSERT INTO workspaces(id, owner_user_id, name) VALUES ($1, $2, 'DKO1 WS')")
      .bind(ws)
      .bind(user)
      .execute(&pool)
      .await?;

    // Workspace root inserted without is_workspace_root=true normalizes to root + system, skipping defaults.
    let (root_is_root, root_kind, root_status): (bool, String, Option<Uuid>) = sqlx::query_as(
      "INSERT INTO docs(id, workspace_id, title, created_by) VALUES ($1, $1, 'Root', $2)
       RETURNING is_workspace_root, doc_kind, status_id",
    )
    .bind(ws)
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!((root_is_root, root_kind.as_str(), root_status), (true, "system", None));

    // db$* external_id auto-classifies as system and skips defaults.
    let folder_doc = Uuid::new_v4();
    let (sys_kind, sys_status): (String, Option<Uuid>) = sqlx::query_as(
      "INSERT INTO docs(id, workspace_id, external_id, title, created_by) VALUES ($1, $2, $3, 'Folders', $4)
       RETURNING doc_kind, status_id",
    )
    .bind(folder_doc)
    .bind(ws)
    .bind(format!("db${ws}$folders"))
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!((sys_kind.as_str(), sys_status), ("system", None));

    // Ordinary content materializes defaults; guide skips defaults.
    let content_doc = Uuid::new_v4();
    let content_status: Option<Uuid> = sqlx::query_scalar(
      "INSERT INTO docs(id, workspace_id, title, created_by) VALUES ($1, $2, 'Normal', $3) RETURNING status_id",
    )
    .bind(content_doc)
    .bind(ws)
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert!(
      content_status.is_some(),
      "content documents must materialize default status"
    );

    let guide_doc = Uuid::new_v4();
    let (guide_kind, guide_status): (String, Option<Uuid>) = sqlx::query_as(
      "INSERT INTO docs(id, workspace_id, doc_kind, title, created_by) VALUES ($1, $2, 'guide', 'Guide', $3)
       RETURNING doc_kind, status_id",
    )
    .bind(guide_doc)
    .bind(ws)
    .bind(user)
    .fetch_one(&pool)
    .await?;
    assert_eq!((guide_kind.as_str(), guide_status), ("guide", None));

    // Guarded transitions: content->system and unguarded guide->content must fail.
    assert!(
      sqlx::query("UPDATE docs SET doc_kind = 'system' WHERE id = $1")
        .bind(content_doc)
        .execute(&pool)
        .await
        .is_err(),
      "content -> system transition must be blocked"
    );
    assert!(
      sqlx::query("UPDATE docs SET doc_kind = 'content' WHERE id = $1")
        .bind(guide_doc)
        .execute(&pool)
        .await
        .is_err(),
      "guide -> content transition without set_config must be blocked"
    );

    // Template 1:1 bijection: setting doc_kind='template' alone fails; paired TX succeeds;
    // deleting document_template_state alone fails; DELETE FROM docs cascades cleanly.
    assert!(
      sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
        .bind(content_doc)
        .execute(&pool)
        .await
        .is_err(),
      "doc_kind='template' without document_template_state must fail at commit"
    );
    let mut tx = pool.begin().await?;
    sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
      .bind(content_doc)
      .execute(&mut *tx)
      .await?;
    sqlx::query("INSERT INTO document_template_state(doc_id, state, source) VALUES ($1, 'managed', 'document')")
      .bind(content_doc)
      .execute(&mut *tx)
      .await?;
    tx.commit().await?;

    assert!(
      sqlx::query("DELETE FROM document_template_state WHERE doc_id = $1")
        .bind(content_doc)
        .execute(&pool)
        .await
        .is_err(),
      "deleting document_template_state while doc_kind='template' must fail at commit"
    );
    sqlx::query("DELETE FROM docs WHERE id = $1")
      .bind(content_doc)
      .execute(&pool)
      .await?;
    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("clean fresh migration database");
  match result {
    Ok(result) => result.expect("verify fresh and idempotent migration path"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

// Existing pending receipts have unknown effects. Migration must retain them
// without granting the new transaction-backed recovery guarantee retroactively.
async fn seed_legacy_mcp_receipts(pool: &PgPool) -> Result<(Uuid, Uuid, Uuid), sqlx::Error> {
  let user = Uuid::new_v4();
  let key = Uuid::new_v4();
  let pending = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,email,name) VALUES ($1,$2,'Legacy MCP')")
    .bind(user)
    .bind(format!("legacy-mcp-{user}@test.invalid"))
    .execute(pool)
    .await?;
  sqlx::query(
    "INSERT INTO api_keys(id,user_id,name,key_hash,scopes) VALUES ($1,$2,'Legacy MCP',$3,ARRAY['write:docs'])",
  )
  .bind(key)
  .bind(user)
  .bind(format!("fixture-{key}"))
  .execute(pool)
  .await?;
  for (id, label, response) in [
    (pending, "pending", None),
    (Uuid::new_v4(), "completed", Some(serde_json::json!({"content":[]}))),
  ] {
    sqlx::query("INSERT INTO mcp_idempotency_keys(id,api_key_id,user_id,tool_name,idempotency_key,payload_sha256,response_json) VALUES ($1,$2,$3,'create_page',$4,$5,$6)")
      .bind(id).bind(key).bind(user).bind(label).bind("a".repeat(64)).bind(response).execute(pool).await?;
  }
  Ok((user, key, pending))
}

async fn assert_legacy_mcp_receipts_preserved(pool: &PgPool, user: Uuid, key: Uuid, pending: Uuid) {
  use myoxus_application::mcp::{McpIdempotencyAdmission, McpIdempotencyRepository};
  let flags: Vec<(bool, bool)> =
    sqlx::query_as("SELECT recovery_enabled,mutation_committed FROM mcp_idempotency_keys WHERE api_key_id=$1")
      .bind(key)
      .fetch_all(pool)
      .await
      .expect("legacy recovery flags");
  assert_eq!(flags, vec![(false, false); 2]);
  sqlx::query("UPDATE mcp_idempotency_keys SET lease_until=now()-interval '1 second' WHERE api_key_id=$1")
    .bind(key)
    .execute(pool)
    .await
    .expect("expire legacy fixture lease");
  let repository = myoxus_infrastructure::mcp_idempotency::SqlxMcpIdempotencyRepository::new(pool.clone());
  for label in ["pending", "completed"] {
    let admission = repository
      .begin(Uuid::new_v4(), key, user, "create_page", label, &"a".repeat(64), 1)
      .await
      .expect("legacy admission remains readable");
    let McpIdempotencyAdmission::Existing {
      payload_sha256,
      document_payload_format,
      response,
    } = admission
    else {
      panic!("legacy admission must never be executed again")
    };
    assert_eq!(payload_sha256, "a".repeat(64));
    assert_eq!(
      document_payload_format, 0,
      "forward migration preserves historical receipt format"
    );
    assert_eq!(
      response,
      if label == "completed" {
        Some(serde_json::json!({"content":[]}))
      } else {
        None
      }
    );
  }
  let preserved: Uuid =
    sqlx::query_scalar("SELECT id FROM mcp_idempotency_keys WHERE api_key_id=$1 AND idempotency_key='pending'")
      .bind(key)
      .fetch_one(pool)
      .await
      .expect("unchanged pending identity");
  assert_eq!(preserved, pending);
}

#[tokio::test]
async fn baseline_1000_advances_through_regular_forward_migrations() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("forward").await?;
    pools.push(pool.clone());
    install_baseline_1000(&pool).await?;
    let stale_search_row_id = seed_stale_database_tag_search_payload(&pool).await?;
    let (legacy_user,legacy_key,legacy_pending)=seed_legacy_mcp_receipts(&pool).await?;
    let personal = Uuid::new_v4();
    let old_container = Uuid::new_v4();
    let journal = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces(id,owner_user_id,name,is_personal_workspace)
      VALUES($1,$3,'Private storage',true),($2,$3,'Former container',false)")
      .bind(personal).bind(old_container).bind(legacy_user).execute(&pool).await?;
    sqlx::query("INSERT INTO docs(id,userspace_owner_id,external_id) VALUES($1,$2,'private-journal')")
      .bind(journal).bind(legacy_user).execute(&pool).await?;
    sqlx::query("INSERT INTO doc_snapshots(doc_id,workspace_id,payload,last_sequence) VALUES($1,$2,'base',4)")
      .bind(journal).bind(old_container).execute(&pool).await?;
    sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,'tail',5)")
      .bind(journal).bind(old_container).execute(&pool).await?;
    sqlx::query("INSERT INTO doc_histories(doc_id,workspace_id,snapshot) VALUES($1,$2,'old')")
      .bind(journal).bind(old_container).execute(&pool).await?;
    let guide_workspace = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces(id,name) VALUES($1,'Guide classification fixture')").bind(guide_workspace).execute(&pool).await?;
    // Document and file bindings had independent primary keys before consolidation.
    let binding = Uuid::new_v4();
    let unbaselined_binding = Uuid::new_v4();
    let tombstoned_binding = Uuid::new_v4();
    let profile = Uuid::new_v4();
    sqlx::query("INSERT INTO git_sync_profiles(id,workspace_id,owner_id,repo_url) VALUES($1,$2,$3,'https://example.test/upgrade.git')")
      .bind(profile).bind(guide_workspace).bind(legacy_user).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_bindings(id,profile_id,workspace_id,doc_id,sync_id,repo_path,content_hash,updated_at)
      VALUES($1,$2,$3,gen_random_uuid(),gen_random_uuid(),'doc.md','git bytes','2024-03-01')")
      .bind(binding).bind(profile).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_bindings(id,profile_id,workspace_id,doc_id,sync_id,repo_path,content_hash,updated_at)
      VALUES($1,$2,$3,gen_random_uuid(),gen_random_uuid(),'unbaselined.md','git bytes','2024-03-01')")
      .bind(unbaselined_binding).bind(profile).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_bindings(id,profile_id,workspace_id,doc_id,sync_id,repo_path,content_hash,tombstone,updated_at)
      VALUES($1,$2,$3,gen_random_uuid(),gen_random_uuid(),'retired.md','git bytes',true,'2024-03-01')")
      .bind(tombstoned_binding).bind(profile).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_baselines(binding_id,content_hash,commit_oid,myoxus_updated_at,captured_at)
      VALUES($1,'normalized body','old-commit','2024-01-01','2024-02-01'),
            ($2,'retired body','old-commit','2024-01-01','2024-02-01')")
      .bind(binding).bind(tombstoned_binding).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_file_bindings(id,profile_id,workspace_id,blob_key,repo_path,content_hash,file_size,tombstoned)
      VALUES($1,$2,$3,'blob','doc.md','file bytes',12,true),
            (gen_random_uuid(),$2,$3,'shared-blob','assets/copy-b.png','shared-hash',24,false),
            (gen_random_uuid(),$2,$3,'shared-blob','assets/copy-a.png','shared-hash',24,false)")
      .bind(binding).bind(profile).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_file_baselines(profile_id,blob_key,content_hash,commit_oid,synced_at)
      VALUES($1,'blob','file bytes','tomb-oid','2024-02-01'),
            ($1,'shared-blob','shared-hash','shared-oid','2024-02-01'),
            ($1,'orphan-blob','orphan-hash','orphan-oid','2024-02-01'),
            ($1,'assets/copy-a.png','colliding-orphan','colliding-oid','2024-02-01'),
            ($1,'   ','blank-orphan','blank-oid','2024-02-01')")
      .bind(profile).execute(&pool).await?;
    sqlx::query("INSERT INTO git_sync_conflicts(profile_id,binding_id,doc_id,repo_path,conflict_type)
      SELECT profile_id,id,doc_id,repo_path,'BothModified' FROM git_sync_bindings WHERE id=$1")
      .bind(binding).execute(&pool).await?;
    sqlx::query("WITH run AS (INSERT INTO git_sync_runs(profile_id,direction) VALUES($1,'Bidirectional') RETURNING id)
      INSERT INTO git_sync_file_conflicts(profile_id,run_id,binding_id,repo_path) SELECT $1,id,$2,'doc.md' FROM run")
      .bind(profile).bind(binding).execute(&pool).await?;
    let operation = Uuid::new_v4();
    let context = Uuid::new_v4();
    sqlx::query("INSERT INTO workspace_content_operations(id,idempotency_id,actor_id,kind,source_workspace_id,target_workspace_id,status,manifest_hash)
        VALUES($1,gen_random_uuid(),$2,'move',$3,$4,'succeeded',repeat('a',64))")
      .bind(operation).bind(legacy_user).bind(personal).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO workspace_content_move_publications(operation_id,source_workspace_id,target_workspace_id,manifest_hash,resource_count,diagnostic_instance_id,committed_at)
        VALUES($1,$2,$3,repeat('a',64),7,'original-worker','2024-01-01')")
      .bind(operation).bind(personal).bind(guide_workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO document_workspace_settings(workspace_id,updated_by,updated_at) VALUES($1,$2,'2024-01-01')")
      .bind(personal).bind(legacy_user).execute(&pool).await?;
    sqlx::query("INSERT INTO document_versioning_workspace_settings(workspace_id,enabled,retention_count,updated_by,updated_at)
        VALUES($1,false,9,$2,'2024-02-01')")
      .bind(personal).bind(legacy_user).execute(&pool).await?;
    sqlx::query("INSERT INTO copilot_contexts(id,user_id,workspace_id,name) VALUES($1,$2,$3,'files')")
      .bind(context).bind(legacy_user).bind(personal).execute(&pool).await?;
    sqlx::query("INSERT INTO ai_workspace_files(workspace_id,file_id,file_name,mime_type,size,blob_id)
        VALUES($1,'file','old name','text/plain',42,'source')")
      .bind(personal).execute(&pool).await?;
    sqlx::query(r#"INSERT INTO copilot_context_items(context_id,item_type,item_ref,metadata)
        VALUES($1,'file','file','{"name":"explicit"}')"#).bind(context).execute(&pool).await?;
    sqlx::query("INSERT INTO blobs(workspace_id,key,size,mime,status) VALUES($1,'upload',128,'text/plain','pending')")
      .bind(personal).execute(&pool).await?;
    sqlx::query("INSERT INTO multipart_uploads(workspace_id,key,upload_id) VALUES($1,'upload','provider-id')")
      .bind(personal).execute(&pool).await?;
    sqlx::query("INSERT INTO config_changelog(config_key,old_value,new_value,changed_by)
        VALUES('mail.smtp_pass',to_jsonb('old'::text),to_jsonb('new'::text),$1)")
      .bind(legacy_user).execute(&pool).await?;
    let disabled_template = Uuid::new_v4();
    let no_policy = Uuid::new_v4();
    sqlx::query("INSERT INTO template_catalog_entries(id,slug,title) VALUES ($1,'upgrade-disabled','Disabled'),($2,'upgrade-absent','Absent')")
      .bind(disabled_template).bind(no_policy).execute(&pool).await?;
    sqlx::query("INSERT INTO template_default_policies(template_id,apply_to_new_workspaces,provisioning_mode,updated_at)
        VALUES ($1,false,'manual_update','2024-03-01')")
      .bind(disabled_template).execute(&pool).await?;
    let reminder = Uuid::new_v4();
    let worker = Uuid::new_v4();
    let event: Uuid = sqlx::query_scalar("INSERT INTO calendar_events(workspace_id,origin,starts_at,ends_at)
        VALUES ($1,'native',now(),now()+interval '1 hour') RETURNING id").bind(personal).fetch_one(&pool).await?;
    sqlx::query("INSERT INTO calendar_reminders(id,event_id,minutes_before,scheduled_for) VALUES($1,$2,15,now())")
      .bind(reminder).bind(event).execute(&pool).await?;
    sqlx::query("INSERT INTO calendar_reminder_dispatch_log(reminder_id,worker_job_id,dispatched_at) VALUES($1,$2,'2024-04-01')")
      .bind(reminder).bind(worker).execute(&pool).await?;
    for (kind,storage,value) in [
      ("formula","workspace_database_formula_values",31),
      ("rollup","workspace_database_rollup_values",47),
    ] {
      let field: Uuid = sqlx::query_scalar("INSERT INTO workspace_database_fields(database_id,name,field_type,position)
          SELECT database_id,$2,$2,$3 FROM workspace_database_rows WHERE id=$1 RETURNING id")
        .bind(stale_search_row_id).bind(kind).bind(value).fetch_one(&pool).await?;
      sqlx::query(sqlx::AssertSqlSafe(format!("INSERT INTO {storage}(database_id,field_id,row_id,value_json,source_hash,stale_state)
          SELECT database_id,$2,id,to_jsonb($3::integer),'source','current' FROM workspace_database_rows WHERE id=$1")))
        .bind(stale_search_row_id).bind(field).bind(value).execute(&pool).await?;
    }
    let mut guide_cases = Vec::new();
    for (legacy, purpose, existing_state, expected_state) in [(true,"guide",None,"guide"), (false,"guide",Some("managed"),"guide"), (false,"template",None,"managed"), (false,"template",Some("detached"),"detached")] {
      let doc = Uuid::new_v4();
      let template = Uuid::new_v4();
      let revision = Uuid::new_v4();
      let key = format!("guide-index-{doc}");
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title) VALUES($1,$2,$3,'Same arbitrary title')")
        .bind(doc).bind(guide_workspace).bind(&key).execute(&pool).await?;
      sqlx::query("INSERT INTO template_catalog_entries(id,slug,title,source,category) VALUES($1,$2,'Same arbitrary title','bundle',$3)")
        .bind(template).bind(format!("guide-index-{template}")).bind(if legacy || purpose == "template" {"onboarding"} else {"arbitrary-category"}).execute(&pool).await?;
      if !legacy {
        sqlx::query("INSERT INTO template_revisions(id,template_id,version,manifest_json) VALUES($1,$2,'1.0.0',$3)")
          .bind(revision).bind(template).bind(serde_json::json!({"purpose":purpose})).execute(&pool).await?;
      }
      sqlx::query("INSERT INTO workspace_template_instances(workspace_id,template_id,revision_id,workspace_doc_id,workspace_doc_key) VALUES($1,$2,$3,$4,$5)")
        .bind(guide_workspace).bind(template).bind(if legacy {None} else {Some(revision)})
        .bind(if legacy {None} else {Some(doc)}).bind(&key).execute(&pool).await?;
      if let Some(state) = existing_state {
        sqlx::query("INSERT INTO document_template_state(doc_id,state) VALUES($1,$2)").bind(doc).bind(state).execute(&pool).await?;
      }
      guide_cases.push((doc,Some(expected_state.to_string())));
    }


    let ordinary_doc = Uuid::new_v4();
    sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title) VALUES($1,$2,$1::text,'Same arbitrary title')")
      .bind(ordinary_doc).bind(guide_workspace).execute(&pool).await?;
    guide_cases.push((ordinary_doc,None));

    assert_eq!(ledger_snapshot(&pool).await.len(), 1);

    let before_inspection = ledger_snapshot(&pool).await;
    let before_relations = relation_snapshot(&pool).await;
    let pending = myoxus_infrastructure::migrations::inspect(&pool).await.unwrap();
    assert_eq!(pending.ledger_class, "baseline");
    assert_eq!(pending.highest_applied, Some(1000));
    assert_eq!(pending.pending_versions, expected_ledger().iter().skip(1).map(|entry| entry.0).collect::<Vec<_>>());
    assert_eq!(ledger_snapshot(&pool).await, before_inspection);
    assert_eq!(relation_snapshot(&pool).await, before_relations);

    myoxus_infrastructure::migrations::run(&pool).await.unwrap();
    let doc_preserved: bool = sqlx::query_scalar("SELECT content_hash='git bytes' AND baseline_content_hash='normalized body'
      AND baseline_commit_oid='old-commit' AND baseline_myoxus_updated_at='2024-01-01'::timestamptz
      AND baseline_captured_at='2024-02-01'::timestamptz AND updated_at='2024-03-01'::timestamptz AND NOT tombstone
      AND source_format='markdown' AND baseline_repo_path='doc.md' AND baseline_myoxus_path IS NULL AND source_blob_key IS NULL
      FROM git_sync_document_bindings WHERE id=$1").bind(binding).fetch_one(&pool).await?;
    assert!(doc_preserved);
    let unbaselined_preserved: bool = sqlx::query_scalar("SELECT source_format='markdown'
      AND baseline_repo_path IS NULL AND baseline_myoxus_path IS NULL AND source_blob_key IS NULL AND NOT tombstone
      FROM git_sync_document_bindings WHERE id=$1").bind(unbaselined_binding).fetch_one(&pool).await?;
    assert!(unbaselined_preserved);
    let tombstoned_preserved: bool = sqlx::query_scalar("SELECT source_format='markdown'
      AND baseline_repo_path IS NULL AND baseline_myoxus_path IS NULL AND source_blob_key IS NULL AND tombstone
      FROM git_sync_document_bindings WHERE id=$1").bind(tombstoned_binding).fetch_one(&pool).await?;
    assert!(tombstoned_preserved);
    let file_preserved: bool = sqlx::query_scalar("SELECT b.tombstone AND b.file_size=12 AND b.blob_key='blob'
      AND b.content_hash='file bytes' AND b.repo_path='doc.md'
      AND b.baseline_repo_path IS NULL AND b.baseline_myoxus_path IS NULL
      AND b.source_format IS NULL AND b.source_blob_key IS NULL
      FROM git_sync_bindings b WHERE b.id=$1 AND b.binding_kind='file'").bind(binding).fetch_one(&pool).await?;
    assert!(file_preserved);
    let expanded_baselines: Vec<(Uuid, String, String, String, Option<String>)> = sqlx::query_as(
      "SELECT id, repo_path, blob_key, content_hash, commit_oid
       FROM git_sync_file_baselines
       WHERE profile_id = $1
       ORDER BY repo_path ASC",
    )
    .bind(profile)
    .fetch_all(&pool)
    .await?;
    assert_eq!(expanded_baselines.len(), 4);
    assert_eq!(
      expanded_baselines
        .iter()
        .map(|(_, path, key, hash, oid)| (path.as_str(), key.as_str(), hash.as_str(), oid.as_deref()))
        .collect::<Vec<_>>(),
      vec![
        ("assets/copy-a.png", "shared-blob", "shared-hash", Some("shared-oid")),
        ("assets/copy-b.png", "shared-blob", "shared-hash", Some("shared-oid")),
        ("doc.md", "blob", "file bytes", Some("tomb-oid")),
        ("orphan-blob", "orphan-blob", "orphan-hash", Some("orphan-oid")),
      ]
    );
    assert_ne!(
      expanded_baselines[0].0, expanded_baselines[1].0,
      "expanded sibling baseline must receive a distinct UUID"
    );
    sqlx::query("DELETE FROM git_sync_document_bindings WHERE id=$1").bind(binding).execute(&pool).await?;
    let document_conflicts: i64 = sqlx::query_scalar("SELECT count(*) FROM git_sync_conflicts WHERE profile_id=$1")
      .bind(profile).fetch_one(&pool).await?;
    assert_eq!(document_conflicts, 0);
    let file_reference: Uuid = sqlx::query_scalar("SELECT binding_id FROM git_sync_file_conflicts WHERE profile_id=$1")
      .bind(profile).fetch_one(&pool).await?;
    assert_eq!(file_reference, binding);
    sqlx::query("DELETE FROM git_sync_file_bindings WHERE id=$1").bind(binding).execute(&pool).await?;
    let file_reference: Option<Uuid> = sqlx::query_scalar("SELECT binding_id FROM git_sync_file_conflicts WHERE profile_id=$1")
      .bind(profile).fetch_one(&pool).await?;
    assert_eq!(file_reference, None);
    sqlx::query("DELETE FROM workspaces WHERE id=$1").bind(old_container).execute(&pool).await?;
    let projection: Vec<(String,serde_json::Value)> = sqlx::query_as("SELECT f.field_type,v.value_json FROM workspace_database_computed_values v
      JOIN workspace_database_fields f ON v.field_id=f.id WHERE v.row_id=$1 AND v.stale_state='current' AND v.source_hash='source' ORDER BY 1")
      .bind(stale_search_row_id).fetch_all(&pool).await?;
    assert_eq!(projection, vec![("formula".into(),serde_json::json!(31)),("rollup".into(),serde_json::json!(47))]);
    let attempted: bool = sqlx::query_scalar("SELECT worker_job_id=$2 AND dispatched_at='2024-04-01'::timestamptz AND delivered_at IS NULL FROM calendar_reminders WHERE id=$1")
      .bind(reminder).bind(worker).fetch_one(&pool).await?;
    assert!(attempted);
    let policies: (bool,bool) = sqlx::query_as("SELECT
        (SELECT apply_to_new_workspaces=false AND provisioning_mode='manual_update' AND policy_updated_at='2024-03-01'::timestamptz FROM template_catalog_entries WHERE id=$1),
        (SELECT apply_to_new_workspaces IS NULL AND policy_updated_at IS NULL FROM template_catalog_entries WHERE id=$2)")
      .bind(disabled_template).bind(no_policy).fetch_one(&pool).await?;
    assert_eq!(policies,(true,true));
    let receipt: (String,i32,String,bool) = sqlx::query_as("SELECT kind,resource_count,diagnostic_instance_id,
      committed_at='2024-01-01'::timestamptz AND manifest_hash=repeat('a',64) FROM workspace_content_publications WHERE operation_id=$1")
      .bind(operation).fetch_one(&pool).await?;
    assert_eq!(receipt, ("move".into(),7,"original-worker".into(),true));
    let settings: (bool,i32,bool) = sqlx::query_as("SELECT enabled,retention_count,
        updated_by=$2 AND versioning_updated_by=$2 AND updated_at='2024-01-01'::timestamptz AND versioning_updated_at='2024-02-01'::timestamptz
        FROM document_workspace_settings WHERE workspace_id=$1").bind(personal).bind(legacy_user).fetch_one(&pool).await?;
    assert_eq!(settings,(false,9,true));
    let metadata: serde_json::Value = sqlx::query_scalar("SELECT metadata FROM copilot_context_items WHERE context_id=$1")
      .bind(context).fetch_one(&pool).await?;
    assert_eq!(metadata, serde_json::json!({"name":"explicit","mimeType":"text/plain","size":42,"blobId":"source"}));
    let active_upload: (String,String) = sqlx::query_as("SELECT upload_id,status FROM blobs WHERE workspace_id=$1 AND key='upload'")
      .bind(personal).fetch_one(&pool).await?;
    assert_eq!(active_upload,("provider-id".into(),"uploading".into()));
    let redacted: bool = sqlx::query_scalar("SELECT old_value=to_jsonb('***REDACTED***'::text) AND new_value=old_value
      FROM admin_audit_log WHERE category='config' AND target_id='mail.smtp_pass' AND actor_user_id=$1")
      .bind(legacy_user).fetch_one(&pool).await?;
    assert!(redacted);
    let preserved: (Vec<u8>,Vec<u8>,Vec<u8>,i64,i64,i64) = sqlx::query_as(
      "SELECT s.payload,u.payload,h.snapshot,s.last_sequence,u.sequence,st.snapshot_size
       FROM doc_snapshots s JOIN doc_updates u USING(doc_id,workspace_id)
       JOIN doc_histories h USING(doc_id,workspace_id) JOIN workspace_storage_stats st USING(workspace_id)
       WHERE s.doc_id=$1 AND s.workspace_id=$2")
      .bind(journal).bind(personal).fetch_one(&pool).await?;
    assert_eq!(preserved, (b"base".to_vec(), b"tail".to_vec(), b"old".to_vec(), 4, 5, 4));
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;
    assert_legacy_mcp_receipts_preserved(&pool,legacy_user,legacy_key,legacy_pending).await;
    for (doc, expected_state) in guide_cases {
      let (doc_kind, state, title): (String, Option<String>, String) = sqlx::query_as(
        "SELECT d.doc_kind, native.state, d.title FROM docs d LEFT JOIN document_template_state native ON native.doc_id=d.id WHERE d.id=$1",
      )
      .bind(doc)
      .fetch_one(&pool)
      .await?;
      match expected_state.as_deref() {
        Some("guide") => {
          assert_eq!(doc_kind, "guide", "guide delivery must cut over to docs.doc_kind='guide'");
          assert_eq!(state, None, "guide documents must not retain document_template_state rows");
        }
        Some(template_state) => {
          assert_eq!(doc_kind, "template", "template delivery must set docs.doc_kind='template'");
          assert_eq!(state.as_deref(), Some(template_state), "preserve existing custom source states");
        }
        None => {
          assert_eq!(doc_kind, "content");
          assert_eq!(state, None);
        }
      }
      assert_eq!(title, "Same arbitrary title");
    }

    let (search_text, stale_tag_match, visible_text_match): (String, bool, bool) = sqlx::query_as(
      "SELECT search_text, tsv @@ plainto_tsquery('simple', 'RetiredTag'), tsv @@ plainto_tsquery('simple', 'Visible payload') FROM workspace_database_row_search WHERE row_id = $1",
    )
    .bind(stale_search_row_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!(search_text, "Visible payload");
    assert!(!stale_tag_match, "migration must remove stale deleted-Tag tokens");
    assert!(visible_text_match, "migration must preserve non-Tag cell searchability");

    let released = harness.create("released1044").await?;
    pools.push(released.clone());
    install_baseline_1000(&released).await?;
    let expected = expected_ledger();
    for path in sql_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")) {
      let version = migration_version(&path);
      if !(1001..=1044).contains(&version) { continue; }
      let source = std::fs::read_to_string(&path).expect("read released migration fixture");
      sqlx::raw_sql(sqlx::AssertSqlSafe(source.as_str())).execute(&released).await?;
      let (_,description,checksum) = expected.iter().find(|entry|entry.0==version).expect("known released ledger entry");
      sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES($1,$2,true,$3,0)")
        .bind(version).bind(description).bind(checksum).execute(&released).await?;
    }
    assert_eq!(ledger_snapshot(&released).await.last().unwrap().0,1044);
    let workspace = Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces(id,name) VALUES($1,'Preserved1044')").bind(workspace).execute(&released).await?;
    let before: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(w) FROM workspaces w WHERE id=$1")
      .bind(workspace).fetch_one(&released).await?;
    myoxus_infrastructure::migrations::run(&released).await.expect("unchanged released1044 ledger upgrades to current inventory");
    assert_current_ledger(&released).await;
    assert_forward_schema(&released).await;
    let mut after: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(w) FROM workspaces w WHERE id=$1")
      .bind(workspace).fetch_one(&released).await?;
    assert_eq!(after.as_object_mut().unwrap().remove("initial_content_policy"),Some(serde_json::json!("legacy_defaults")));
    assert_eq!(after.as_object_mut().unwrap().remove("overview_settings"),Some(serde_json::json!({})));
    assert_eq!(after.as_object_mut().unwrap().remove("overview_revision"),Some(serde_json::json!(0)));
    assert_eq!(after.as_object_mut().unwrap().remove("ou_member_role"), Some(serde_json::Value::Null));
    assert_eq!(after,before,"forward migration must preserve every existing Workspace fact");
    let migrated = ledger_snapshot(&released).await;
    myoxus_infrastructure::migrations::run(&released).await.expect("released1044 upgrade is idempotent");
    assert_eq!(ledger_snapshot(&released).await,migrated);

    // Shared constraint extensions must preserve populated native rule shapes,
    // not only accept a fresh database with no scheduling sources yet.
    let scheduled=harness.create("scheduled1094").await?;
    pools.push(scheduled.clone());
    install_baseline_1000(&scheduled).await?;
    for path in sql_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")){
      let version=migration_version(&path);
      if !(1001..=1094).contains(&version){continue;}
      let source=std::fs::read_to_string(&path).expect("read native scheduling upgrade fixture");
      sqlx::raw_sql(sqlx::AssertSqlSafe(source.as_str())).execute(&scheduled).await?;
      let (_,description,checksum)=expected.iter().find(|entry|entry.0==version).expect("known native scheduling ledger");
      sqlx::query("INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES($1,$2,true,$3,0)")
        .bind(version).bind(description).bind(checksum).execute(&scheduled).await?;
    }
    use myoxus_domain::scheduling::{AdmissionZone,RecurrenceRule,RecurrenceSelector,RelativeInterval,RelativeUnit,ScheduleRule,ScheduleTarget,ScheduleValue,calendar::CalendarTimingRule};
    let workspace=Uuid::new_v4();
    sqlx::query("INSERT INTO workspaces(id,name) VALUES($1,'Existing native scheduling sources')").bind(workspace).execute(&scheduled).await?;
    let zone=AdmissionZone::try_from("Europe/Berlin".to_owned()).unwrap();
    let completion=Uuid::new_v4();
    let fixed=Uuid::new_v4();
    let imported=Uuid::new_v4();
    let sources=[
      (completion,serde_json::to_value(ScheduleTarget::RecurringTask{series_id:completion}).unwrap(),serde_json::to_value(ScheduleRule::AfterCompletion{interval:RelativeInterval{amount:std::num::NonZeroU32::new(1).unwrap(),unit:RelativeUnit::Days},date_only:true}).unwrap()),
      (fixed,serde_json::to_value(ScheduleTarget::CalendarMaster{event_id:Uuid::new_v4()}).unwrap(),serde_json::to_value(CalendarTimingRule::Fixed{rule:RecurrenceRule{selector:RecurrenceSelector::Daily,interval:std::num::NonZeroU32::new(1).unwrap(),start:ScheduleValue::Date(chrono::NaiveDate::from_ymd_opt(2026,11,2).unwrap()),end:None,zone}}).unwrap()),
      (imported,serde_json::to_value(ScheduleTarget::CalendarMaster{event_id:Uuid::new_v4()}).unwrap(),serde_json::to_value(CalendarTimingRule::ImportedCalendar{rrule:"FREQ=DAILY;COUNT=3".into(),starts_at:chrono::DateTime::parse_from_rfc3339("2026-11-02T09:00:00Z").unwrap().with_timezone(&chrono::Utc),all_day:false,zone}).unwrap()),
    ];
    for (id,target,rule) in sources{
      sqlx::query("INSERT INTO scheduling_schedules(id,workspace_id,admission_zone,target_json,rule_json) VALUES($1,$2,'Europe/Berlin',$3,$4)")
        .bind(id).bind(workspace).bind(target).bind(rule).execute(&scheduled).await?;
    }
    let before:serde_json::Value=sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM scheduling_schedules s WHERE workspace_id=$1")
      .bind(workspace).fetch_one(&scheduled).await?;
    myoxus_infrastructure::migrations::run(&scheduled).await.expect("existing native completion and Calendar rules must upgrade unchanged");
    assert_current_ledger(&scheduled).await;
    let after:serde_json::Value=sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(s) ORDER BY id) FROM scheduling_schedules s WHERE workspace_id=$1")
      .bind(workspace).fetch_one(&scheduled).await?;
    assert_eq!(after,before,"a registered-worker cutover cannot rewrite existing Task/Calendar rule facts");
    Ok::<(), sqlx::Error>(())
  }).catch_unwind().await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("clean forward-migration database");
  match result {
    Ok(result) => result.expect("verify baseline forward-migration path"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn concurrent_baseline_starts_apply_forward_chain_once() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("concurrent").await?;
    pools.push(pool.clone());
    install_baseline_1000(&pool).await?;
    let (first, second) = tokio::join!(
      myoxus_infrastructure::migrations::run(&pool),
      myoxus_infrastructure::migrations::run(&pool)
    );
    first.unwrap();
    second.unwrap();
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;
    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("clean concurrent migration database");
  match result {
    Ok(result) => result.expect("verify concurrent forward migration"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn old_unknown_and_corrupt_ledgers_fail_closed_without_persistent_writes() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let old = harness.create("oldledger").await?;
    pools.push(old.clone());
    create_migrations_table(&old).await?;
    sqlx::query(
      "INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES (237,'old release ledger',TRUE,$1,0)",
    )
    .bind(vec![7_u8; 48])
    .execute(&old)
    .await?;
    let old_ledger = ledger_snapshot(&old).await;
    let old_relations = relation_snapshot(&old).await;
    let error = myoxus_infrastructure::migrations::inspect(&old).await.expect_err("inspection rejects old ledgers without writing");
    assert!(error.to_string().contains("class=unknown-pre-baseline-ledger"));
    assert_eq!(ledger_snapshot(&old).await, old_ledger);
    assert_eq!(relation_snapshot(&old).await, old_relations);
    let error = myoxus_infrastructure::migrations::run(&old)
      .await
      .expect_err("an old pre-baseline ledger must be unsupported");
    let message = error.to_string();
    assert!(message.contains("class=unknown-pre-baseline-ledger"), "{message}");
    assert!(message.contains("highest=237"), "{message}");
    assert_eq!(ledger_snapshot(&old).await, old_ledger);
    assert_eq!(relation_snapshot(&old).await, old_relations);

    let corrupt = harness.create("corruptbaseline").await?;
    pools.push(corrupt.clone());
    install_baseline_1000(&corrupt).await?;
    sqlx::query("UPDATE _sqlx_migrations SET checksum=$1 WHERE version=1000")
      .bind(vec![8_u8; 48])
      .execute(&corrupt)
      .await?;
    let corrupt_ledger = ledger_snapshot(&corrupt).await;
    let corrupt_relations = relation_snapshot(&corrupt).await;
    let error = myoxus_infrastructure::migrations::inspect(&corrupt).await.expect_err("inspection rejects changed checksums without writing");
    assert!(error.to_string().contains("class=invalid-baseline-ledger"));
    assert_eq!(ledger_snapshot(&corrupt).await, corrupt_ledger);
    assert_eq!(relation_snapshot(&corrupt).await, corrupt_relations);
    let error = myoxus_infrastructure::migrations::run(&corrupt)
      .await
      .expect_err("an altered baseline ledger must be unsupported");
    let message = error.to_string();
    assert!(message.contains("class=invalid-baseline-ledger"), "{message}");
    assert!(message.contains("highest=1000"), "{message}");
    assert_eq!(ledger_snapshot(&corrupt).await, corrupt_ledger);
    assert_eq!(relation_snapshot(&corrupt).await, corrupt_relations);

    let untracked = harness.create("schemawithoutledger").await?;
    pools.push(untracked.clone());
    sqlx::query("CREATE TABLE untracked_domain_state (id BIGINT PRIMARY KEY)")
      .execute(&untracked)
      .await?;
    let relations = relation_snapshot(&untracked).await;
    let error = myoxus_infrastructure::migrations::run(&untracked)
      .await
      .expect_err("a non-empty schema without a ledger must be unsupported");
    let message = error.to_string();
    assert!(message.contains("class=schema-without-ledger"), "{message}");
    assert!(message.contains("highest=none"), "{message}");
    assert_eq!(relation_snapshot(&untracked).await, relations);
    assert!(
      !sqlx::query_scalar::<_, bool>("SELECT to_regclass('public._sqlx_migrations') IS NOT NULL")
        .fetch_one(&untracked)
        .await?
    );
    Ok::<(), sqlx::Error>(())
  }).catch_unwind().await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("clean rejected migration databases");
  match result {
    Ok(result) => result.expect("verify fail-closed ledger preflight"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn damaged_current_schema_fails_without_ledger_change() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("damaged").await?;
    pools.push(pool.clone());
    myoxus_infrastructure::migrations::run(&pool).await.unwrap();
    sqlx::query("DROP FUNCTION document_metadata_default_language_id()")
      .execute(&pool)
      .await?;
    let ledger = ledger_snapshot(&pool).await;
    let error = myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect_err("a damaged current schema must fail final invariants");
    let message = error.to_string();
    assert!(message.contains("class=baseline"), "{message}");
    assert!(
      message.contains("invariant=canonical locale configuration"),
      "{message}"
    );
    assert_eq!(ledger_snapshot(&pool).await, ledger);
    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("clean damaged migration database");
  match result {
    Ok(result) => result.expect("verify damaged schema rejection"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn audio_results_upgrade_preserves_existing_rows_models_and_legacy_payloads() {
  use futures_util::FutureExt;
  use myoxus_domain::transcription::{TranscriptionResultQuery, TranscriptionResultRepository};
  use myoxus_infrastructure::transcription::results::PgTranscriptionResultRepository;
  use serde_json::json;

  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("audio_results").await?;
    pools.push(pool.clone());
    install_baseline_1000(&pool).await?;
    let user = Uuid::new_v4();
    let workspace = Uuid::new_v4();
    sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'Audio migration')")
      .bind(user).bind(format!("audio-migration-{user}@test.invalid")).execute(&pool).await?;
    sqlx::query("INSERT INTO workspaces (id) VALUES ($1)").bind(workspace).execute(&pool).await?;
    let legacy_job = Uuid::new_v4();
    let existing_job = Uuid::new_v4();
    let string_job = Uuid::new_v4();
    let legacy = json!({"blobId":"audio-first","transcription":{"text":"Heute planen wir den Test.","model":"model-a","segments":[]}});
    let conflict = json!({"blobId":"audio-second","transcriptionConfig":{"model":"model-a"},"transcription":{"text":"Old conflicting text","model":"model-a"}});
    let string_payload = json!({"blobId":"audio-string","model":"historical-string-model","transcription":"Vollständiger alter String."});
    for (id, payload) in [(legacy_job, &legacy), (existing_job, &conflict), (string_job, &string_payload)] {
      sqlx::query("INSERT INTO copilot_jobs (id, job_type, state, workspace_id, user_id, payload) VALUES ($1, 'audio_transcription', 'finished', $2, $3, $4)")
        .bind(id).bind(workspace).bind(user).bind(payload).execute(&pool).await?;
    }
    let existing_id = Uuid::new_v4();
    let other_model_id = Uuid::new_v4();
    let document_result_id = Uuid::new_v4();
    let metadata = json!({"title":"Historical title","summary":"Historical notes","action_items":"Historical action","custom":{"preserved":true}});
    let segments = json!([{"text":"Gespeicherter Text.","start":0.5,"end":1.5}]);
    sqlx::query("INSERT INTO copilot_transcripts (id, workspace_id, source_type, source_id, content, segments, model, metadata, status, updated_at) VALUES ($1, $2, 'audio', 'audio-second', 'Gespeicherter Text.', $3, 'model-a', $4, 'completed', '2026-01-01')")
      .bind(existing_id).bind(workspace).bind(&segments).bind(&metadata).execute(&pool).await?;
    sqlx::query("INSERT INTO copilot_transcripts (id, workspace_id, source_type, source_id, content, model, status, updated_at) VALUES ($1, $2, 'audio', 'audio-second', 'Different model result.', 'model-b', 'completed', '2026-02-01')")
      .bind(other_model_id).bind(workspace).execute(&pool).await?;
    sqlx::query("INSERT INTO copilot_transcripts (id,workspace_id,source_type,source_id,content,segments,model,metadata,status,updated_at) VALUES ($1,$2,'document','audio-second',$3,$4,'model-a',$5,'completed','2026-03-01')")
      .bind(document_result_id).bind(workspace).bind("# Besprechung\n\nUnveränderter Absatz.")
      .bind(json!([{ "text":"Dokumentsegment","speaker":"Stored speaker" }])).bind(json!({"document":{"retained":true}})).execute(&pool).await?;
    let document_before: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM copilot_transcripts t WHERE id = $1")
      .bind(document_result_id).fetch_one(&pool).await?;

    // The production runner is the only executor of the new forward migration.
    myoxus_infrastructure::migrations::run(&pool).await.expect("upgrade audio results");
    assert_current_ledger(&pool).await;
    let document_after: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM copilot_transcripts t WHERE id = $1")
      .bind(document_result_id).fetch_one(&pool).await?;
    assert_eq!(document_after,document_before,"audio migration must preserve the entire document result");
    let repository = PgTranscriptionResultRepository::new(pool.clone());
    let string_query = TranscriptionResultQuery { user_id:user, workspace_id:Some(workspace), job_id:Some(string_job), blob_id:Some("audio-string".into()) };
    let string_result = repository.query(&string_query).await.expect("legacy string readback");
    let stored_string = string_result[0].transcript.as_ref().expect("canonical string result");
    assert_eq!(stored_string.model,"historical-string-model");
    assert_eq!(stored_string.response.text,"Vollständiger alter String.");
    for (id, expected_text) in [(legacy_job, "Heute planen wir den Test."), (existing_job, "Gespeicherter Text.")] {
      let query = TranscriptionResultQuery { user_id:user, workspace_id:Some(workspace), job_id:Some(id), blob_id:None };
      let first = repository.query(&query).await.expect("upgraded readback");
      assert_eq!(first.len(),1);
      let stored = first[0].transcript.as_ref().expect("canonical migrated result");
      assert_eq!(stored.response.text,expected_text);
      assert_eq!(stored.model,"model-a");
      if id == existing_job {
        assert_eq!(stored.id,existing_id);
        assert_eq!(stored.response.segments.len(),1);
        assert_eq!(stored.response.segments[0].speaker,None);
        assert_eq!(stored.response.segments[0].start_seconds,Some(0.5));
        assert_eq!(stored.title.as_deref(),Some("Historical title"));
        assert_eq!(stored.summary.as_deref(),Some("Historical notes"));
      }
      let repeated = repository.query(&query).await.expect("repeatable readback");
      assert_eq!(repeated[0].transcript.as_ref().expect("retained result").id,stored.id);
    }
    let preserved: (serde_json::Value,serde_json::Value,String) = sqlx::query_as("SELECT j.payload, t.metadata, t.content FROM copilot_jobs j JOIN copilot_transcripts t ON t.id = j.transcription_result_id WHERE j.id = $1")
      .bind(existing_job).fetch_one(&pool).await?;
    assert_eq!(preserved,(conflict,metadata,"Gespeicherter Text.".into()));
    let other: String = sqlx::query_scalar("SELECT content FROM copilot_transcripts WHERE id = $1")
      .bind(other_model_id).fetch_one(&pool).await?;
    assert_eq!(other,"Different model result.");
    myoxus_infrastructure::migrations::run(&pool).await.expect("repeat normal runner");
    let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM copilot_transcripts").fetch_one(&pool).await?;
    assert_eq!(count,5,"repeat startup must not duplicate results");
    Ok::<(),sqlx::Error>(())
  }).catch_unwind().await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated audio migration database");
  match result {
    Ok(result) => result.expect("verify durable audio upgrade"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn mcp_oauth_grant_owner_migration_transactions_and_retention() {
  use chrono::{Duration, Utc};
  use futures_util::FutureExt;
  use myoxus_application::api_key::{ApiKeyStore, NewApiKey, generate_key_material, hash_secret_token};
  use myoxus_application::auth::AuthStore;
  use myoxus_application::maintenance::RetentionRepository;
  use myoxus_application::mcp_oauth::{
    BindAuthorizationCodeInput, MCP_OAUTH_ACCESS_TOKEN_PREFIX, MCP_OAUTH_AUTH_CODE_PREFIX, McpOAuthStore,
    NewAuthorizationRequest,
  };
  use myoxus_infrastructure::api_key::SqlxApiKeyStore;
  use myoxus_infrastructure::auth::SqlxAuthStore;
  use myoxus_infrastructure::maintenance::SqlxRetentionRepository;
  use myoxus_infrastructure::mcp_oauth::SqlxMcpOAuthStore;

  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("mcp_oauth_owner").await?;
    pools.push(pool.clone());
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("run migrations on fresh DB");
    assert_current_ledger(&pool).await;

    // Verify cascade FKs and S256 constraint on 1123_mcp_oauth_grants.
    let schema_ok: (bool, bool, bool) = sqlx::query_as(
      "SELECT
         EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='mcp_oauth_grants'::regclass
           AND conname='mcp_oauth_grants_api_key_id_fkey' AND confdeltype='c' AND convalidated),
         EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='mcp_oauth_refresh_tokens'::regclass
           AND conname='mcp_oauth_refresh_tokens_grant_id_fkey' AND confdeltype='c' AND convalidated),
         EXISTS(SELECT 1 FROM pg_constraint WHERE conrelid='mcp_oauth_authorization_requests'::regclass
           AND conname='chk_mcp_oauth_auth_req_pkce_s256' AND convalidated)",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(schema_ok, (true, true, true));

    let oauth_store = SqlxMcpOAuthStore::new(pool.clone());
    let api_key_store = SqlxApiKeyStore::new(pool.clone());
    let auth_store = SqlxAuthStore::from_pool(pool.clone());
    let retention = SqlxRetentionRepository::new(pool.clone());

    let user_id = Uuid::new_v4();
    let suspended_user_id = Uuid::new_v4();
    for (uid, email, status) in [
      (user_id, format!("oauth-active-{user_id}@test.invalid"), "active"),
      (
        suspended_user_id,
        format!("oauth-suspended-{suspended_user_id}@test.invalid"),
        "active",
      ),
    ] {
      sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, 'OAuth User', $3)")
        .bind(uid)
        .bind(email)
        .bind(status)
        .execute(&pool)
        .await?;
    }

    // 1. Atomic code issuance, exchange, single outbox event, and replay rejection.
    let now = Utc::now();
    let auth_req = oauth_store
      .create_authorization_request(NewAuthorizationRequest {
        csrf_token_hash: hash_secret_token("csrf-token-1"),
        client_id: "https://client.example.invalid/oauth/metadata.json".into(),
        client_name: "Antigravity IDE".into(),
        client_origin: "https://client.example.invalid".into(),
        redirect_uri: "http://127.0.0.1:43210/callback".into(),
        resource: "https://docs.example.invalid/mcp".into(),
        state: Some("state-123".into()),
        code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
        scope_omitted: true,
        requested_scopes: vec!["read:workspaces".into(), "read:docs".into()],
        refresh_allowed: true,
        user_id: Some(user_id),
        session_id: None,
        expires_at: now + Duration::minutes(5),
      })
      .await
      .expect("create pending auth request");

    let code = generate_key_material(MCP_OAUTH_AUTH_CODE_PREFIX);
    oauth_store
      .issue_authorization_code_for_request(BindAuthorizationCodeInput {
        request_id: auth_req.id,
        user_id,
        session_id: None,
        granted_scopes: vec!["read:workspaces".into(), "read:docs".into(), "offline_access".into()],
        refresh_allowed: true,
        code_hash: code.key_hash.clone(),
      })
      .await
      .expect("bind single-use code");

    let issued = oauth_store
      .exchange_code_for_grant(
        auth_req.id,
        &code.key_hash,
        "Antigravity IDE".into(),
        vec!["read:workspaces".into(), "read:docs".into()],
        vec!["read:workspaces".into(), "read:docs".into(), "offline_access".into()],
        now,
      )
      .await
      .expect("exchange code for grant");
    assert!(issued.access_token.starts_with(MCP_OAUTH_ACCESS_TOKEN_PREFIX));
    let rt1 = issued.refresh_token.clone().expect("gen-1 refresh token");
    assert_eq!(issued.api_key.scopes, vec!["read:workspaces", "read:docs"]);

    // Exactly one security outbox row carrying CIMD client_name and zero secrets.
    let outbox_rows: Vec<(String, serde_json::Value)> = sqlx::query_as(
      "SELECT aggregate_id, payload FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND aggregate_id = $1",
    )
    .bind(issued.api_key.id.to_string())
    .fetch_all(&pool)
    .await?;
    assert_eq!(outbox_rows.len(), 1);
    assert_eq!(outbox_rows[0].1["name"], "Antigravity IDE");
    assert!(!outbox_rows[0].1.to_string().contains(&issued.access_token));

    // Replaying the consumed code must fail closed.
    assert!(
      oauth_store
        .exchange_code_for_grant(
          auth_req.id,
          &code.key_hash,
          "Antigravity IDE".into(),
          vec!["read:workspaces".into(), "read:docs".into()],
          vec!["read:workspaces".into(), "read:docs".into(), "offline_access".into()],
          now,
        )
        .await
        .is_err()
    );

    // 2. Atomic in-place refresh rotation preserves ApiKey.id and emits ZERO duplicate outbox rows.
    let rt1_hash = hash_secret_token(&rt1);
    let refreshed = oauth_store
      .rotate_refresh_token(&rt1_hash, None, None, now + Duration::minutes(55))
      .await
      .expect("in-place refresh rotation");
    assert_eq!(refreshed.api_key_id, issued.api_key.id);
    assert_ne!(refreshed.access_token, issued.access_token);
    assert_ne!(refreshed.refresh_token, rt1);
    let outbox_count_after_refresh: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM outbox_events WHERE event_type = 'mcp_api_key_created' AND aggregate_id = $1",
    )
    .bind(issued.api_key.id.to_string())
    .fetch_one(&pool)
    .await?;
    assert_eq!(
      outbox_count_after_refresh, 1,
      "refresh must not emit duplicate key-creation emails"
    );

    // 3. Replay of consumed gen-1 refresh token revokes the entire grant family (including gen-2 & api_key).
    assert!(
      oauth_store
        .rotate_refresh_token(&rt1_hash, None, None, now + Duration::minutes(56))
        .await
        .is_err()
    );
    let rt2_hash = hash_secret_token(&refreshed.refresh_token);
    assert!(
      oauth_store
        .recover_refresh_token(&rt2_hash, now + Duration::minutes(57))
        .await
        .expect("recover gen-2 after reuse")
        .is_none()
    );
    let surviving_key: Option<Uuid> = sqlx::query_scalar("SELECT id FROM api_keys WHERE id = $1")
      .bind(issued.api_key.id)
      .fetch_optional(&pool)
      .await?;
    assert!(
      surviving_key.is_none(),
      "reuse detection must delete bound api_keys row"
    );

    // 4. Rollback on suspended account leaves no usable partial grant or orphaned api_key.
    let susp_req = oauth_store
      .create_authorization_request(NewAuthorizationRequest {
        csrf_token_hash: hash_secret_token("csrf-susp"),
        client_id: "https://client.example.invalid/oauth/metadata.json".into(),
        client_name: "Suspended Test Client".into(),
        client_origin: "https://client.example.invalid".into(),
        redirect_uri: "http://127.0.0.1:43210/callback".into(),
        resource: "https://docs.example.invalid/mcp".into(),
        state: None,
        code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
        scope_omitted: false,
        requested_scopes: vec!["read:docs".into()],
        refresh_allowed: false,
        user_id: Some(suspended_user_id),
        session_id: None,
        expires_at: now + Duration::minutes(5),
      })
      .await
      .expect("create suspended user request");
    let susp_code = generate_key_material(MCP_OAUTH_AUTH_CODE_PREFIX);
    oauth_store
      .issue_authorization_code_for_request(BindAuthorizationCodeInput {
        request_id: susp_req.id,
        user_id: suspended_user_id,
        session_id: None,
        granted_scopes: vec!["read:docs".into()],
        refresh_allowed: false,
        code_hash: susp_code.key_hash.clone(),
      })
      .await
      .expect("issue code before suspension");
    // Suspend user atomically -> clears pending authorization request & rejects exchange.
    auth_store
      .commit_user_suspension(suspended_user_id, now)
      .await
      .expect("suspend user");
    assert!(
      oauth_store
        .find_authorization_request(susp_req.id)
        .await
        .expect("lookup suspended user request")
        .is_none()
    );
    assert!(
      oauth_store
        .exchange_code_for_grant(
          susp_req.id,
          &susp_code.key_hash,
          "Suspended Test Client".into(),
          vec!["read:docs".into()],
          vec!["read:docs".into()],
          now,
        )
        .await
        .is_err()
    );
    let susp_keys: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM api_keys WHERE user_id = $1")
      .bind(suspended_user_id)
      .fetch_one(&pool)
      .await?;
    assert_eq!(susp_keys, 0);

    // 5. Retention deletes expired auth requests + expired grant families & bound api_keys,
    //    while preserving manual API keys and leaving zero orphaned keys.
    let manual_key = api_key_store
      .create(NewApiKey {
        user_id,
        name: "Manual Key".into(),
        key_hash: hash_secret_token("myoxus_manual_retained_key"),
        scopes: vec!["read:docs".into()],
        expires_at: None,
      })
      .await
      .expect("create manual key");

    let expired_req = oauth_store
      .create_authorization_request(NewAuthorizationRequest {
        csrf_token_hash: hash_secret_token("csrf-exp"),
        client_id: "https://client.example.invalid/oauth/metadata.json".into(),
        client_name: "Expired Grant Client".into(),
        client_origin: "https://client.example.invalid".into(),
        redirect_uri: "http://127.0.0.1:43210/callback".into(),
        resource: "https://docs.example.invalid/mcp".into(),
        state: None,
        code_challenge: "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM".into(),
        scope_omitted: false,
        requested_scopes: vec!["read:docs".into()],
        refresh_allowed: true,
        user_id: Some(user_id),
        session_id: None,
        expires_at: now + Duration::minutes(5),
      })
      .await
      .expect("create request for retention test");
    let exp_code = generate_key_material(MCP_OAUTH_AUTH_CODE_PREFIX);
    oauth_store
      .issue_authorization_code_for_request(BindAuthorizationCodeInput {
        request_id: expired_req.id,
        user_id,
        session_id: None,
        granted_scopes: vec!["read:docs".into(), "offline_access".into()],
        refresh_allowed: true,
        code_hash: exp_code.key_hash.clone(),
      })
      .await
      .expect("issue code for retention");
    let expired_grant = oauth_store
      .exchange_code_for_grant(
        expired_req.id,
        &exp_code.key_hash,
        "Expired Grant Client".into(),
        vec!["read:docs".into()],
        vec!["read:docs".into(), "offline_access".into()],
        now - Duration::days(31),
      )
      .await
      .expect("mint already-expired grant family");
    sqlx::query("UPDATE mcp_oauth_authorization_requests SET expires_at = now() - interval '10 minutes' WHERE id = $1")
      .bind(expired_req.id)
      .execute(&pool)
      .await?;

    let cleaned = retention
      .clean_expired_mcp_oauth()
      .await
      .expect("run mcp oauth retention");
    assert!(cleaned >= 2);
    let expired_key_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_keys WHERE id = $1)")
      .bind(expired_grant.api_key.id)
      .fetch_one(&pool)
      .await?;
    assert!(!expired_key_exists, "retention must delete bound api_keys row");
    let manual_key_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM api_keys WHERE id = $1)")
      .bind(manual_key.id)
      .fetch_one(&pool)
      .await?;
    assert!(manual_key_exists, "retention must preserve manual api_keys");

    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated mcp_oauth migration database");
  match result {
    Ok(result) => result.expect("verify mcp_oauth grant owner transactions and retention"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn dko04_two_stage_overview_and_database_row_cutover_and_workspace_delete() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("dko04").await?;
    pools.push(pool.clone());

    // Apply baseline 1000 + forward migrations 1001..=1126 so we test the real
    // Stage-1 SQL upgrade (1127) and Stage-2 Rust cutover on populated pre-1127 data.
    install_baseline_1000(&pool).await?;
    let expected = expected_ledger();
    for path in sql_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")) {
      let version = migration_version(&path);
      if !(1001..=1126).contains(&version) {
        continue;
      }
      let source = std::fs::read_to_string(&path).expect("read pre-1127 migration");
      sqlx::raw_sql(sqlx::AssertSqlSafe(source.as_str())).execute(&pool).await?;
      let (_, description, checksum) = expected
        .iter()
        .find(|entry| entry.0 == version)
        .expect("ledger entry");
      sqlx::query(
        "INSERT INTO _sqlx_migrations(version,description,success,checksum,execution_time) VALUES($1,$2,true,$3,0)",
      )
      .bind(version)
      .bind(description)
      .bind(checksum)
      .execute(&pool)
      .await?;
    }

    let user = Uuid::new_v4();
    let ws = Uuid::new_v4();
    let other_ws = Uuid::new_v4();
    sqlx::query("INSERT INTO users(id, email, name) VALUES ($1, $2, 'DKO4')")
      .bind(user)
      .bind(format!("dko4-{user}@test.invalid"))
      .execute(&pool)
      .await?;
    sqlx::query("INSERT INTO workspaces(id, owner_user_id, name) VALUES ($1, $2, 'DKO4 WS'), ($3, $2, 'Other WS')")
      .bind(ws)
      .bind(user)
      .bind(other_ws)
      .execute(&pool)
      .await?;

    // Seed workspace root doc (pre-cutover: missing docKindProjectionVersion)
    // and organizer doc (`db$<ws>$folders`).
    let root_doc_yjs = {
      use yrs::{Any, Doc, Map, ReadTxn, Transact};
      let doc = Doc::new();
      let meta = doc.get_or_insert_map("meta");
      let mut txn = doc.transact_mut();
      meta.insert(&mut txn, "name", "DKO4 WS");
      meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
      txn.encode_update_v1()
    };
    sqlx::query("INSERT INTO docs(id, workspace_id, title, is_workspace_root, created_by) VALUES ($1, $1, 'Root', true, $2), ($3, $3, 'Other Root', true, $2)")
      .bind(ws)
      .bind(user)
      .bind(other_ws)
      .execute(&pool)
      .await?;

    // Create documents:
    // 1. 1:1 root overview content doc (migrated in place in Stage-1)
    // 2. Shared 1:N content doc referenced by folder-a and folder-b (queued -> cloned in Stage-2)
    // 3. Guide doc referenced by folder-c (queued -> cloned in Stage-2)
    // 4. Database row doc eligible for conservative backfill (on a managed Project DB!)
    // 5. Database row doc referenced in Organizer (must remain `content`, `owns_content_doc = FALSE`)
    // 6. Database row doc with public_mode = 'page' (must remain `content`, `owns_content_doc = FALSE`)
    let doc_root_intro = Uuid::new_v4();
    let doc_shared_intro = Uuid::new_v4();
    let doc_guide_intro = Uuid::new_v4();
    let doc_owned_row = Uuid::new_v4();
    let doc_organizer_row = Uuid::new_v4();
    let doc_public_row = Uuid::new_v4();

    for (doc_id, ext_id, title, kind, public_mode) in [
      (doc_root_intro, "ext-root-intro", "Root Intro", "content", None),
      (doc_shared_intro, "ext-shared-intro", "Shared Intro", "content", None),
      (doc_guide_intro, "ext-guide-intro", "Guide Intro", "guide", None),
      (doc_owned_row, "ext-owned-row", "Owned Row Doc", "content", None),
      (doc_organizer_row, "ext-org-row", "Organizer Row Doc", "content", None),
      (doc_public_row, "ext-pub-row", "Public Row Doc", "content", Some("page")),
    ] {
      sqlx::query(
        "INSERT INTO docs(id, external_id, workspace_id, title, is_workspace_root, doc_kind, public_mode, created_by)
         VALUES ($1, $2, $3, $4, false, $5, $6, $7)",
      )
      .bind(doc_id)
      .bind(ext_id)
      .bind(ws)
      .bind(title)
      .bind(kind)
      .bind(public_mode)
      .bind(user)
      .execute(&pool)
      .await?;
      let leaf = myoxus_application::markdown::empty_page_to_yjs(title);
      sqlx::query("INSERT INTO doc_updates(doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
        .bind(doc_id)
        .bind(ws)
        .bind(leaf)
        .execute(&pool)
        .await?;
    }

    // Populate rootYDoc meta.pages for all 6 docs (without systemDocKind yet).
    let root_with_pages = yjs::merge_updates(vec![
      root_doc_yjs.clone(),
      yjs::add_pages_to_root_doc(
        &[root_doc_yjs],
        &[
          ("ext-root-intro".into(), "Root Intro".into()),
          ("ext-shared-intro".into(), "Shared Intro".into()),
          ("ext-guide-intro".into(), "Guide Intro".into()),
          ("ext-owned-row".into(), "Owned Row Doc".into()),
          ("ext-org-row".into(), "Organizer Row Doc".into()),
          ("ext-pub-row".into(), "Public Row Doc".into()),
        ],
      )
      .unwrap(),
    ])
    .unwrap();
    sqlx::query("INSERT INTO doc_updates(doc_id, workspace_id, payload, sequence) VALUES ($1, $1, $2, 1)")
      .bind(ws)
      .bind(root_with_pages)
      .execute(&pool)
      .await?;

    // Seed Organizer (`db$<ws>$folders`) with folders (folder-a, folder-b, folder-c),
    // a redundant local doc link for `ext-root-intro`, a doc link for `ext-org-row`,
    // and a foreign doc link with the same key `ext-root-intro` targeting `other_ws`.
    let organizer_id = Uuid::new_v4();
    let organizer_yjs = {
      use yrs::{Doc, Map, ReadTxn, Transact};
      let doc = Doc::new();
      let index = doc.get_or_insert_map("myoxus$mcp_folder_index");
      for (id, row_type, data, parent, target_ws) in [
        ("folder-a", "folder", "Folder A", None, None),
        ("folder-b", "folder", "Folder B", None, None),
        ("folder-c", "folder", "Folder C", None, None),
        ("entry-root-intro", "doc", "ext-root-intro", Some("folder-a"), None),
        ("entry-foreign-intro", "doc", "ext-root-intro", Some("folder-a"), Some(other_ws)),
        ("entry-org-row", "doc", "ext-org-row", Some("folder-b"), None),
      ] {
        let row = doc.get_or_insert_map(id);
        let mut txn = doc.transact_mut();
        row.insert(&mut txn, "id", id);
        row.insert(&mut txn, "type", row_type);
        row.insert(&mut txn, "data", data);
        row.insert(&mut txn, "index", "a0");
        if let Some(parent) = parent {
          row.insert(&mut txn, "parentId", parent);
        }
        if let Some(target_ws) = target_ws {
          row.insert(&mut txn, "targetWorkspaceId", target_ws.to_string());
        }
        index.insert(&mut txn, id, true);
      }
      doc.transact().encode_state_as_update_v1(&Default::default())
    };
    sqlx::query("INSERT INTO docs(id, external_id, workspace_id, title, is_workspace_root, created_by) VALUES ($1, $2, $3, '', false, $4)")
      .bind(organizer_id)
      .bind(format!("db${ws}$folders"))
      .bind(ws)
      .bind(user)
      .execute(&pool)
      .await?;
    sqlx::query("INSERT INTO doc_updates(doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
      .bind(organizer_id)
      .bind(ws)
      .bind(organizer_yjs)
      .execute(&pool)
      .await?;

    // Seed legacy `workspaces.overview_settings` with root 1:1 intro, 1:N shared intro, and guide intro.
    let legacy_overview_json = serde_json::json!({
      "introduction": { "workspaceId": ws, "kind": "document", "resourceId": "ext-root-intro" },
      "folderIds": ["folder-a", "folder-b"],
      "folders": {
        "folder-a": {
          "introduction": { "workspaceId": ws, "kind": "document", "resourceId": "ext-shared-intro" },
          "registerPresentation": { "columns": [] }
        },
        "folder-b": {
          "introduction": { "workspaceId": ws, "kind": "document", "resourceId": doc_shared_intro.to_string() }
        },
        "folder-c": {
          "introduction": { "workspaceId": ws, "kind": "document", "resourceId": "ext-guide-intro" }
        }
      }
    });
    sqlx::query("UPDATE workspaces SET overview_settings = $2 WHERE id = $1")
      .bind(ws)
      .bind(&legacy_overview_json)
      .execute(&pool)
      .await?;

    // Seed a managed database (with `database_profiles` so `myoxus_database_content_guard`
    // is active!) and three rows referencing `doc_owned_row`, `doc_organizer_row`, `doc_public_row`.
    let db_id = Uuid::new_v4();
    let row_owned = Uuid::new_v4();
    let row_org = Uuid::new_v4();
    let row_pub = Uuid::new_v4();
    sqlx::query("INSERT INTO workspace_databases(id, workspace_id, title, created_by) VALUES ($1, $2, 'Managed DB', $3)")
      .bind(db_id)
      .bind(ws)
      .bind(user)
      .execute(&pool)
      .await?;
    let mut seed_tx = pool.begin().await?;
    sqlx::query("SELECT set_config('myoxus.managed_schema_write', 'on', true)")
      .execute(&mut *seed_tx)
      .await?;
    sqlx::query(
      "INSERT INTO database_profiles(database_id, profile_kind, profile_version, structure_preset)
       VALUES ($1, 'project', 1, 'tasks_only')",
    )
    .bind(db_id)
    .execute(&mut *seed_tx)
    .await?;
    for (row_id, doc_id, title, pos) in [
      (row_owned, doc_owned_row, "Owned Task", 0_i32),
      (row_org, doc_organizer_row, "Organizer Task", 1_i32),
      (row_pub, doc_public_row, "Public Task", 2_i32),
    ] {
      sqlx::query(
        "INSERT INTO workspace_database_rows(id, database_id, doc_id, title, row_kind, position, created_by)
         VALUES ($1, $2, $3, $4, 'task', $5, $6)",
      )
      .bind(row_id)
      .bind(db_id)
      .bind(doc_id)
      .bind(title)
      .bind(pos)
      .bind(user)
      .execute(&mut *seed_tx)
      .await?;
    }
    seed_tx.commit().await?;

    // Apply migration 1127 via the official runner (Stage-1 SQL).
    myoxus_infrastructure::migrations::run(&pool).await.unwrap();
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;

    // Verify Stage-1 SQL effects before Stage-2:
    // - `doc_root_intro` migrated 1:1 in place to `overview` + `workspace_overview_documents`
    // - `folder-a`, `folder-b`, `folder-c` queued in `legacy_overview_migration_queue`
    // - All `introduction` keys stripped from `workspaces.overview_settings` JSONB
    // - `assert_stage2_cutover_complete` fails closed before Stage-2 runs.
    let root_intro_kind: String = sqlx::query_scalar("SELECT doc_kind FROM docs WHERE id = $1")
      .bind(doc_root_intro)
      .fetch_one(&pool)
      .await?;
    assert_eq!(root_intro_kind, "overview");
    let stripped_settings: serde_json::Value =
      sqlx::query_scalar("SELECT overview_settings FROM workspaces WHERE id = $1")
        .bind(ws)
        .fetch_one(&pool)
        .await?;
    assert!(stripped_settings.get("introduction").is_none());
    assert!(stripped_settings["folders"]["folder-a"].get("introduction").is_none());
    assert!(stripped_settings["folders"].get("folder-b").is_none());
    assert!(stripped_settings["folders"].get("folder-c").is_none());
    let pending_queue_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM legacy_overview_migration_queue WHERE processed_at IS NULL")
        .fetch_one(&pool)
        .await?;
    assert_eq!(pending_queue_count, 3);
    assert!(
      myoxus_infrastructure::doc_kind_cutover::assert_stage2_cutover_complete(&pool)
        .await
        .is_err(),
      "fail-closed guard must reject incomplete Stage-2 cutover"
    );

    // Run Stage-2 Rust cutover.
    let first = myoxus_infrastructure::doc_kind_cutover::run_stage2_cutover(&pool)
      .await
      .expect("Stage-2 cutover must succeed");
    assert_eq!(first.cloned_overviews, 3);
    assert_eq!(first.database_rows_backfilled, 1);
    assert_eq!(first.workspaces_stamped, 2);
    assert_eq!(first.root_projections_updated, 1);
    assert_eq!(first.organizer_projections_updated, 1);

    // Fail-closed guard now passes, and `legacy_overview_migration_queue` still exists (never dropped).
    myoxus_infrastructure::doc_kind_cutover::assert_stage2_cutover_complete(&pool)
      .await
      .expect("Stage-2 cutover complete");
    let queue_table_exists: bool =
      sqlx::query_scalar("SELECT to_regclass('public.legacy_overview_migration_queue') IS NOT NULL")
        .fetch_one(&pool)
        .await?;
    assert!(queue_table_exists);

    // Verify conservative database_row backfill: only `row_owned` flipped to owned `database_row`.
    let row_states: Vec<(Uuid, bool, String)> = sqlx::query_as(
      "SELECT r.id, r.owns_content_doc, d.doc_kind
       FROM workspace_database_rows r
       JOIN docs d ON d.id = r.doc_id
       WHERE r.database_id = $1
       ORDER BY r.position",
    )
    .bind(db_id)
    .fetch_all(&pool)
    .await?;
    assert_eq!(
      row_states,
      vec![
        (row_owned, true, "database_row".to_string()),
        (row_org, false, "content".to_string()),
        (row_pub, false, "content".to_string()),
      ]
    );

    // Verify `rootYDoc` received `docKindProjectionVersion = 1`, `rootOverviewDocId`, and `systemDocKind`.
    let root_bytes = {
      let mut tx = pool.begin().await?;
      let updates: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT payload FROM doc_updates WHERE workspace_id = $1 AND doc_id = $1 ORDER BY sequence",
      )
      .bind(ws)
      .fetch_all(&mut *tx)
      .await?;
      tx.rollback().await?;
      yjs::merge_updates(updates).unwrap()
    };
    {
      use yrs::{Any, Doc, Map, ReadTxn, Transact, Update, updates::decoder::Decode};
      let doc = Doc::new();
      let meta = doc.get_or_insert_map("meta");
      doc
        .transact_mut()
        .apply_update(Update::decode_v1(&root_bytes).unwrap())
        .unwrap();
      let txn = doc.transact();
      assert_eq!(
        meta.get(&txn, "docKindProjectionVersion"),
        Some(yrs::Out::Any(Any::from(1.0_f64)))
      );
      assert_eq!(
        meta.get(&txn, "rootOverviewDocId"),
        Some(yrs::Out::Any(Any::String("ext-root-intro".into())))
      );
    }
    let page_entries: std::collections::HashMap<_, _> = yjs::extract_page_trash_state(&root_bytes)
      .unwrap()
      .into_iter()
      .map(|entry| (entry.id.clone(), entry.system_doc_kind))
      .collect();
    assert_eq!(page_entries["ext-root-intro"].as_deref(), Some("overview"));
    assert_eq!(page_entries["ext-guide-intro"].as_deref(), Some("guide"));
    assert_eq!(page_entries["ext-owned-row"].as_deref(), Some("database_row"));
    assert_eq!(page_entries["ext-org-row"], None);

    // Verify Organizer removed local `entry-root-intro`, preserved foreign link, and wrote `overviewDocId` on folders.
    let org_bytes = {
      let updates: Vec<Vec<u8>> = sqlx::query_scalar(
        "SELECT payload FROM doc_updates WHERE workspace_id = $1 AND doc_id = $2 ORDER BY sequence",
      )
      .bind(ws)
      .bind(organizer_id)
      .fetch_all(&pool)
      .await?;
      yjs::merge_updates(updates).unwrap()
    };
    {
      use yrs::{Any, Doc, Map, Out, ReadTxn, Transact, Update, updates::decoder::Decode};
      let doc = Doc::new();
      doc
        .transact_mut()
        .apply_update(Update::decode_v1(&org_bytes).unwrap())
        .unwrap();
      let txn = doc.transact();
      assert!(matches!(
        txn.get_map("entry-root-intro").unwrap().get(&txn, "$$DELETED"),
        Some(Out::Any(Any::Bool(true)))
      ));
      assert!(txn.get_map("entry-foreign-intro").unwrap().get(&txn, "data").is_some());
      for folder_id in ["folder-a", "folder-b", "folder-c"] {
        let projected = txn.get_map(folder_id).unwrap().get(&txn, "overviewDocId");
        assert!(
          matches!(projected, Some(Out::Any(Any::String(_)))),
          "{folder_id} must receive overviewDocId projection"
        );
      }
    }

    // Attach a new standalone `content` doc to a new row AFTER cutover, then rerun Stage-2:
    // restart must be a complete zero-write no-op and must NOT reclassify the post-cutover doc.
    let post_cutover_doc = Uuid::new_v4();
    let post_cutover_row = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs(id, workspace_id, title, is_workspace_root, doc_kind, created_by)
       VALUES ($1, $2, 'Post Cutover Standalone', false, 'content', $3)",
    )
    .bind(post_cutover_doc)
    .bind(ws)
    .bind(user)
    .execute(&pool)
    .await?;
    let mut post_tx = pool.begin().await?;
    sqlx::query("SELECT set_config('myoxus.managed_schema_write', 'on', true)")
      .execute(&mut *post_tx)
      .await?;
    sqlx::query(
      "INSERT INTO workspace_database_rows(id, database_id, doc_id, title, row_kind, position, created_by)
       VALUES ($1, $2, $3, 'Post Cutover Row', 'task', 3, $4)",
    )
    .bind(post_cutover_row)
    .bind(db_id)
    .bind(post_cutover_doc)
    .bind(user)
    .execute(&mut *post_tx)
    .await?;
    post_tx.commit().await?;

    let second = myoxus_infrastructure::doc_kind_cutover::run_stage2_cutover(&pool)
      .await
      .expect("second Stage-2 cutover run must be idempotent");
    assert_eq!(second, myoxus_infrastructure::doc_kind_cutover::Stage2CutoverSummary::default());
    let (post_owns, post_kind): (bool, String) = sqlx::query_as(
      "SELECT r.owns_content_doc, d.doc_kind
       FROM workspace_database_rows r
       JOIN docs d ON d.id = r.doc_id
       WHERE r.id = $1",
    )
    .bind(post_cutover_row)
    .fetch_one(&pool)
    .await?;
    assert_eq!((post_owns, post_kind.as_str()), (false, "content"));

    // Direct `DELETE FROM docs` on an overview doc or owned database_row doc must fail at commit.
    assert!(
      sqlx::query("DELETE FROM docs WHERE id = $1")
        .bind(doc_root_intro)
        .execute(&pool)
        .await
        .is_err(),
      "direct DELETE FROM docs on a bound overview doc must fail"
    );
    assert!(
      sqlx::query("DELETE FROM docs WHERE id = $1")
        .bind(doc_owned_row)
        .execute(&pool)
        .await
        .is_err(),
      "direct DELETE FROM docs on an owned database_row doc must fail"
    );

    // Direct `DELETE FROM docs` on an attached non-owned `content` doc must succeed even on
    // a managed Project DB and clear `workspace_database_rows.doc_id = NULL` via AFTER DELETE trigger.
    sqlx::query("DELETE FROM docs WHERE id = $1")
      .bind(post_cutover_doc)
      .execute(&pool)
      .await?;
    let cleared_doc_id: Option<Uuid> =
      sqlx::query_scalar("SELECT doc_id FROM workspace_database_rows WHERE id = $1")
        .bind(post_cutover_row)
        .fetch_one(&pool)
        .await?;
    assert_eq!(cleared_doc_id, None);

    // Whole-workspace `DELETE FROM workspaces` must succeed with populated overviews AND owned database rows.
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(ws)
      .execute(&pool)
      .await?;
    let remaining_overviews: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_overview_documents WHERE workspace_id = $1")
        .bind(ws)
        .fetch_one(&pool)
        .await?;
    assert_eq!(remaining_overviews, 0);

    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated dko04 migration database");
  match result {
    Ok(result) => result.expect("verify DKO-04 two-stage cutover and workspace cascade"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

/// Applies immutable baseline `1000` followed by exact forward migrations `1001..=max_version`
/// and records matching SHA-384 ledger rows in `_sqlx_migrations`.
async fn install_checkpoint_through(pool: &PgPool, max_version: i64) -> Result<(), sqlx::Error> {
  install_baseline_1000(pool).await?;
  let expected = expected_ledger();
  let mut applied_target = false;
  for path in sql_files(&Path::new(env!("CARGO_MANIFEST_DIR")).join("migrations")) {
    let version = migration_version(&path);
    if !(1001..=max_version).contains(&version) {
      continue;
    }
    let source = std::fs::read_to_string(&path).expect("read checkpoint migration SQL");
    sqlx::raw_sql(sqlx::AssertSqlSafe(source.as_str()))
      .execute(pool)
      .await?;
    let (_, description, checksum) = expected
      .iter()
      .find(|entry| entry.0 == version)
      .expect("checkpoint migration must exist in expected_ledger");
    sqlx::query(
      "INSERT INTO _sqlx_migrations (version, description, success, checksum, execution_time)
       VALUES ($1, $2, TRUE, $3, 0)",
    )
    .bind(version)
    .bind(description)
    .bind(checksum)
    .execute(pool)
    .await?;
    if version == max_version {
      applied_target = true;
    }
  }
  assert!(
    applied_target,
    "checkpoint migration {max_version} must exist in migrations/"
  );
  Ok(())
}

struct PopulatedUpgradeFixture {
  owner_user_id: Uuid,
  member_user_id: Uuid,
  ou_id: Uuid,
  workspace_id: Uuid,
  content_doc_id: Uuid,
  content_yjs_payload: Vec<u8>,
  doc_history_id: i64,
  doc_version_id: Uuid,
  overview_doc_id: Uuid,
  document_type_id: Uuid,
  status_id: Uuid,
  classification_id: Uuid,
  database_id: Uuid,
  field_id: Uuid,
  view_id: Uuid,
  row_id: Uuid,
  owned_row_doc_id: Option<Uuid>,
  git_profile_id: Uuid,
  git_doc_binding_id: Uuid,
  git_file_binding_id: Uuid,
  pdf_template_id: Uuid,
  pdf_font_id: Uuid,
  brand_asset_id: Uuid,
  brand_profile_id: Uuid,
}

/// Seeds a representative populated `0.42.x` installation at `checkpoint` (`1126` or `1140`)
/// covering users, OUs, workspaces, Yjs docs + history, metadata, Databases, Git Sync bindings
/// and file baselines, PDF templates/fonts, and branding assets.
async fn seed_populated_0_42_dataset(pool: &PgPool, checkpoint: i64) -> Result<PopulatedUpgradeFixture, sqlx::Error> {
  let owner_user_id = Uuid::new_v4();
  let member_user_id = Uuid::new_v4();
  let ou_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let content_doc_id = Uuid::new_v4();
  let overview_doc_id = Uuid::new_v4();
  let doc_version_id = Uuid::new_v4();
  let database_id = Uuid::new_v4();
  let field_id = Uuid::new_v4();
  let view_id = Uuid::new_v4();
  let row_id = Uuid::new_v4();
  let git_profile_id = Uuid::new_v4();
  let git_doc_binding_id = Uuid::new_v4();
  let git_file_binding_id = Uuid::new_v4();
  let pdf_template_id = Uuid::new_v4();
  let pdf_font_id = Uuid::new_v4();
  let brand_asset_id = Uuid::new_v4();
  let brand_profile_id = Uuid::new_v4();

  // 1. Users
  sqlx::query(
    "INSERT INTO users (id, email, name)
     VALUES ($1, $2, 'Upgrade Owner'), ($3, $4, 'Upgrade Member')",
  )
  .bind(owner_user_id)
  .bind(format!("upgrade-owner-{owner_user_id}@test.invalid"))
  .bind(member_user_id)
  .bind(format!("upgrade-member-{member_user_id}@test.invalid"))
  .execute(pool)
  .await?;

  // 2. Organization unit & memberships (using baseline-seeded organization + unit type)
  let org_id: Uuid = sqlx::query_scalar("SELECT id FROM organization ORDER BY id LIMIT 1")
    .fetch_one(pool)
    .await?;
  let unit_type_id: Uuid = sqlx::query_scalar("SELECT id FROM organization_unit_type ORDER BY id LIMIT 1")
    .fetch_one(pool)
    .await?;
  sqlx::query(
    "INSERT INTO organization_unit (id, organization_id, unit_type_id, name, slug, created_by)
     VALUES ($1, $2, $3, 'Engineering', $4, $5)",
  )
  .bind(ou_id)
  .bind(org_id)
  .bind(unit_type_id)
  .bind(format!("engineering-{}", &ou_id.simple().to_string()[..8]))
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO organization_unit_member (unit_id, user_id, role, source)
     VALUES ($1, $2, 'manager', 'manual'), ($1, $3, 'member', 'manual')",
  )
  .bind(ou_id)
  .bind(owner_user_id)
  .bind(member_user_id)
  .execute(pool)
  .await?;

  // 3. Workspace + root doc + Yjs documents + history + document metadata
  sqlx::query(
    "INSERT INTO workspaces (id, owner_user_id, name, owner_principal_type, owner_principal_id, created_by_user_id)
     VALUES ($1, $2, 'Upgrade Matrix Workspace', 'user', $2, $2)",
  )
  .bind(workspace_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  let document_type_id: Uuid = sqlx::query_scalar("SELECT id FROM document_type_definition ORDER BY id LIMIT 1")
    .fetch_one(pool)
    .await?;
  let status_id: Uuid = sqlx::query_scalar("SELECT id FROM document_status_value ORDER BY sort_order, id LIMIT 1")
    .fetch_one(pool)
    .await?;
  let classification_id: Uuid =
    sqlx::query_scalar("SELECT id FROM document_classification_definition ORDER BY sort_order, id LIMIT 1")
      .fetch_one(pool)
      .await?;

  // Root Yjs doc
  let root_doc_yjs = {
    use yrs::{Doc, Map, ReadTxn, Transact};
    let doc = Doc::new();
    let meta = doc.get_or_insert_map("meta");
    let mut txn = doc.transact_mut();
    meta.insert(&mut txn, "name", "Upgrade Matrix Workspace");
    meta.insert(&mut txn, "pages", yrs::ArrayPrelim::default());
    txn.encode_update_v1()
  };
  let root_with_pages = yjs::merge_updates(vec![
    root_doc_yjs.clone(),
    yjs::add_pages_to_root_doc(
      &[root_doc_yjs],
      &[
        ("ext-upgrade-content".into(), "Upgrade Matrix Doc".into()),
        ("ext-upgrade-overview".into(), "Workspace Overview".into()),
      ],
    )
    .expect("add seeded pages to root Yjs doc"),
  ])
  .expect("merge root Yjs updates");

  let root_meta = if checkpoint >= 1127 {
    serde_json::json!({ "docKindStage2CutoverVersion": "1" })
  } else {
    serde_json::json!({})
  };
  sqlx::query(
    "INSERT INTO docs (id, workspace_id, title, meta, is_workspace_root, created_by)
     VALUES ($1, $1, 'Root', $2, true, $3)",
  )
  .bind(workspace_id)
  .bind(&root_meta)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $1, $2, 1)")
    .bind(workspace_id)
    .bind(&root_with_pages)
    .execute(pool)
    .await?;

  // Content doc with persisted metadata + presentation state + Yjs payload + history + version
  let content_yjs_payload = myoxus_application::markdown::empty_page_to_yjs("Upgrade Matrix Doc");
  sqlx::query(
    "INSERT INTO docs (
       id, external_id, workspace_id, title, is_workspace_root, doc_kind, created_by, updated_by,
       document_type_id, status_id, classification_id, responsible_user_id, document_number,
       document_type_source, status_source, classification_source, responsible_source
     ) VALUES (
       $1, 'ext-upgrade-content', $2, 'Upgrade Matrix Doc', false, 'content', $3, $3,
       $4, $5, $6, $3, 'DOC-042',
       'document', 'document', 'document', 'document'
     )",
  )
  .bind(content_doc_id)
  .bind(workspace_id)
  .bind(owner_user_id)
  .bind(document_type_id)
  .bind(status_id)
  .bind(classification_id)
  .execute(pool)
  .await?;
  sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
    .bind(content_doc_id)
    .bind(workspace_id)
    .bind(&content_yjs_payload)
    .execute(pool)
    .await?;
  sqlx::query(
    "INSERT INTO document_presentation_state (doc_id, primary_mode, updated_by)
     VALUES ($1, 'page', $2)",
  )
  .bind(content_doc_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  let doc_history_id: i64 = sqlx::query_scalar(
    "INSERT INTO doc_histories (doc_id, workspace_id, snapshot)
     VALUES ($1, $2, $3)
     RETURNING id",
  )
  .bind(content_doc_id)
  .bind(workspace_id)
  .bind(&content_yjs_payload)
  .fetch_one(pool)
  .await?;
  sqlx::query(
    "INSERT INTO document_version (id, doc_id, workspace_id, doc_history_id, label, description, created_by, version_no)
     VALUES ($1, $2, $3, $4, 'v1.0-pre', 'Pre-upgrade checkpoint', $5, 1)",
  )
  .bind(doc_version_id)
  .bind(content_doc_id)
  .bind(workspace_id)
  .bind(doc_history_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  // Overview doc: legacy `overview_settings.introduction` at <= 1126, or `workspace_overview_documents` at >= 1127.
  let overview_kind = if checkpoint <= 1126 { "content" } else { "overview" };
  let overview_yjs = myoxus_application::markdown::empty_page_to_yjs("Workspace Overview");
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, created_by)
     VALUES ($1, 'ext-upgrade-overview', $2, 'Workspace Overview', false, $3, $4)",
  )
  .bind(overview_doc_id)
  .bind(workspace_id)
  .bind(overview_kind)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
    .bind(overview_doc_id)
    .bind(workspace_id)
    .bind(&overview_yjs)
    .execute(pool)
    .await?;

  if checkpoint <= 1126 {
    let legacy_overview = serde_json::json!({
      "introduction": { "workspaceId": workspace_id, "kind": "document", "resourceId": "ext-upgrade-overview" }
    });
    sqlx::query("UPDATE workspaces SET overview_settings = $2 WHERE id = $1")
      .bind(workspace_id)
      .bind(&legacy_overview)
      .execute(pool)
      .await?;
  } else {
    sqlx::query(
      "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
       VALUES ($1, NULL, $2, 'overview')",
    )
    .bind(workspace_id)
    .bind(overview_doc_id)
    .execute(pool)
    .await?;
  }

  // 4. Databases (schema, view, row, cell value; plus owned `database_row` doc at >= 1127)
  sqlx::query(
    "INSERT INTO workspace_databases (id, workspace_id, title, description, created_by, updated_by)
     VALUES ($1, $2, 'Release Tracker', 'Seeded 0.42 database', $3, $3)",
  )
  .bind(database_id)
  .bind(workspace_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_fields (id, database_id, name, field_type, position)
     VALUES ($1, $2, 'Summary', 'text', 0)",
  )
  .bind(field_id)
  .bind(database_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO workspace_database_views (id, database_id, name, view_kind, position)
     VALUES ($1, $2, 'Default Table', 'table', 0)",
  )
  .bind(view_id)
  .bind(database_id)
  .execute(pool)
  .await?;

  let owned_row_doc_id = if checkpoint >= 1127 {
    let row_doc_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, created_by)
       VALUES ($1, 'ext-upgrade-row-doc', $2, 'Verify 0.42 upgrade', false, 'database_row', $3)",
    )
    .bind(row_doc_id)
    .bind(workspace_id)
    .bind(owner_user_id)
    .execute(pool)
    .await?;
    sqlx::query(
      "INSERT INTO workspace_database_rows (id, database_id, doc_id, owns_content_doc, title, position, created_by, updated_by)
       VALUES ($1, $2, $3, true, 'Verify 0.42 upgrade', 0, $4, $4)",
    )
    .bind(row_id)
    .bind(database_id)
    .bind(row_doc_id)
    .bind(owner_user_id)
    .execute(pool)
    .await?;
    Some(row_doc_id)
  } else {
    sqlx::query(
      "INSERT INTO workspace_database_rows (id, database_id, title, position, created_by, updated_by)
       VALUES ($1, $2, 'Verify 0.42 upgrade', 0, $3, $3)",
    )
    .bind(row_id)
    .bind(database_id)
    .bind(owner_user_id)
    .execute(pool)
    .await?;
    None
  };
  sqlx::query(
    "INSERT INTO workspace_database_cell_values (row_id, field_id, database_id, value_json, updated_by)
     VALUES ($1, $2, $3, to_jsonb('Preserved across upgrade'::text), $4)",
  )
  .bind(row_id)
  .bind(field_id)
  .bind(database_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  // 5. Git Sync profile, document/file bindings, and file baseline
  sqlx::query(
    "INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method)
     VALUES ($1, $2, $3, 'https://git.example.invalid/org/docs.git', 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken')",
  )
  .bind(git_profile_id)
  .bind(workspace_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  if checkpoint < 1131 {
    sqlx::query(
      "INSERT INTO git_sync_bindings (id, profile_id, workspace_id, doc_id, sync_id, repo_path, content_hash)
       VALUES ($1, $2, $3, $4, $5, 'content/upgrade-matrix-doc.md', 'sha256-doc-042')",
    )
    .bind(git_doc_binding_id)
    .bind(git_profile_id)
    .bind(workspace_id)
    .bind(content_doc_id)
    .bind(Uuid::new_v4())
    .execute(pool)
    .await?;
  } else {
    sqlx::query(
      "INSERT INTO git_sync_bindings (id, profile_id, workspace_id, doc_id, sync_id, repo_path, content_hash, source_format)
       VALUES ($1, $2, $3, $4, $5, 'content/upgrade-matrix-doc.md', 'sha256-doc-042', 'markdown')",
    )
    .bind(git_doc_binding_id)
    .bind(git_profile_id)
    .bind(workspace_id)
    .bind(content_doc_id)
    .bind(Uuid::new_v4())
    .execute(pool)
    .await?;
  }
  sqlx::query(
    "INSERT INTO git_sync_bindings (id, profile_id, workspace_id, blob_key, repo_path, content_hash, mime_type, file_size)
     VALUES ($1, $2, $3, 'blob-shared-asset', 'assets/diagram.png', 'sha256-file-042', 'image/png', 512)",
  )
  .bind(git_file_binding_id)
  .bind(git_profile_id)
  .bind(workspace_id)
  .execute(pool)
  .await?;
  if checkpoint < 1140 {
    sqlx::query(
      "INSERT INTO git_sync_file_baselines (profile_id, blob_key, content_hash, commit_oid)
       VALUES ($1, 'blob-shared-asset', 'sha256-file-042', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
    )
    .bind(git_profile_id)
    .execute(pool)
    .await?;
  } else {
    sqlx::query(
      "INSERT INTO git_sync_file_baselines (profile_id, blob_key, repo_path, content_hash, commit_oid)
       VALUES ($1, 'blob-shared-asset', 'assets/diagram.png', 'sha256-file-042', 'aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
    )
    .bind(git_profile_id)
    .execute(pool)
    .await?;
  }

  // 6. PDF template, template file, workspace assignment, and approved PDF font
  sqlx::query(
    "INSERT INTO pdf_templates (id, slug, name, version, schema_version, manifest, created_by)
     VALUES ($1, 'upgrade-corp', 'Corporate Report', '1.0.0', '2', '{\"entry\":\"main.typ\"}'::jsonb, $2)",
  )
  .bind(pdf_template_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO pdf_template_files (template_id, file_path, blob_key, content_hash)
     VALUES ($1, 'main.typ', 'pdf/templates/upgrade-corp/main.typ', 'sha256-typ-042')",
  )
  .bind(pdf_template_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO pdf_workspace_template_assignments (workspace_id, template_id, is_default, assigned_by)
     VALUES ($1, $2, true, $3)",
  )
  .bind(workspace_id)
  .bind(pdf_template_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO pdf_fonts (id, family_name, style, weight, blob_key, sha256, license, license_status, uploaded_by, approved_by, approved_at)
     VALUES ($1, 'Upgrade Sans', 'normal', 400, 'pdf/fonts/upgrade-sans.ttf', $2, 'OFL-1.1', 'approved', $3, $3, now())",
  )
  .bind(pdf_font_id)
  .bind(format!("sha256-font-{}", pdf_font_id.simple()))
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  // 7. Branding asset & workspace document brand profile
  sqlx::query(
    "INSERT INTO brand_assets (id, scope, workspace_id, slot, variant, quality_class, storage_kind, storage_key, mime, sha256, byte_size, created_by)
     VALUES ($1, 'workspace', $2, 'logo', 'large', 'print', 'pdf_blob', 'branding/ws-logo.png', 'image/png', 'sha256-brand-042', 2048, $3)",
  )
  .bind(brand_asset_id)
  .bind(workspace_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;
  sqlx::query(
    "INSERT INTO document_brand_profiles (id, scope, workspace_id, logo_large_asset_id, footer_text, color_policy, color_palette_key, updated_by)
     VALUES ($1, 'workspace', $2, $3, 'Confidential 0.42', 'theme_palette', 'balanced', $4)",
  )
  .bind(brand_profile_id)
  .bind(workspace_id)
  .bind(brand_asset_id)
  .bind(owner_user_id)
  .execute(pool)
  .await?;

  Ok(PopulatedUpgradeFixture {
    owner_user_id,
    member_user_id,
    ou_id,
    workspace_id,
    content_doc_id,
    content_yjs_payload,
    doc_history_id,
    doc_version_id,
    overview_doc_id,
    document_type_id,
    status_id,
    classification_id,
    database_id,
    field_id,
    view_id,
    row_id,
    owned_row_doc_id,
    git_profile_id,
    git_doc_binding_id,
    git_file_binding_id,
    pdf_template_id,
    pdf_font_id,
    brand_asset_id,
    brand_profile_id,
  })
}

async fn assert_populated_upgrade_preserved(
  pool: &PgPool,
  fixture: &PopulatedUpgradeFixture,
) -> Result<(), sqlx::Error> {
  // 1. Users & OUs (plus verify SAML OU membership source added in 1141 is accepted)
  let user_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM users WHERE id IN ($1, $2)")
    .bind(fixture.owner_user_id)
    .bind(fixture.member_user_id)
    .fetch_one(pool)
    .await?;
  assert_eq!(user_count, 2);

  let (ou_name, ou_member_count): (String, i64) = sqlx::query_as(
    "SELECT u.name, (SELECT COUNT(*) FROM organization_unit_member m WHERE m.unit_id = u.id)
     FROM organization_unit u WHERE u.id = $1",
  )
  .bind(fixture.ou_id)
  .fetch_one(pool)
  .await?;
  assert_eq!((ou_name.as_str(), ou_member_count), ("Engineering", 2));
  let saml_source_exists: bool = sqlx::query_scalar(
    "SELECT EXISTS(
       SELECT 1 FROM pg_enum e
       JOIN pg_type t ON t.oid = e.enumtypid
       WHERE t.typname = 'organization_unit_member_source' AND e.enumlabel = 'saml'
     )",
  )
  .fetch_one(pool)
  .await?;
  assert!(
    saml_source_exists,
    "1141 must add 'saml' to organization_unit_member_source"
  );

  // 2. Workspace, Yjs document, history, version, metadata, presentation state, and overview binding
  let ws_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id = $1")
    .bind(fixture.workspace_id)
    .fetch_one(pool)
    .await?;
  assert_eq!(ws_name, "Upgrade Matrix Workspace");

  let (title, doc_kind, doc_type_id, status_id, class_id, doc_num): (
    String,
    String,
    Option<Uuid>,
    Option<Uuid>,
    Option<Uuid>,
    Option<String>,
  ) = sqlx::query_as(
    "SELECT title, doc_kind, document_type_id, status_id, classification_id, document_number
     FROM docs WHERE id = $1",
  )
  .bind(fixture.content_doc_id)
  .fetch_one(pool)
  .await?;
  assert_eq!(title, "Upgrade Matrix Doc");
  assert_eq!(doc_kind, "content");
  assert_eq!(doc_type_id, Some(fixture.document_type_id));
  assert_eq!(status_id, Some(fixture.status_id));
  assert_eq!(class_id, Some(fixture.classification_id));
  assert_eq!(doc_num.as_deref(), Some("DOC-042"));

  let primary_mode: Option<String> =
    sqlx::query_scalar("SELECT primary_mode FROM document_presentation_state WHERE doc_id = $1")
      .bind(fixture.content_doc_id)
      .fetch_one(pool)
      .await?;
  assert_eq!(primary_mode.as_deref(), Some("page"));

  let persisted_yjs: Vec<u8> = sqlx::query_scalar(
    "SELECT payload FROM doc_updates WHERE doc_id = $1 AND workspace_id = $2 ORDER BY sequence LIMIT 1",
  )
  .bind(fixture.content_doc_id)
  .bind(fixture.workspace_id)
  .fetch_one(pool)
  .await?;
  assert_eq!(persisted_yjs, fixture.content_yjs_payload);

  let (history_snapshot, version_label): (Vec<u8>, String) = sqlx::query_as(
    "SELECT h.snapshot, v.label
     FROM doc_histories h
     JOIN document_version v ON v.doc_history_id = h.id
     WHERE h.id = $1 AND v.id = $2",
  )
  .bind(fixture.doc_history_id)
  .bind(fixture.doc_version_id)
  .fetch_one(pool)
  .await?;
  assert_eq!(history_snapshot, fixture.content_yjs_payload);
  assert_eq!(version_label, "v1.0-pre");

  let (overview_kind, overview_bound): (String, bool) = sqlx::query_as(
    "SELECT d.doc_kind,
            EXISTS(SELECT 1 FROM workspace_overview_documents o
                   WHERE o.workspace_id = d.workspace_id AND o.folder_id IS NULL AND o.doc_id = d.id)
     FROM docs d WHERE d.id = $1",
  )
  .bind(fixture.overview_doc_id)
  .fetch_one(pool)
  .await?;
  assert_eq!((overview_kind.as_str(), overview_bound), ("overview", true));

  // 3. Database schema, view, row, cell value, and optional owned database_row doc
  let (db_title, field_name, view_name, row_title, cell_value): (String, String, String, String, serde_json::Value) =
    sqlx::query_as(
      "SELECT d.title, f.name, v.name, r.title, c.value_json
     FROM workspace_databases d
     JOIN workspace_database_fields f ON f.database_id = d.id AND f.id = $2
     JOIN workspace_database_views v ON v.database_id = d.id AND v.id = $3
     JOIN workspace_database_rows r ON r.database_id = d.id AND r.id = $4
     JOIN workspace_database_cell_values c ON c.database_id = d.id AND c.row_id = r.id AND c.field_id = f.id
     WHERE d.id = $1",
    )
    .bind(fixture.database_id)
    .bind(fixture.field_id)
    .bind(fixture.view_id)
    .bind(fixture.row_id)
    .fetch_one(pool)
    .await?;
  assert_eq!(db_title, "Release Tracker");
  assert_eq!(field_name, "Summary");
  assert_eq!(view_name, "Default Table");
  assert_eq!(row_title, "Verify 0.42 upgrade");
  assert_eq!(cell_value, serde_json::json!("Preserved across upgrade"));

  if let Some(owned_row_doc_id) = fixture.owned_row_doc_id {
    let (owns_doc, row_doc_kind): (bool, String) = sqlx::query_as(
      "SELECT r.owns_content_doc, d.doc_kind
       FROM workspace_database_rows r
       JOIN docs d ON d.id = r.doc_id
       WHERE r.id = $1 AND d.id = $2",
    )
    .bind(fixture.row_id)
    .bind(owned_row_doc_id)
    .fetch_one(pool)
    .await?;
    assert_eq!((owns_doc, row_doc_kind.as_str()), (true, "database_row"));
  }

  // 4. Git Sync profile, document/file bindings, and per-path file baseline (backfilled by 1131/1140)
  let (doc_path, doc_format, file_path, baseline_path, baseline_hash): (
    String,
    Option<String>,
    String,
    String,
    String,
  ) = sqlx::query_as(
    "SELECT doc_b.repo_path, doc_b.source_format, file_b.repo_path, bl.repo_path, bl.content_hash
     FROM git_sync_profiles p
     JOIN git_sync_bindings doc_b ON doc_b.profile_id = p.id AND doc_b.id = $2 AND doc_b.binding_kind = 'document'
     JOIN git_sync_bindings file_b ON file_b.profile_id = p.id AND file_b.id = $3 AND file_b.binding_kind = 'file'
     JOIN git_sync_file_baselines bl ON bl.profile_id = p.id AND bl.blob_key = file_b.blob_key
     WHERE p.id = $1",
  )
  .bind(fixture.git_profile_id)
  .bind(fixture.git_doc_binding_id)
  .bind(fixture.git_file_binding_id)
  .fetch_one(pool)
  .await?;
  assert_eq!(doc_path, "content/upgrade-matrix-doc.md");
  assert_eq!(doc_format.as_deref(), Some("markdown"));
  assert_eq!(file_path, "assets/diagram.png");
  assert_eq!(baseline_path, "assets/diagram.png");
  assert_eq!(baseline_hash, "sha256-file-042");

  // 5. PDF template, file, workspace assignment, and approved PDF font
  let (tpl_slug, tpl_file_path, is_default, font_family, font_status): (String, String, bool, String, String) =
    sqlx::query_as(
      "SELECT t.slug, tf.file_path, a.is_default, f.family_name, f.license_status
     FROM pdf_templates t
     JOIN pdf_template_files tf ON tf.template_id = t.id
     JOIN pdf_workspace_template_assignments a ON a.template_id = t.id AND a.workspace_id = $2
     JOIN pdf_fonts f ON f.id = $3
     WHERE t.id = $1",
    )
    .bind(fixture.pdf_template_id)
    .bind(fixture.workspace_id)
    .bind(fixture.pdf_font_id)
    .fetch_one(pool)
    .await?;
  assert_eq!(tpl_slug, "upgrade-corp");
  assert_eq!(tpl_file_path, "main.typ");
  assert!(is_default);
  assert_eq!(
    (font_family.as_str(), font_status.as_str()),
    ("Upgrade Sans", "approved")
  );

  // 6. Branding asset & workspace document brand profile
  let (asset_key, footer_text): (String, Option<String>) = sqlx::query_as(
    "SELECT a.storage_key, p.footer_text
     FROM brand_assets a
     JOIN document_brand_profiles p ON p.logo_large_asset_id = a.id
     WHERE a.id = $1 AND p.id = $2",
  )
  .bind(fixture.brand_asset_id)
  .bind(fixture.brand_profile_id)
  .fetch_one(pool)
  .await?;
  assert_eq!(asset_key, "branding/ws-logo.png");
  assert_eq!(footer_text.as_deref(), Some("Confidential 0.42"));

  // 7. Post-1140 v1.0 additive schema readiness (MFA, Passkeys, SCIM, Notion/Confluence, SIEM watermark)
  let v1_schema_ready: (bool, bool, bool, bool, bool) = sqlx::query_as(
    "SELECT
       to_regclass('public.user_mfa_totp') IS NOT NULL,
       to_regclass('public.user_webauthn_credentials') IS NOT NULL,
       to_regclass('public.scim_tokens') IS NOT NULL,
       EXISTS(SELECT 1 FROM public.audit_siem_watermark WHERE id = 1),
       EXISTS(
         SELECT 1 FROM pg_constraint
         WHERE conrelid = 'public.workspace_imports'::regclass
           AND conname = 'workspace_imports_selected_format_check'
           AND pg_get_constraintdef(oid) LIKE '%notion_zip%'
           AND pg_get_constraintdef(oid) LIKE '%confluence_zip%'
       )",
  )
  .fetch_one(pool)
  .await?;
  assert_eq!(v1_schema_ready, (true, true, true, true, true));

  Ok(())
}

#[tokio::test]
async fn upgrade_matrix_0_42_pre_okf_1126_to_head_preserves_populated_data() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("upgrade_0_42_pre_okf_1126").await?;
    pools.push(pool.clone());

    install_checkpoint_through(&pool, 1126).await?;
    let fixture = seed_populated_0_42_dataset(&pool, 1126).await?;

    // Upgrade from populated pre-OKF 1126 checkpoint to HEAD (includes validate_final_invariants).
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("upgrade populated 1126 checkpoint to HEAD");
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;

    // Complete Stage-2 overview/doc_kind startup cutover required when crossing 1127.
    myoxus_infrastructure::doc_kind_cutover::run_stage2_cutover(&pool)
      .await
      .expect("complete Stage-2 doc_kind cutover from 1126");
    myoxus_infrastructure::doc_kind_cutover::assert_stage2_cutover_complete(&pool)
      .await
      .expect("Stage-2 cutover guard must pass after upgrade");

    // Second migration run must be completely idempotent.
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("idempotent second migrations::run after 1126 upgrade");
    assert_current_ledger(&pool).await;

    assert_populated_upgrade_preserved(&pool, &fixture).await?;
    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated 1126 upgrade matrix database");
  match result {
    Ok(result) => result.expect("verify populated 1000..=1126 -> HEAD upgrade matrix"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn upgrade_matrix_0_42_post_git_sync_r2_1140_to_head_preserves_populated_data() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("upgrade_0_42_post_git_sync_1140").await?;
    pools.push(pool.clone());

    install_checkpoint_through(&pool, 1140).await?;
    let fixture = seed_populated_0_42_dataset(&pool, 1140).await?;

    // Upgrade from populated post-Git-Sync-R2 1140 checkpoint to HEAD (includes validate_final_invariants).
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("upgrade populated 1140 checkpoint to HEAD");
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;

    // Startup Stage-2 cutover must be a clean no-op on an already-cutover 1140 installation.
    let cutover = myoxus_infrastructure::doc_kind_cutover::run_stage2_cutover(&pool)
      .await
      .expect("Stage-2 cutover no-op on 1140 checkpoint");
    assert_eq!(cutover.workspaces_stamped, 0);
    assert_eq!(cutover.database_rows_backfilled, 0);
    myoxus_infrastructure::doc_kind_cutover::assert_stage2_cutover_complete(&pool)
      .await
      .expect("Stage-2 cutover guard must pass after 1140 upgrade");

    // Second migration run must be completely idempotent.
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("idempotent second migrations::run after 1140 upgrade");
    assert_current_ledger(&pool).await;

    assert_populated_upgrade_preserved(&pool, &fixture).await?;
    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated 1140 upgrade matrix database");
  match result {
    Ok(result) => result.expect("verify populated 1000..=1140 -> HEAD upgrade matrix"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn migration_1155_template_slot_overrides_roundtrip_and_failsafe_audit() {
  use myoxus_domain::template_slot_override::{
    TemplateSlotOverrideRepository, TemplateSlotOverrideUpsert, TemplateSlotScope, TemplateSlotStatus,
  };
  use myoxus_infrastructure::feature_bundles::capture_shipped_feature_source_set;
  use myoxus_infrastructure::mail::MailTemplateProvider;
  use myoxus_infrastructure::template_slot_override::{
    OverlayHtmlCatalog, OverlayMailCatalog, PgTemplateSlotOverrideRepository,
  };
  use myoxus_public_render::HtmlRendererProvider;
  use std::path::Path;
  use std::sync::Arc;

  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("template_slot_overrides_1155").await?;
    pools.push(pool.clone());

    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("run migrations through 1155");

    let repo = PgTemplateSlotOverrideRepository::new(pool.clone());
    assert!(repo.list_by_scope(TemplateSlotScope::Mail).await.expect("list mail").is_empty());
    assert!(repo.list_by_scope(TemplateSlotScope::Html).await.expect("list html").is_empty());

    // Locked HTML security/runtime slots, byte-invalid payloads, and sha256 mismatches
    // all fail closed at the repository boundary.
    for locked in [
      "mcp_oauth.html.tera",
      "assets/mcp-oauth.js",
      "assets/public.js",
      "i18n/mcp_oauth/en.json",
    ] {
      let err = repo
        .upsert(&TemplateSlotOverrideUpsert {
          scope: TemplateSlotScope::Html,
          slot_path: locked.to_owned(),
          content_bytes: b"blocked".to_vec(),
          sha256: hex::encode(sha2::Sha256::digest(b"blocked")),
          updated_by: None,
        })
        .await
        .expect_err("locked HTML slot must fail closed");
      assert!(
        matches!(err, myoxus_domain::repositories::RepositoryError::Validation(_)),
        "expected validation error for locked slot {locked}, got {err:?}"
      );
    }
    for (label, bytes, sha) in [
      ("empty", Vec::new(), hex::encode(sha2::Sha256::digest(b""))),
      ("nul-byte", b"body\0{}".to_vec(), hex::encode(sha2::Sha256::digest(b"body\0{}"))),
      (
        "invalid-utf8",
        vec![0xff, 0xfe],
        hex::encode(sha2::Sha256::digest([0xffu8, 0xfe])),
      ),
      ("sha-mismatch", b"body {}".to_vec(), "0".repeat(64)),
    ] {
      let err = repo
        .upsert(&TemplateSlotOverrideUpsert {
          scope: TemplateSlotScope::Html,
          slot_path: "assets/public.css".to_owned(),
          content_bytes: bytes,
          sha256: sha,
          updated_by: None,
        })
        .await
        .expect_err("byte/hash-invalid override must fail closed");
      assert!(
        matches!(err, myoxus_domain::repositories::RepositoryError::Validation(_)),
        "expected validation error for {label}, got {err:?}"
      );
    }

    let shipped = capture_shipped_feature_source_set(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates"))
      .expect("capture shipped Feature source set");
    let mail_base = shipped.resolved.mail_catalog.expect("shipped mail catalog");
    let html_base = shipped.resolved.html_catalog.expect("shipped html catalog");

    let mail_overlay = OverlayMailCatalog::new(mail_base.clone(), Uuid::new_v4()).expect("init mail overlay");
    let html_overlay = OverlayHtmlCatalog::new(html_base.clone(), Uuid::new_v4()).expect("init html overlay");

    // Persist valid sparse overrides for Mail & HTML and verify reload + restart persistence.
    let orig_verify = String::from_utf8(mail_base.files["de/verify-email.html"].clone()).expect("utf8 verify-email");
    let custom_verify = orig_verify.replacen(
      "{% endblock introduction %}",
      " DB-ROUNDTRIP-UT10{% endblock introduction %}",
      1,
    );
    assert_ne!(custom_verify, orig_verify);
    repo
      .upsert(&TemplateSlotOverrideUpsert {
        scope: TemplateSlotScope::Mail,
        slot_path: "de/verify-email.html".to_owned(),
        content_bytes: custom_verify.as_bytes().to_vec(),
        sha256: hex::encode(sha2::Sha256::digest(custom_verify.as_bytes())),
        updated_by: None,
      })
      .await
      .expect("upsert mail override");

    let mut custom_css = html_base.files["assets/public.css"].clone();
    custom_css.extend_from_slice(b"\n/* db-roundtrip-ut10 */\n");
    repo
      .upsert(&TemplateSlotOverrideUpsert {
        scope: TemplateSlotScope::Html,
        slot_path: "assets/public.css".to_owned(),
        content_bytes: custom_css.clone(),
        sha256: hex::encode(sha2::Sha256::digest(&custom_css)),
        updated_by: None,
      })
      .await
      .expect("upsert html override");

    mail_overlay.reload_from_db(&pool).await.expect("reload mail overlay");
    html_overlay.reload_from_db(&pool).await.expect("reload html overlay");
    assert!(
      mail_overlay
        .renderer()
        .render_sample_for_slot("de/verify-email.html", Some("de"))
        .expect("render overridden mail")
        .html
        .contains("DB-ROUNDTRIP-UT10")
    );
    assert!(
      html_overlay
        .renderer()
        .expect("render overridden html")
        .public_css()
        .contains("db-roundtrip-ut10")
    );

    // Inject a broken Tera override directly via SQL to simulate a post-upgrade contract break.
    sqlx::query(
      "INSERT INTO template_slot_overrides (scope, slot_path, content_bytes, sha256) VALUES ('html', 'rsvp_page.html.tera', $1, 'broken-sha')",
    )
    .bind(b"{% if unclosed %}broken".as_slice())
    .execute(&pool)
    .await?;

    // Fresh overlay (simulating restart) must not abort, keeps valid overrides, falls back on broken slot,
    // and writes one durable template_slot_override.incompatible audit event.
    let restarted_html = OverlayHtmlCatalog::new(html_base, Uuid::new_v4()).expect("init restarted html overlay");
    restarted_html
      .reload_from_db(&pool)
      .await
      .expect("fail-safe reload after simulated upgrade");
    assert!(
      restarted_html
        .renderer()
        .expect("renderer stays healthy")
        .public_css()
        .contains("db-roundtrip-ut10")
    );
    let rsvp_diag = restarted_html
      .diagnostics()
      .into_iter()
      .find(|d| d.slot_path == "rsvp_page.html.tera")
      .expect("rsvp diagnostic present");
    assert_eq!(rsvp_diag.status, TemplateSlotStatus::Incompatible);
    assert!(rsvp_diag.incompatibility_reason.is_some());

    let audit_count_after_first: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM admin_audit_log WHERE event_key = 'template_slot_override.incompatible' AND target_id = 'html:rsvp_page.html.tera'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(audit_count_after_first, 1);

    // Repeating reload with the same unchanged broken row does not flood duplicate audit events.
    restarted_html
      .reload_from_db(&pool)
      .await
      .expect("second reload dedupes audit");
    let audit_count_after_second: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM admin_audit_log WHERE event_key = 'template_slot_override.incompatible' AND target_id = 'html:rsvp_page.html.tera'",
    )
    .fetch_one(&pool)
    .await?;
    assert_eq!(audit_count_after_second, 1);

    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated template_slot_overrides_1155 database");
  match result {
    Ok(result) => result.expect("verify migration 1155 template_slot_overrides roundtrip and fail-safe audit"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}

#[tokio::test]
async fn migration_1156_docs_editor_kind_and_text_doc_consolidation_upgrade_from_1155() {
  let mut harness = DatabaseHarness::new().await.expect("connect migration harness");
  let mut pools = Vec::new();
  let result = std::panic::AssertUnwindSafe(async {
    let pool = harness.create("upgrade_1155_to_1156").await?;
    pools.push(pool.clone());

    install_checkpoint_through(&pool, 1155).await?;

    let user_id = Uuid::new_v4();
    let ws_id = Uuid::new_v4();
    let dst_ws_id = Uuid::new_v4();
    let std_doc_id = Uuid::new_v4();
    let wb_doc_id = Uuid::new_v4();
    let wb_rev_id = Uuid::new_v4();
    let td_doc_id = Uuid::new_v4();
    let td_pkg_id = Uuid::new_v4();
    let op_id = Uuid::new_v4();
    let sha = vec![0x5Au8; 32];

    sqlx::query("INSERT INTO users (id, email, name) VALUES ($1, $2, 'Upgrade 1156')")
      .bind(user_id)
      .bind(format!("upgrade-1156-{user_id}@myoxus.test"))
      .execute(&pool)
      .await?;
    for ws in [ws_id, dst_ws_id] {
      sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'Upgrade 1156 WS')")
        .bind(ws)
        .bind(user_id)
        .execute(&pool)
        .await?;
    }
    sqlx::query(
      r#"INSERT INTO user_preferences (user_id, "values")
         VALUES ($1, '{"wordDocShowRuler": false, "wordDocShowPageGuides": false, "locale": "de"}'::jsonb)"#,
    )
    .bind(user_id)
    .execute(&pool)
    .await?;

    for (doc_id, title) in [
      (std_doc_id, "Standard Doc"),
      (wb_doc_id, "Workbook Doc"),
      (td_doc_id, "Text Doc"),
    ] {
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by)
         VALUES ($1, $2, $3, $4, $5)",
      )
      .bind(doc_id)
      .bind(ws_id)
      .bind(doc_id.to_string())
      .bind(title)
      .bind(user_id)
      .execute(&pool)
      .await?;
    }

    let mut tx = pool.begin().await?;
    sqlx::query("INSERT INTO document_workbooks (doc_id, original_revision_id, head_revision_id) VALUES ($1, $2, $2)")
      .bind(wb_doc_id)
      .bind(wb_rev_id)
      .execute(&mut *tx)
      .await?;
    sqlx::query(
      r#"INSERT INTO workbook_revisions (doc_id, revision_id, package, sheets, calculation, signed, created_at)
         VALUES ($1, $2, '\x01020304'::bytea, '[{"id":"00000000-0000-0000-0000-000000000001","name":"Sheet1"}]'::jsonb, '{}'::jsonb, false, now())"#,
    )
    .bind(wb_doc_id)
    .bind(wb_rev_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
      "INSERT INTO document_word_docs (doc_id, original_package_id, head_package_id, edited, created_at, updated_at)
       VALUES ($1, $2, $2, false, now(), now())",
    )
    .bind(td_doc_id)
    .bind(td_pkg_id)
    .execute(&mut *tx)
    .await?;
    sqlx::query(
      "INSERT INTO document_word_doc_packages (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
       VALUES ($1, $2, 'text-doc-packages/pre1156', $3, 2048, 'docx', 'docx', now())",
    )
    .bind(td_doc_id)
    .bind(td_pkg_id)
    .bind(&sha)
    .execute(&mut *tx)
    .await?;
    tx.commit().await?;

    let history_id: i64 = sqlx::query_scalar(
      "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, word_doc_package_id, word_doc_is_original)
       VALUES ($1, $2, '\x01'::bytea, $3, true) RETURNING id",
    )
    .bind(td_doc_id)
    .bind(ws_id)
    .bind(td_pkg_id)
    .fetch_one(&pool)
    .await?;
    sqlx::query(
      "INSERT INTO comments (id, workspace_id, doc_id, external_author, word_durable_id, body, resolved)
       VALUES ($1, $2, $3, '{\"displayName\":\"Alice\"}'::jsonb, 'dur-1156', '{}'::jsonb, false)",
    )
    .bind(Uuid::new_v4())
    .bind(ws_id)
    .bind(td_doc_id)
    .execute(&pool)
    .await?;
    sqlx::query(
      "INSERT INTO workspace_content_operations (id, idempotency_id, actor_id, kind, source_workspace_id, target_workspace_id, status, manifest_hash)
       VALUES ($1, $2, $3, 'copy', $4, $5, 'queued', repeat('c', 64))",
    )
    .bind(op_id)
    .bind(Uuid::new_v4())
    .bind(user_id)
    .bind(ws_id)
    .bind(dst_ws_id)
    .execute(&pool)
    .await?;
    sqlx::query(
      "INSERT INTO workspace_content_operation_staging
       (operation_id, sequence, resource_workspace_id, resource_kind, resource_id, object_key, content_hash, size_bytes)
       VALUES ($1, 0, $2, 'word_doc_package', $3, 'text-doc-packages/pre1156', repeat('d', 64), 2048)",
    )
    .bind(op_id)
    .bind(ws_id)
    .bind(td_pkg_id.to_string())
    .execute(&pool)
    .await?;
    sqlx::query(
      "INSERT INTO workspace_content_operation_compensations
       (operation_id, sequence, kind, target_workspace_id, target_kind, target_id)
       VALUES ($1, 0, 'delete_package', $2, 'word_doc_package', 'text-doc-packages/pre1156')",
    )
    .bind(op_id)
    .bind(dst_ws_id)
    .execute(&pool)
    .await?;

    // Run canonical forward migration 1156 on the populated 1155 checkpoint.
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("upgrade populated 1155 checkpoint through 1156");
    assert_current_ledger(&pool).await;
    assert_forward_schema(&pool).await;

    let kinds: Vec<(Uuid, String)> = sqlx::query_as("SELECT id, editor_kind FROM docs WHERE id = ANY($1)")
      .bind(&[std_doc_id, wb_doc_id, td_doc_id][..])
      .fetch_all(&pool)
      .await?;
    let kind_of = |id: Uuid| kinds.iter().find(|(k, _)| *k == id).map(|(_, v)| v.as_str());
    assert_eq!(kind_of(std_doc_id), Some("standard"));
    assert_eq!(kind_of(wb_doc_id), Some("workbook"));
    assert_eq!(kind_of(td_doc_id), Some("text_document"));

    let (hist_pkg, hist_orig): (Option<Uuid>, bool) =
      sqlx::query_as("SELECT text_doc_package_id, text_doc_is_original FROM doc_histories WHERE id = $1")
        .bind(history_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!((hist_pkg, hist_orig), (Some(td_pkg_id), true));

    let durable_id: Option<String> =
      sqlx::query_scalar("SELECT text_doc_durable_id FROM comments WHERE doc_id = $1")
        .bind(td_doc_id)
        .fetch_one(&pool)
        .await?;
    assert_eq!(durable_id.as_deref(), Some("dur-1156"));

    let (staging_kind, comp_kind): (String, String) = sqlx::query_as(
      "SELECT
         (SELECT resource_kind FROM workspace_content_operation_staging WHERE operation_id = $1),
         (SELECT target_kind FROM workspace_content_operation_compensations WHERE operation_id = $1)",
    )
    .bind(op_id)
    .fetch_one(&pool)
    .await?;
    assert_eq!((staging_kind.as_str(), comp_kind.as_str()), ("text_doc_package", "text_doc_package"));

    let prefs_json: serde_json::Value =
      sqlx::query_scalar(r#"SELECT "values" FROM user_preferences WHERE user_id = $1"#)
        .bind(user_id)
        .fetch_one(&pool)
        .await?;
    assert!(prefs_json.get("wordDocShowRuler").is_none());
    assert!(prefs_json.get("wordDocShowPageGuides").is_none());
    assert_eq!(prefs_json.get("textDocShowRuler"), Some(&serde_json::json!(false)));
    assert_eq!(prefs_json.get("textDocShowPageGuides"), Some(&serde_json::json!(false)));
    assert_eq!(prefs_json.get("locale"), Some(&serde_json::json!("de")));

    // Verify UserPreferences strict #[serde(deny_unknown_fields)] deserializes migrated JSONB cleanly.
    let parsed: myoxus_application::auth::UserPreferences =
      serde_json::from_value(prefs_json).expect("migrated user_preferences must deserialize strictly");
    assert_eq!(parsed.text_doc_show_ruler, Some(false));
    assert_eq!(parsed.text_doc_show_page_guides, Some(false));

    Ok::<(), sqlx::Error>(())
  })
  .catch_unwind()
  .await;
  let cleanup = harness.cleanup(pools).await;
  cleanup.expect("remove isolated upgrade_1155_to_1156 database");
  match result {
    Ok(result) => result.expect("verify migration 1156 upgrade from populated 1155 checkpoint"),
    Err(panic) => std::panic::resume_unwind(panic),
  }
}
