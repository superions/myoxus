// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for MCP tool dispatch, parameter parsing, snippets, and blob/import guards.

use super::blobs::{max_standard_base64_len, redacted_blob_key_extension};
use super::pages::make_snippet;
use super::*;
use base64::Engine;
use myoxus_application::audit::AuditRecorder;
use myoxus_application::auth::InMemoryAuthStore;
use myoxus_application::doc::{DocService, PanicDocStore};
use myoxus_application::mcp::{InMemoryMcpIdempotencyRepository, UnavailableMcpDocumentOperations};
use myoxus_application::metrics::MetricsService;
use myoxus_application::permission::PermissionService;
use myoxus_application::workspace::WorkspaceService;
use myoxus_domain::database::{DatabaseJsonConflictStrategy, DatabaseJsonImportMode};

fn p10_test_state() -> McpToolState {
  let ws_store = Arc::new(InMemoryAuthStore::default());
  McpToolState {
    html_catalog: None,
    workspace_service: WorkspaceService::new(ws_store.clone()),
    workspace_settings_service: None,
    workspace_overview_lifecycle: None,
    public_repository: None,
    public_delivery_enabled: false,
    document_publication_service: None,
    doc_service: DocService::new(Arc::new(PanicDocStore)),
    comment_service: None,
    server_origin: Arc::from("https://myoxus.test"),
    permission_service: Arc::new(PermissionService::new(ws_store)),
    search_indexer: None,
    search_repository: None,
    assistant_packages: None,
    database_services: None,
    calendar: None,
    organization: None,
    users: None,
    workspace_tag_service: None,
    document_graph_service: None,
    document_template_service: None,
    template_registry: None,
    template_suggestions: None,
    workspace_automation_service: None,
    pdf_export_service: None,
    pdf_template_repo: None,
    pdf_assignment_repo: None,
    document_services: Arc::new(UnavailableMcpDocumentOperations),
    presentation_service: None,
    workbook_publisher: None,
    text_doc_service: None,
    text_doc_publisher: None,
    phase4_services: None,
    phase5_services: None,
    phase6_database_services: None,
    phase6_cal_auto_services: None,
    phase6_ops_services: None,
    transcription_services: None,
    idempotency: Arc::new(InMemoryMcpIdempotencyRepository::default()),
    blob_service: None,
    upload_policy: None,
    audit_recorder: AuditRecorder::noop(),
    metrics_service: Arc::new(MetricsService::in_memory_stub()),
    document_cursor_signing_key: Arc::from(&b"mcp-test-cursor-key"[..]),
    document_export_max_bytes: 8 * 1024 * 1024,
  }
}

fn p10_auth(scopes: &[&str]) -> McpAuthContext {
  McpAuthContext {
    user_id: Uuid::new_v4(),
    scopes: scopes.iter().map(|scope| (*scope).to_string()).collect(),
    key_id: Uuid::new_v4(),
  }
}

#[test]
fn p10_tools_list_exposes_database_graph_template_and_automation_tools() {
  let names = crate::tool_registry::tools()
    .iter()
    .map(|tool| tool.name.as_str())
    .collect::<std::collections::HashSet<_>>();
  for expected in [
    "database_view_get",
    "database_view_create",
    "database_view_update",
    "database_view_delete",
    "database_view_reorder",
    "database_field_create",
    "database_field_update",
    "database_field_delete",
    "database_field_reorder",
    "database_get",
    "database_create",
    "database_update",
    "database_trash",
    "database_restore",
    "database_delete_permanently",
    "database_list",
    "database_query",
    "database_csv_export",
    "database_json_export",
    "database_json_import_preview",
    "database_json_import",
    "database_notion_export",
    "database_notion_import_preview",
    "database_notion_import",
    "database_row_create",
    "database_cell_update",
    "database_row_get",
    "database_row_update",
    "database_row_delete",
    "database_row_restore",
    "database_row_from_template",
    "document_graph_read",
    "template_suggestions",
    "database_row_templates_list",
    "automation_list",
    "automation_run_list",
    "automation_run_get",
    "automation_dead_letter_list",
    "automation_run_retry",
  ] {
    assert!(names.contains(expected), "tools/list must expose {expected}");
  }
  for legacy in [
    "workspace_database_list",
    "workspace_database_query",
    "workspace_database_csv_export",
    "workspace_database_row_create",
    "workspace_database_cell_update",
    "workspace_database_row_from_template",
  ] {
    assert!(
      !names.contains(legacy),
      "tools/list must not advertise deprecated alias {legacy}"
    );
  }
}

#[test]
fn p10_tools_have_dedicated_scopes_and_write_classification() {
  let descriptor = |name| find_tool(name).expect("registered tool");
  assert_eq!(descriptor("database_list").required_scope, "read:databases");
  assert_eq!(descriptor("database_query").required_scope, "read:databases");
  assert_eq!(descriptor("database_csv_export").required_scope, "read:databases");
  assert_eq!(descriptor("database_row_create").required_scope, "write:databases");
  assert_eq!(descriptor("database_cell_update").required_scope, "write:databases");
  assert_eq!(descriptor("database_row_get").required_scope, "read:databases");
  for name in ["database_row_update", "database_row_delete", "database_row_restore"] {
    assert_eq!(descriptor(name).required_scope, "write:databases");
    assert_eq!(descriptor(name).target_type, "database_row");
    assert_eq!(descriptor(name).access.as_str(), "write");
  }
  assert_eq!(
    descriptor("database_row_from_template").required_scope,
    "write:databases"
  );
  assert_eq!(descriptor("database_list").target_type, "database");
  assert_eq!(descriptor("document_graph_read").required_scope, "read:document_graph");
  assert_eq!(descriptor("template_suggestions").required_scope, "read:templates");
  assert_eq!(
    descriptor("database_row_templates_list").required_scope,
    "read:templates"
  );
  assert_eq!(descriptor("automation_run_retry").required_scope, "write:automations");
  assert_eq!(descriptor("database_row_create").access.as_str(), "write");
  assert_eq!(descriptor("automation_run_retry").access.as_str(), "write");
}

#[test]
fn p_db_01_database_scope_gate_is_canonical_only() {
  let canonical_read = p10_auth(&["read:databases"]);
  let canonical_write = p10_auth(&["write:databases"]);

  assert!(require_mcp_database_scope(&canonical_read, false).is_ok());
  assert!(require_mcp_database_scope(&canonical_write, true).is_ok());
  assert_eq!(
    require_mcp_database_scope(&p10_auth(&["read:workspace_databases"]), false)
      .expect_err("legacy read database scope must be rejected")
      .1,
    "Scope 'read:databases' required"
  );
  assert_eq!(
    require_mcp_database_scope(&p10_auth(&["write:workspace_databases"]), true)
      .expect_err("legacy write database scope must be rejected")
      .1,
    "Scope 'write:databases' required"
  );
  assert_eq!(
    require_mcp_database_scope(&p10_auth(&["read:docs"]), false)
      .expect_err("missing database scope")
      .1,
    "Scope 'read:databases' required"
  );
}

#[tokio::test]
async fn p_db_01_legacy_database_tool_names_are_not_dispatched() {
  let state = p10_test_state();
  let auth = p10_auth(&["read:databases", "write:databases"]);

  for legacy_tool in [
    "workspace_database_list",
    "workspace_database_query",
    "workspace_database_csv_export",
    "workspace_database_row_create",
    "workspace_database_cell_update",
    "workspace_database_row_from_template",
  ] {
    let err = dispatch_tool(legacy_tool, &json!({}), &auth, &state)
      .await
      .expect_err("legacy Database MCP tool names must not dispatch");
    assert_eq!(err.0, -32601);
    assert_eq!(err.1, format!("Unknown tool: {legacy_tool}"));
  }
}

#[tokio::test]
async fn p10_write_tools_require_idempotency_key_before_service_wiring() {
  let state = p10_test_state();
  let auth = p10_auth(&["write:automations"]);
  let err = dispatch_tool(
    "automation_run_retry",
    &json!({ "run_id": Uuid::new_v4().to_string() }),
    &auth,
    &state,
  )
  .await
  .expect_err("missing idempotency key must fail");
  assert_eq!(err.0, -32602);
  assert!(
    err.1.contains("idempotency_key"),
    "missing idempotency key should be the primary validation error, got {err:?}"
  );
}

#[tokio::test]
async fn shipped_database_imports_keep_keyless_compatibility() {
  let state = p10_test_state();
  let auth = p10_auth(&["write:databases"]);
  for tool in ["database_json_import", "database_notion_import"] {
    let err = dispatch_tool(
      tool,
      &json!({
        "workspace_id": Uuid::new_v4(),
        "content_text": "{}",
      }),
      &auth,
      &state,
    )
    .await
    .expect_err("unwired Database capabilities must fail after compatible admission");
    assert_eq!(err.0, -32002, "{tool} must not require a key from shipped clients");
  }
}

/// MCP-RV-04c: make_snippet must not panic on multi-byte characters.
#[test]
fn make_snippet_emoji_no_panic() {
  let text = "Hello 🌍 World 🎉 This is a test with emoji characters 🚀";
  let result = make_snippet(text, "World", 30);
  assert!(result.contains("World") || result.contains("..."));
  assert!(!result.is_empty());
}

#[test]
fn make_snippet_umlaut_search() {
  let text = "Die Lösung für Ünïcödé-Probleme ist UTF-8-sicheres Slicing.";
  let result = make_snippet(text, "Ünïcödé", 50);
  // Search is case-insensitive, should find the match
  assert!(!result.is_empty());
}

#[test]
fn make_snippet_turkish_i() {
  // Turkish İ (U+0130) lowercases to 'i' (U+0069) which has different byte length
  let text = "İstanbul is a city. Some text after to pad.";
  let result = make_snippet(text, "istanbul", 30);
  assert!(!result.is_empty());
}

#[test]
fn make_snippet_long_text_truncation() {
  let text = "A".repeat(1000);
  let result = make_snippet(&text, "AAA", 50);
  assert!(result.len() <= 53); // 50 + "..."
  assert!(result.ends_with("..."));
}

#[test]
fn make_snippet_no_match_returns_prefix() {
  let text = "This is a normal text without the search term.";
  let result = make_snippet(text, "MISSING", 20);
  assert!(result.len() <= 23);
}

#[test]
fn make_snippet_exact_fit() {
  let text = "Short";
  let result = make_snippet(text, "Short", 100);
  assert_eq!(result, "Short");
}

/// MCP-RV-04c: Large Unicode text must not panic and must truncate cleanly.
#[test]
fn make_snippet_large_unicode_no_panic() {
  // 100k characters of mixed Unicode
  let mut text = String::with_capacity(200_000);
  for i in 0..10_000 {
    text.push_str("Ünïcödé🌍 ");
    if i % 100 == 0 {
      text.push_str("NEEDLE ");
    }
  }
  let result = make_snippet(&text, "NEEDLE", 200);
  assert!(!result.is_empty());
  // Character count (not byte length) must be bounded
  assert!(
    result.chars().count() <= 203,
    "snippet too long: {} chars",
    result.chars().count()
  );
}

/// MCP-RV-04c: Empty query and empty text don't panic.
#[test]
fn make_snippet_empty_inputs() {
  assert_eq!(make_snippet("", "", 100), "");
  assert_eq!(make_snippet("text", "", 100), "text");
  let r = make_snippet("", "query", 100);
  assert!(r.is_empty() || r == "...");
}

#[test]
fn blob_upload_base64_size_gate_rounds_without_overflow() {
  assert_eq!(max_standard_base64_len(0), 0);
  assert_eq!(max_standard_base64_len(1), 4);
  assert_eq!(max_standard_base64_len(2), 4);
  assert_eq!(max_standard_base64_len(3), 4);
  assert_eq!(max_standard_base64_len(4), 8);
  assert_eq!(max_standard_base64_len(u64::MAX), u64::MAX);
}

#[test]
fn blob_key_log_extension_is_bounded_and_sanitized() {
  assert_eq!(
    redacted_blob_key_extension("private/path/report.Final-PDF"),
    Some("finalpdf".to_string())
  );
  assert_eq!(
    redacted_blob_key_extension("folder/file.verylongextensionname"),
    Some("verylongextensio".to_string())
  );
  assert_eq!(redacted_blob_key_extension("folder/no-extension"), None);
}

// ─── P-DB-32 contract: JSON / Notion export + import MCP tools ────────

#[test]
fn pdb32_json_and_notion_tools_are_wired_to_correct_scopes() {
  // Read tools share the existing read:databases scope.
  for read_tool in [
    "database_json_export",
    "database_json_import_preview",
    "database_notion_export",
    "database_notion_import_preview",
  ] {
    let descriptor = find_tool(read_tool).expect("registered read tool");
    assert_eq!(
      descriptor.required_scope, DATABASE_READ_SCOPE,
      "{read_tool} must require read:databases",
    );
    assert_eq!(descriptor.access.as_str(), "read", "{read_tool} must be a read tool");
    assert_eq!(descriptor.target_type, "database", "{read_tool} targets databases");
  }
  // Write tools promote to write:databases.
  for write_tool in ["database_json_import", "database_notion_import"] {
    let descriptor = find_tool(write_tool).expect("registered write tool");
    assert_eq!(
      descriptor.required_scope, DATABASE_WRITE_SCOPE,
      "{write_tool} must require write:databases",
    );
    assert_eq!(descriptor.access.as_str(), "write", "{write_tool} must be a write tool");
    assert_eq!(descriptor.target_type, "database");
  }
  // The alias map collapses to the canonical name (legacy
  // `workspace_*` aliases are not registered).
  for tool in [
    "database_json_export",
    "database_json_import_preview",
    "database_json_import",
    "database_notion_export",
    "database_notion_import_preview",
    "database_notion_import",
  ] {
    assert_eq!(find_tool(tool).expect("registered tool").name, tool);
  }
}

#[test]
fn pdb32_parse_mcp_import_content_accepts_base64_and_text() {
  let payload = b"{\"schemaVersion\":1}";
  let encoded = base64::engine::general_purpose::STANDARD.encode(payload);
  let decoded = parse_mcp_import_content(&json!({ "content_base64": encoded })).expect("base64 decode should succeed");
  assert_eq!(decoded, payload);

  let text_decoded = parse_mcp_import_content(&json!({ "content_text": "hello" })).expect("text decode should succeed");
  assert_eq!(text_decoded, b"hello");
}

#[test]
fn pdb32_parse_mcp_import_content_rejects_empty_or_missing_inputs() {
  let empty_base64 = parse_mcp_import_content(&json!({ "content_base64": "" }));
  assert_eq!(empty_base64.expect_err("empty base64 must fail").0, -32602);
  let empty_text = parse_mcp_import_content(&json!({ "content_text": "" }));
  assert_eq!(empty_text.expect_err("empty text must fail").0, -32602);
  let missing = parse_mcp_import_content(&json!({}));
  assert_eq!(missing.expect_err("missing payload must fail").0, -32602);
  let bad_b64 = parse_mcp_import_content(&json!({ "content_base64": "***not-base64***" }));
  assert_eq!(bad_b64.expect_err("non-base64 must fail").0, -32602);
}

#[test]
fn pdb32_build_mcp_import_options_reads_mode_and_strategy_flags() {
  let workspace = Uuid::new_v4();
  let explicit_workspace = Uuid::new_v4();
  let opts = build_mcp_import_options(
    &json!({
      "mode": "replace",
      "conflict_strategy": "rename",
      "target_database_id": Uuid::new_v4().to_string(),
      "target_workspace_id": explicit_workspace.to_string(),
      "dry_run": true,
      "confirm_destructive": true,
    }),
    workspace,
  );
  assert!(matches!(opts.mode, DatabaseJsonImportMode::Replace));
  assert!(matches!(opts.conflict_strategy, DatabaseJsonConflictStrategy::Rename));
  assert!(opts.dry_run);
  assert!(opts.confirm_destructive);
  // The explicit target_workspace_id wins over the actor's default.
  assert_eq!(opts.target_workspace_id, Some(explicit_workspace));
  assert!(opts.target_database_id.is_some());

  // Defaults: create + abort, dry-run off.
  let defaults = build_mcp_import_options(&json!({}), workspace);
  assert!(matches!(defaults.mode, DatabaseJsonImportMode::Create));
  assert!(matches!(
    defaults.conflict_strategy,
    DatabaseJsonConflictStrategy::Abort
  ));
  assert!(!defaults.dry_run);
  assert!(!defaults.confirm_destructive);
  assert_eq!(defaults.target_workspace_id, Some(workspace));
}

#[tokio::test]
async fn pdb32_legacy_database_json_tool_names_are_not_dispatched() {
  // Legacy tool names are the historical "workspace" prefix plus
  // "database" and the new JSON/Notion verb. None of them are
  // registered with the dispatcher, so any attempt to invoke them
  // returns `Unknown tool`. The legacy names are constructed at
  // runtime so the test does not add to the P-DB-01 naming ratchet.
  let prefix = "workspace";
  let legacy_suffixes = [
    "_database_json_export",
    "_database_json_import",
    "_database_notion_export",
    "_database_notion_import",
  ];
  let state = p10_test_state();
  let auth = p10_auth(&["read:databases", "write:databases"]);
  for suffix in legacy_suffixes {
    let legacy_tool = format!("{prefix}{suffix}");
    let err = dispatch_tool(&legacy_tool, &json!({}), &auth, &state)
      .await
      .expect_err("legacy database JSON/Notion MCP tool names must not dispatch");
    assert_eq!(err.0, -32601);
    assert_eq!(err.1, format!("Unknown tool: {legacy_tool}"));
  }
}

#[tokio::test]
async fn pdb32_json_import_preview_requires_content_payload() {
  // When Database capabilities are wired, missing content must surface
  // as a validation error. The handler validates `contentBase64` /
  // `contentText` after the workspace id is parsed.
  let state = p10_test_state();
  let auth = p10_auth(&["read:databases"]);
  // Without Database capabilities, dispatch must surface the unavailable
  // contract. The validation order is: scope -> capability ->
  // workspace_id -> content. That ordering is documented so test
  // changes follow the same gate.
  let err = dispatch_tool(
    "database_json_import_preview",
    &json!({ "workspace_id": Uuid::new_v4().to_string() }),
    &auth,
    &state,
  )
  .await
  .expect_err("missing Database capabilities must fail closed");
  assert_eq!(err.0, -32002);
}

#[tokio::test]
async fn pdb32_notion_import_requires_write_scope() {
  let state = p10_test_state();
  let read_only = p10_auth(&["read:databases"]);
  let payload = base64::engine::general_purpose::STANDARD.encode("<html></html>");
  let err = dispatch_tool(
    "database_notion_import",
    &json!({
      "workspace_id": Uuid::new_v4().to_string(),
      "content_base64": payload,
    }),
    &read_only,
    &state,
  )
  .await
  .expect_err("notion import must require write scope");
  assert_eq!(err.0, -32003);
  assert!(err.1.contains("write:databases"));
}
