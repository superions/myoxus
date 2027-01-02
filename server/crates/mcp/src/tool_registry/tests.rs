// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit and source-parity tests for the MCP tool registry.

use std::collections::BTreeSet;

use super::*;
use uuid::Uuid;

fn auth(scopes: &[&str]) -> McpAuthContext {
  McpAuthContext {
    user_id: Uuid::new_v4(),
    scopes: scopes.iter().map(|scope| (*scope).to_string()).collect(),
    key_id: Uuid::new_v4(),
  }
}

#[test]
fn registry_has_one_complete_entry_for_every_existing_tool() {
  let names = tools().iter().map(|tool| tool.name.as_str()).collect::<BTreeSet<_>>();
  assert_eq!(names.len(), tools().len());
  fn precise(schema: &Value) -> bool {
    if let Some(variants) = schema["oneOf"].as_array() {
      return !variants.is_empty() && variants.iter().all(precise);
    }
    schema["type"] == "object"
      && schema["properties"]
        .as_object()
        .is_some_and(|properties| !properties.is_empty())
      && schema["required"].as_array().is_some_and(|fields| !fields.is_empty())
  }
  for tool in tools() {
    assert!(
      precise(&tool.output_schema),
      "{} has a generic output fallback",
      tool.name
    );
    assert!(!tool.title.is_empty(), "{} lacks title", tool.name);
    assert!(!tool.description.is_empty(), "{} lacks description", tool.name);
    assert_eq!(tool.input_schema["type"], "object", "{} input schema", tool.name);
    assert_eq!(tool.output_schema["type"], "object", "{} output schema", tool.name);
    assert!(!tool.required_scope.is_empty(), "{} lacks scope", tool.name);
    assert!(!tool.target_type.is_empty(), "{} lacks target", tool.name);
  }
}

#[test]
fn document_template_discovery_separates_builtin_diagnostics_from_document_reads() {
  let builtin_list = find_tool("template_list_for_workspace").expect("builtin list diagnostic");
  let builtin_reconcile = find_tool("template_request_reconcile").expect("builtin reconcile diagnostic");
  let builtin_copy = format!("{} {}", builtin_list.description, builtin_reconcile.description).to_ascii_lowercase();
  for truth in ["read-only", "builtin", "diagnostic"] {
    assert!(builtin_copy.contains(truth), "builtin discovery must say {truth}");
  }
  assert!(
    builtin_reconcile
      .description
      .contains("never marks, enqueues or rebuilds")
  );
  assert!(
    builtin_list
      .description
      .contains("does not list user document templates")
  );

  for name in ["document_template_list", "document_template_get"] {
    let tool = find_tool(name).expect("document template read tool");
    assert_eq!(tool.required_scope, "read:docs");
    assert_eq!(tool.access, ToolAccess::Read);
    assert!(tool.required_services.contains(&ToolService::DocumentTemplates));
    assert_eq!(tool.annotations.read_only_hint, Some(true));
    assert_eq!(tool.annotations.destructive_hint, Some(false));
    assert_eq!(tool.output_schema["additionalProperties"], false);
    let serialized = tool.output_schema.to_string();
    for forbidden in ["body", "docId", "internalId", "templateState"] {
      assert!(!serialized.contains(forbidden), "{name} leaks {forbidden}");
    }
  }
  let list = find_tool("document_template_list").unwrap();
  assert_eq!(list.input_schema["properties"]["limit"]["default"], 50);
  assert_eq!(list.input_schema["properties"]["limit"]["maximum"], 200);
  let get = find_tool("document_template_get").unwrap();
  assert!(get.input_schema["properties"].get("external_id").is_some());
  assert!(get.input_schema["properties"].get("doc_id").is_none());
  for name in [
    "document_template_create",
    "document_template_instantiate",
    "document_template_mark",
    "document_template_unmark",
  ] {
    let tool = find_tool(name).expect("document template write tool");
    assert_eq!(tool.required_scope, "write:docs");
    assert_eq!(tool.access, ToolAccess::Write);
    assert!(tool.required_services.contains(&ToolService::DocumentTemplates));
    assert!(tool.required_services.contains(&ToolService::Idempotency));
    assert_eq!(tool.annotations.idempotent_hint, Some(true));
    assert!(!tool.output_schema.to_string().contains("templateState"));
  }
}

#[test]
fn folder_discovery_is_product_facing_and_keeps_its_wire_contract() {
  let cases = [
    (
      "folder_tree",
      "read:docs",
      ToolAccess::Read,
      false,
      true,
      &["max_depth", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_list",
      "read:docs",
      ToolAccess::Read,
      false,
      true,
      &["parent_id", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_create",
      "write:docs",
      ToolAccess::Write,
      false,
      false,
      &["idempotency_key", "index", "name", "parent_id", "workspace_id"][..],
      &["name", "workspace_id"][..],
    ),
    (
      "folder_update",
      "write:docs",
      ToolAccess::Write,
      true,
      false,
      &[
        "folder_id",
        "idempotency_key",
        "index",
        "name",
        "parent_id",
        "workspace_id",
      ][..],
      &["folder_id", "workspace_id"][..],
    ),
    (
      "folder_delete",
      "write:docs",
      ToolAccess::Write,
      true,
      false,
      &["folder_id", "idempotency_key", "workspace_id"][..],
      &["folder_id", "workspace_id"][..],
    ),
    (
      "folder_overview_get",
      "read:docs",
      ToolAccess::Read,
      false,
      true,
      &["folder_id", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_overview_create",
      "write:docs",
      ToolAccess::Write,
      false,
      false,
      &["folder_id", "idempotency_key", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_overview_delete",
      "write:docs",
      ToolAccess::Write,
      true,
      false,
      &["folder_id", "idempotency_key", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_entry_list",
      "read:docs",
      ToolAccess::Read,
      false,
      true,
      &["parent_id", "target_type", "workspace_id"][..],
      &["workspace_id"][..],
    ),
    (
      "folder_entry_create",
      "write:docs",
      ToolAccess::Write,
      false,
      false,
      &[
        "idempotency_key",
        "index",
        "parent_id",
        "target_id",
        "target_type",
        "target_workspace_id",
        "workspace_id",
      ][..],
      &["parent_id", "target_id", "target_type", "workspace_id"][..],
    ),
    (
      "folder_entry_update",
      "write:docs",
      ToolAccess::Write,
      true,
      false,
      &[
        "entry_id",
        "idempotency_key",
        "index",
        "parent_id",
        "target_id",
        "target_type",
        "target_workspace_id",
        "workspace_id",
      ][..],
      &["entry_id", "workspace_id"][..],
    ),
    (
      "folder_entry_delete",
      "write:docs",
      ToolAccess::Write,
      true,
      false,
      &["entry_id", "idempotency_key", "workspace_id"][..],
      &["entry_id", "workspace_id"][..],
    ),
    (
      "document_import",
      "write:docs",
      ToolAccess::Write,
      false,
      true,
      &[
        "content_markdown",
        "folder_id",
        "folder_path",
        "fragment",
        "idempotency_key",
        "strict_loss",
        "title",
        "workspace_id",
      ][..],
      &["idempotency_key", "title", "workspace_id"][..],
    ),
    (
      "folder_path_ensure",
      "write:docs",
      ToolAccess::Write,
      false,
      true,
      &["idempotency_key", "path", "workspace_id"][..],
      &["idempotency_key", "path", "workspace_id"][..],
    ),
    (
      "folder_entry_place",
      "write:docs",
      ToolAccess::Write,
      true,
      true,
      &[
        "external_id",
        "folder_id",
        "folder_path",
        "idempotency_key",
        "workspace_id",
      ][..],
      &["external_id", "idempotency_key", "workspace_id"][..],
    ),
  ];

  for (name, scope, access, destructive, idempotent, properties, required) in cases {
    let tool = find_tool(name).expect("folder tool remains registered");
    let public_copy = format!("{} {}", tool.title, tool.description).to_ascii_lowercase();
    assert!(!public_copy.contains("organizer"), "{name} exposes the internal owner");
    assert!(
      !public_copy.contains("system doc"),
      "{name} exposes the persistence detail"
    );
    assert_eq!(tool.required_scope, scope, "{name} scope changed");
    assert_eq!(tool.access, access, "{name} access changed");
    assert_eq!(
      tool.annotations.read_only_hint,
      Some(access == ToolAccess::Read),
      "{name}"
    );
    assert_eq!(tool.annotations.destructive_hint, Some(destructive), "{name}");
    assert_eq!(tool.annotations.idempotent_hint, Some(idempotent), "{name}");
    assert_eq!(tool.annotations.open_world_hint, Some(false), "{name}");

    let actual_properties = tool.input_schema["properties"]
      .as_object()
      .expect("folder tool properties")
      .keys()
      .map(String::as_str)
      .collect::<BTreeSet<_>>();
    assert_eq!(
      actual_properties,
      properties.iter().copied().collect::<BTreeSet<_>>(),
      "{name} properties"
    );
    let actual_required = tool.input_schema["required"]
      .as_array()
      .expect("folder tool required fields")
      .iter()
      .map(|field| field.as_str().expect("required field name"))
      .collect::<BTreeSet<_>>();
    assert_eq!(
      actual_required,
      required.iter().copied().collect::<BTreeSet<_>>(),
      "{name} required fields"
    );
  }
}

#[test]
fn registry_and_sdk_routes_have_identical_names() {
  let registry = tools().iter().map(|tool| tool.name.as_str()).collect::<BTreeSet<_>>();
  let registered = crate::tools::tool_router().list_all();
  let dispatch = registered
    .iter()
    .map(|tool| tool.name.as_ref())
    .collect::<BTreeSet<_>>();
  assert_eq!(registry, dispatch);
  assert_eq!(dispatch.len(), registered.len());
}

#[test]
fn document_tools_expose_only_explicit_external_keys_without_parent_selectors() {
  let core = [
    "read_doc",
    "update_doc",
    "doc_patch",
    "delete_page",
    "restore_page",
    "doc_version_list",
    "doc_version_create",
    "doc_metadata_get",
    "doc_metadata_validate",
    "doc_metadata_transition",
    "doc_metadata_update",
  ];
  for name in core {
    let tool = find_tool(name).expect("document tool");
    let properties = &tool.input_schema["properties"];
    assert!(properties.get("external_id").is_some(), "{name} lacks external_id");
    assert!(
      properties["external_id"].get("format").is_none(),
      "{name} treats the external key as UUID"
    );
    for retired in ["doc_id", "doc_ids", "current_doc_id", "source_doc_id"] {
      assert!(properties.get(retired).is_none(), "{name} retains {retired}");
    }
    let output = serde_json::to_string(&tool.output_schema).unwrap();
    assert!(!output.contains("\"docId\""), "{name} output schema leaks docId");
    assert!(!output.contains("\"doc_id\""), "{name} output schema leaks doc_id");
  }

  for name in ["list_pages", "create_page"] {
    let properties = &find_tool(name).expect("page tool").input_schema["properties"];
    assert!(
      properties.get("parent_id").is_none(),
      "{name} retains document parent_id"
    );
    assert!(
      properties.get("parent_external_id").is_none(),
      "{name} invents a document parent_external_id"
    );
  }

  let graph = &find_tool("document_graph_read").unwrap().input_schema["properties"];
  assert!(graph.get("external_id").is_some());
  assert!(graph.get("doc_id").is_none());
  let template = &find_tool("template_suggestions").unwrap().input_schema["properties"];
  assert!(template.get("current_external_id").is_some());
  assert!(template.get("current_doc_id").is_none());
  for name in ["calendar_event_create", "calendar_event_update"] {
    let properties = &find_tool(name).unwrap().input_schema["properties"];
    assert!(properties.get("source_external_id").is_some());
    assert!(properties.get("source_doc_id").is_none());
    assert!(properties["source_external_id"].get("format").is_none());
  }

  for source in [
    include_str!("../tools.rs"),
    include_str!("../tools/document.rs"),
    include_str!("../tools/calendar.rs"),
  ] {
    for field in [
      "external_id",
      "external_ids",
      "current_external_id",
      "source_external_id",
    ] {
      assert!(
        !source.contains(&format!("parse_uuid(params, \"{field}\")")),
        "explicit external field {field} is parsed as UUID"
      );
    }
  }

  let lifecycle = include_str!("../../../application/src/doc/lifecycle.rs");
  let traits = include_str!("../../../application/src/doc/traits.rs");
  let create_command = traits
    .split("Create {")
    .nth(1)
    .and_then(|tail| tail.split("Rename {").next())
    .expect("PageLifecycleCommand::Create source");
  let persistence = include_str!("../../../infrastructure/src/doc/mod.rs");
  assert!(!lifecycle.contains("create_with_parent"));
  assert!(!lifecycle.contains("create_page_lifecycle_with_parent"));
  assert!(!create_command.contains("parent_id"));
  assert!(!persistence.contains("jsonb_build_object('parentId'"));
}

#[test]
fn projection_recovery_tools_are_bounded_external_key_scoped_and_guarded() {
  let scan = find_tool("page_projection_scan").expect("scan tool");
  assert_eq!(scan.required_scope, "read:docs");
  assert_eq!(scan.annotations.read_only_hint, Some(true));
  assert_eq!(scan.annotations.destructive_hint, Some(false));
  assert!(scan.audit_event.is_none());
  assert_eq!(scan.input_schema["properties"]["limit"]["maximum"], 200);
  assert_eq!(
    scan.output_schema["properties"]["items"]["items"]["properties"]["externalDocId"]["type"],
    json!(["string", "null"]),
  );

  let inspect = find_tool("page_projection_inspect").expect("inspect tool");
  assert_eq!(inspect.required_scope, "read:docs");
  assert_eq!(inspect.annotations.read_only_hint, Some(true));
  assert!(
    inspect.input_schema["properties"]["external_doc_id"]
      .get("format")
      .is_none()
  );
  assert_eq!(inspect.output_schema["properties"]["externalDocId"]["type"], "string",);

  let repair = find_tool("page_projection_repair").expect("repair tool");
  assert_eq!(repair.required_scope, "write:docs");
  assert_eq!(repair.annotations.destructive_hint, Some(true));
  assert_eq!(repair.annotations.idempotent_hint, Some(true));
  assert_eq!(repair.input_schema["required"].as_array().map(Vec::len), Some(4));
  assert!(
    repair.input_schema["properties"]["external_doc_id"]
      .get("format")
      .is_none()
  );
  assert!(repair.input_schema["properties"].get("doc_ids").is_none());
  assert_eq!(repair.input_schema["properties"]["mode"]["default"], "dry_run");
  assert!(repair.required_services.contains(&ToolService::Idempotency));
  assert!(find_tool("page_lifecycle_audit").is_none());
  assert!(find_tool("page_lifecycle_repair").is_none());
}

#[test]
fn every_write_tool_declares_exactly_one_compatible_idempotency_contract() {
  let required = [
    "comment_create",
    "comment_update",
    "comment_set_resolved",
    "comment_delete",
    "comment_thread_mark_read",
    "comment_threads_mark_all_read",
    "user_create",
    "user_update",
    "user_suspend",
    "user_enable",
    "user_reset_link",
    "user_set_admin",
    "user_delete",
    "pdf_export_create",
    "doc_version_restore",
    "update_doc",
    "doc_patch",
    "page_projection_repair",
    "document_import",
    "document_image_insert",
    "document_reference_insert",
    "document_template_create",
    "document_template_instantiate",
    "document_template_mark",
    "document_template_unmark",
    "folder_path_ensure",
    "folder_entry_place",
    "database_create",
    "database_update",
    "database_trash",
    "database_restore",
    "database_delete_permanently",
    "database_view_create",
    "database_view_update",
    "database_view_delete",
    "database_view_reorder",
    "database_field_create",
    "database_field_update",
    "database_field_delete",
    "database_field_reorder",
    "database_row_create",
    "database_cell_update",
    "database_row_update",
    "database_row_delete",
    "database_row_restore",
    "database_row_from_template",
    "automation_run_retry",
    "automation_run_stop",
    "calendar_event_create",
    "calendar_event_update",
    "calendar_event_delete",
    "organization_unit_member_add",
    "organization_unit_member_set_role",
    "organization_unit_member_remove",
    "organization_unit_create",
    "organization_unit_update",
    "organization_unit_move",
    "organization_unit_set_status",
    "organization_unit_delete_permanent",
    "workspace_tag_create",
    "workspace_tag_rename",
    "workspace_tag_recolor",
    "workspace_tag_description_update",
    "workspace_tag_archive",
    "workspace_tag_restore",
    "workspace_tag_delete_permanently",
    "document_tags_set",
    "workspace_create",
    "workspace_owner_transfer",
    "workspace_management_unit_set",
    "workspace_member_invite",
    "workspace_invite_link_create",
    "workspace_invite_link_revoke",
    "workspace_member_add",
    "workspace_member_set_role",
    "workspace_member_remove",
    "workspace_delete",
    "workspace_restore",
    "workspace_update",
    "doc_publication_set",
    "presentation_create",
    "presentation_patch",
    "presentation_import_pptx",
    "text_doc_create",
    "text_doc_edit",
    "workbook_create",
    "workbook_edit",
    "workbook_import",
    "workbook_duplicate",
    "workbook_calc_table_insert",
    "doc_custom_properties_update",
    "doc_review_planning_configure",
    "okf_bundle_import",
    "okf_verification_record",
    "doc_access_update",
    "doc_version_update",
    "doc_version_delete",
    "doc_history_capture",
    "doc_delete_permanently",
    "attachment_page_create",
    "document_import_office",
    "pdf_export_cancel",
    "database_rows_bulk_update",
    "database_rows_bulk_delete",
    "database_rows_bulk_restore",
    "database_row_reorder",
    "database_row_content_doc_manage",
    "database_csv_import",
    "database_create_from_template",
    "database_row_template_create",
    "database_row_template_update",
    "database_row_template_delete",
    "workspace_task_create_from_source",
    "workspace_task_move",
    "project_create",
    "task_recurrence_configure",
    "task_recurrence_control",
    "database_row_reminder_set",
    "database_row_reminder_delete",
    "database_assistant_execute",
    "calendar_event_rsvp_update",
    "calendar_recurrence_control",
    "calendar_event_tag_manage",
    "calendar_ics_import",
    "automation_create",
    "automation_disable",
    "workspace_content_op_execute",
    "workspace_content_op_undo",
    "git_sync_trigger",
    "git_sync_conflict_resolve",
    "notification_mark_read",
    "notification_mark_all_read",
    "document_branding_update",
    "pdf_export_settings_update",
    "transcription_submit",
  ]
  .into_iter()
  .collect::<BTreeSet<_>>();
  let optional = OPTIONAL_IDEMPOTENCY_TOOLS.iter().copied().collect::<BTreeSet<_>>();
  let natural = NATURALLY_IDEMPOTENT_WRITE_TOOLS
    .iter()
    .copied()
    .collect::<BTreeSet<_>>();
  let writes = tools()
    .iter()
    .filter(|tool| tool.access == ToolAccess::Write)
    .map(|tool| tool.name.as_str())
    .collect::<BTreeSet<_>>();
  assert_eq!(
    writes,
    optional
      .union(&required)
      .copied()
      .chain(natural.iter().copied())
      .collect::<BTreeSet<_>>()
  );

  for name in optional {
    let tool = find_tool(name).expect("optional idempotency tool");
    assert!(
      tool.input_schema["properties"].get("idempotency_key").is_some(),
      "{name}"
    );
    assert!(
      !tool.input_schema["required"]
        .as_array()
        .is_some_and(|required| required.iter().any(|field| field == "idempotency_key")),
      "{name} must keep keyless compatibility"
    );
    assert_eq!(
      tool.annotations.idempotent_hint,
      Some(false),
      "{name} is not statically idempotent"
    );
    assert!(!tool.required_services.contains(&ToolService::Idempotency), "{name}");
  }
  for name in required {
    let tool = find_tool(name).expect("required idempotency tool");
    assert!(
      tool.input_schema["required"]
        .as_array()
        .is_some_and(|required| required.iter().any(|field| field == "idempotency_key")),
      "{name} must require the key"
    );
    assert_eq!(tool.annotations.idempotent_hint, Some(true), "{name}");
    assert!(tool.required_services.contains(&ToolService::Idempotency), "{name}");
  }
  for name in natural {
    let tool = find_tool(name).expect("naturally idempotent write tool");
    assert!(
      tool.input_schema["properties"].get("idempotency_key").is_none(),
      "{name}"
    );
    assert_eq!(tool.annotations.idempotent_hint, Some(true), "{name}");
    assert!(!tool.required_services.contains(&ToolService::Idempotency), "{name}");
  }
}

#[test]
fn import_schemas_require_one_real_content_transport_field() {
  for name in [
    "database_json_import_preview",
    "database_json_import",
    "database_notion_import_preview",
    "database_notion_import",
  ] {
    let schema = &find_tool(name).expect("registered import tool").input_schema;
    assert!(!schema["required"].as_array().unwrap().contains(&json!("content")));
    let alternatives = schema["anyOf"].as_array().expect("content transport alternatives");
    assert_eq!(alternatives.len(), 2);
    assert!(
      alternatives
        .iter()
        .any(|entry| entry["required"] == json!(["content_base64"]))
    );
    assert!(
      alternatives
        .iter()
        .any(|entry| entry["required"] == json!(["content_text"]))
    );
  }
}

#[test]
fn document_mutation_schemas_describe_the_actual_semantic_fragment_contract() {
  for name in ["create_page", "document_import", "update_doc", "doc_patch"] {
    let tool = find_tool(name).expect("document mutation tool");
    assert_eq!(tool.input_schema["properties"]["strict_loss"]["type"], "boolean");
    assert_eq!(tool.input_schema["properties"]["strict_loss"]["default"], false);
    assert_eq!(
      tool.output_schema["properties"]["normalizationDiagnostics"]["maxItems"],
      100
    );
    assert_eq!(
      tool.output_schema["properties"]["normalizationDiagnosticCount"]["minimum"],
      0
    );
    let fragment = &tool.input_schema["$defs"]["documentFragment"];
    assert_eq!(
      fragment["properties"]["schemaVersion"]["const"],
      "myoxus.document-fragment.v1"
    );
    assert!(
      fragment["required"]
        .as_array()
        .unwrap()
        .contains(&json!("schemaVersion"))
    );
    let variants = fragment["$defs"]["documentBlock"]["oneOf"]
      .as_array()
      .expect("typed document block variants");
    for kind in ["callout", "footnote_definition", "citation_definition", "annotation"] {
      assert!(
        variants
          .iter()
          .any(|variant| variant["properties"]["kind"]["const"] == kind)
      );
    }
    let paragraph = variants
      .iter()
      .find(|variant| variant["properties"]["kind"]["const"] == "paragraph")
      .unwrap();
    assert_eq!(
      paragraph["properties"]["spans"]["items"]["properties"]["footnote"]["oneOf"]
        .as_array()
        .map(Vec::len),
      Some(2)
    );
    assert!(
      variants
        .iter()
        .any(|variant| variant["properties"]["kind"]["const"] == "table")
    );
    assert!(
      variants
        .iter()
        .any(|variant| variant["properties"]["kind"]["const"] == "image")
    );
    assert_ne!(
      tool.output_schema,
      json!({"type": "object", "description": "Structured JSON payload returned by the tool."})
    );
  }
  let import = find_tool("document_import").expect("document import tool");
  assert_eq!(import.input_schema["additionalProperties"], false);
  assert_eq!(import.input_schema["allOf"].as_array().map(Vec::len), Some(2));
  assert!(
    import.input_schema["required"]
      .as_array()
      .is_some_and(|required| required.contains(&json!("idempotency_key")))
  );
  assert_eq!(import.output_schema["additionalProperties"], false);
  assert_eq!(
    import.output_schema["properties"]["markdownDiagnosticCount"],
    json!({"type":"integer","minimum":0})
  );
  let title_patch = find_tool("doc_patch").expect("title patch tool");
  assert!(
    title_patch.input_schema["properties"]["operation"]["enum"]
      .as_array()
      .is_some_and(|operations| operations.contains(&json!("update_title")))
  );
  assert!(
    title_patch.input_schema["oneOf"]
      .as_array()
      .is_some_and(|variants| { variants.iter().any(|variant| variant["required"] == json!(["title"])) })
  );
  for operation in [
    "delete_block",
    "move_block",
    "edit_text",
    "format_text",
    "edit_table_cell",
    "merge_table_cells",
    "unmerge_table_cells",
    "update_block_properties",
    "update_citation",
  ] {
    assert!(
      title_patch.input_schema["properties"]["operation"]["enum"]
        .as_array()
        .is_some_and(|operations| operations.contains(&json!(operation)))
    );
  }
  assert_eq!(
    title_patch.input_schema["properties"]["expected_revision"]["minimum"],
    0
  );
  for name in ["create_page", "delete_page", "restore_page"] {
    assert_ne!(
      find_tool(name).expect("lifecycle tool").output_schema,
      json!({"type": "object", "description": "Structured JSON payload returned by the tool."})
    );
  }
}

#[test]
fn read_doc_schema_describes_structured_and_export_envelopes_exactly() {
  let schema = &find_tool("read_doc").expect("read_doc tool").output_schema;
  let envelopes = schema["oneOf"].as_array().expect("read_doc envelope variants");
  assert_eq!(envelopes.len(), 2);
  assert_eq!(
    envelopes[0]["properties"]["schemaVersion"]["const"],
    "myoxus.document-projection.v1"
  );
  assert!(
    envelopes[0]["properties"]["document"]["required"]
      .as_array()
      .unwrap()
      .contains(&json!("blocks"))
  );
  assert_projected_native_blocks_match_schema(schema);
  // A native table may retain either empty axis; individual IDs stay nonempty and unique.
  let axes =
    &envelopes[0]["properties"]["document"]["properties"]["tableIdentities"]["additionalProperties"]["properties"];
  for name in ["rowIds", "columnIds"] {
    let ids = &axes[name];
    assert!(projection_schema_accepts(schema, ids, &json!(["coordinate-id"])));
    assert!(projection_schema_accepts(schema, ids, &json!([])));
    assert!(!projection_schema_accepts(schema, ids, &json!([""])));
    assert!(!projection_schema_accepts(schema, ids, &json!(["same-id", "same-id"])));
  }
  let integer = json!({"type":"integer","minimum":0});
  for value in [json!(0), json!(1), json!(1.0)] {
    assert!(projection_schema_accepts(&integer, &integer, &value));
  }
  for value in [json!(-1), json!(-1.0), json!(1.5), json!("1")] {
    assert!(!projection_schema_accepts(&integer, &integer, &value));
  }

  assert_eq!(
    schema["$defs"]["documentAsset"]["properties"]["blobRead"]["$ref"],
    "#/$defs/blobRead"
  );
  assert_eq!(schema["$defs"]["blobRead"]["properties"]["tool"]["const"], "blob_read");
  assert_eq!(
    envelopes[1]["properties"]["format"]["enum"],
    json!(["html", "markdown", "plain_text", "raw_yjs"])
  );
}

use crate::output_schema_test_support::projection_schema_accepts;

fn assert_projected_native_blocks_match_schema(schema: &Value) {
  use myoxus_application::doc::{
    DocLoadService, DocumentContentProjectionService, DocumentProjectionRequest, DocumentRepresentation, PanicDocStore,
  };
  use std::sync::Arc;
  use yrs::updates::decoder::Decode;
  use yrs::{Array, Map, ReadTxn, Transact};
  let doc = yrs::Doc::new();
  let payload = myoxus_application::markdown::prepare_markdown_import(
    "Schema fixture",
    include_str!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../../build/fixtures/seed-documents/complex/03-operations-runbook-fixture.md"
    )),
  )
  .unwrap()
  .yjs_binary;
  doc
    .transact_mut()
    .apply_update(yrs::Update::decode_v1(&payload).unwrap())
    .unwrap();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    let note = blocks
      .iter(&txn)
      .find_map(|(_, block)| {
        let yrs::Out::YMap(block) = block else {
          return None;
        };
        (block
          .get(&txn, "sys:flavour")
          .is_some_and(|value| value.to_string(&txn) == "myoxus:note"))
        .then_some(block)
      })
      .expect("native note");
    let Some(yrs::Out::YArray(children)) = note.get(&txn, "sys:children") else {
      panic!("note children");
    };
    let ids: Vec<_> = children.iter(&txn).map(|value| value.to_string(&txn)).collect();
    let callout = blocks.insert(&mut txn, "callout", yrs::MapPrelim::default());
    callout.insert(&mut txn, "sys:id", "callout");
    callout.insert(&mut txn, "sys:flavour", "myoxus:callout");
    callout.insert(&mut txn, "prop:text", yrs::TextPrelim::new("Callout"));
    callout.insert(&mut txn, "prop:appearance", "accent");
    let nested = callout.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    for id in &ids {
      nested.push_back(&mut txn, id.as_str());
    }
    children.remove_range(&mut txn, 0, ids.len() as u32);
    children.push_back(&mut txn, "callout");
  }
  let payload = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
  let service = DocumentContentProjectionService::new(
    Arc::new(DocLoadService::new(Arc::new(PanicDocStore))),
    Arc::<[u8]>::from(b"schema-fixture".as_slice()),
  )
  .with_html_catalog(Some(html_catalog_fixture()));
  for representation in [
    DocumentRepresentation::Structured,
    DocumentRepresentation::Html,
    DocumentRepresentation::Markdown,
    DocumentRepresentation::PlainText,
    DocumentRepresentation::RawYjs,
  ] {
    let projected = service
      .project_payload(
        DocumentProjectionRequest {
          workspace_id: Uuid::new_v4(),
          doc_id: Uuid::new_v4(),
          fallback_title: "Schema fixture".to_string(),
          metadata_badges: Vec::new(),
          representation,
          cursor: None,
          limit: Some(200),
          theme_css_url: "/api/branding/theme.css".to_string(),
          selector: None,
          neighbor_context: 0,
        },
        &payload,
        42,
      )
      .unwrap();
    let mut projected = serde_json::to_value(projected).unwrap();
    assert_eq!(projected["revision"], 42);
    if let Some(document) = projected.get_mut("document").and_then(Value::as_object_mut) {
      document.remove("docId");
      document.insert("externalId".to_string(), json!("external-fixture"));
      assert_eq!(document["blocks"][0]["kind"], "callout");
      assert!(!document["blocks"][0]["children"].as_array().unwrap().is_empty());
    }
    assert!(
      projection_schema_accepts(schema, schema, &projected),
      "real projection violates advertised schema: {projected}"
    );
    if representation == DocumentRepresentation::Structured {
      let mut invalid = projected.clone();
      invalid["document"]["blocks"][0]["children"][0]["blockId"] = json!(42);
      assert!(
        !projection_schema_accepts(schema, schema, &invalid),
        "nested schema must actually be enforced"
      );
    }
  }
}

fn html_catalog_fixture() -> std::sync::Arc<myoxus_public_render::HtmlRenderer> {
  static CAPTURED: std::sync::OnceLock<std::sync::Arc<myoxus_public_render::HtmlRenderer>> = std::sync::OnceLock::new();
  CAPTURED
    .get_or_init(|| {
      let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/html");
      let files = myoxus_public_render::HTML_CATALOG_FILES
        .iter()
        .map(|name| (name.to_string(), std::fs::read(root.join(name)).unwrap()))
        .collect();
      std::sync::Arc::new(myoxus_public_render::HtmlRenderer::from_files(files).unwrap())
    })
    .clone()
}
#[test]
fn selected_read_output_schema_accepts_real_identity_and_completeness_envelopes() {
  use myoxus_application::doc::{DocumentProjectionRequest, DocumentRepresentation, DocumentSelector};
  let schema = &find_tool("read_doc").unwrap().output_schema;
  let service = myoxus_application::doc::DocumentContentProjectionService::new(
    std::sync::Arc::new(myoxus_application::doc::DocLoadService::new(std::sync::Arc::new(
      myoxus_application::doc::PanicDocStore,
    ))),
    std::sync::Arc::<[u8]>::from(b"selected-schema-fixture".as_slice()),
  );
  let payload = myoxus_application::markdown::markdown_to_yjs(
    "Selectors",
    "## Heading\n\nBody[^note]\n\n[^note]: Definition\n\n> [!note] Native title\n> Native body",
  )
  .unwrap();
  let workspace_id = Uuid::new_v4();
  let doc_id = Uuid::new_v4();
  let request = |selector| DocumentProjectionRequest {
    workspace_id,
    doc_id,
    fallback_title: "Selectors".into(),
    metadata_badges: Vec::new(),
    representation: DocumentRepresentation::Structured,
    cursor: None,
    limit: Some(1),
    theme_css_url: "/api/branding/theme.css".into(),
    selector,
    neighbor_context: 0,
  };
  let mut whole_request = request(None);
  whole_request.limit = Some(200);
  let mut first = serde_json::to_value(service.project_payload(whole_request, &payload, 42).unwrap()).unwrap();
  first["document"].as_object_mut().unwrap().remove("docId");
  first["document"]["externalId"] = json!("selectors");
  assert!(
    projection_schema_accepts(schema, schema, &first),
    "native footnote/callout schema: {first}"
  );
  let definition = first["document"]["blocks"]
    .as_array()
    .unwrap()
    .iter()
    .find(|block| block["kind"] == "footnote_definition")
    .expect("native footnote definition")["blockId"]
    .as_str()
    .unwrap()
    .to_string();
  let id = first["document"]["blocks"][0]["blockId"].as_str().unwrap().to_string();
  for selector in [
    DocumentSelector::Outline,
    DocumentSelector::Section(id.clone()),
    DocumentSelector::Block(id.clone()),
    DocumentSelector::Block(definition),
  ] {
    let projected = service.project_payload(request(Some(selector)), &payload, 42).unwrap();
    let mut value = serde_json::to_value(projected).unwrap();
    value["document"].as_object_mut().unwrap().remove("docId");
    value["document"]["externalId"] = json!("selectors");
    assert!(projection_schema_accepts(schema, schema, &value), "{value}");
    value["selection"]["identities"][0]["context"] = json!("false");
    assert!(!projection_schema_accepts(schema, schema, &value));
  }
}

#[test]
fn list_filters_scope_and_optional_services_then_paginates_without_loss() {
  let full_auth = auth(&[
    "read:workspaces",
    "write:workspaces",
    "read:docs",
    "write:docs",
    "read:databases",
    "write:databases",
    "read:document_graph",
    "read:templates",
    "read:automations",
    "write:automations",
    "read:calendar",
    "write:calendar",
    "read:organization",
    "write:organization",
    "read:users",
    "write:users",
  ]);
  let availability = ToolAvailability {
    search: true,
    database: true,
    assistant_packages: true,
    calendar: true,
    organization: true,
    organization_reads: true,
    organization_memberships: true,
    users: true,
    comments: true,
    workspace_publication: true,
    workspace_settings: true,
    workspace_overview: true,
    document_publication: true,
    workspace_tags: true,
    document_graph: true,
    template_registry: true,
    document_templates: true,
    template_suggestions: true,
    workspace_automation: true,
    pdf_templates: true,
    pdf_export: true,
    document_persistence: true,
    idempotency: true,
    blob: true,
    blob_upload: true,
    presentations: true,
    text_docs: true,
    workbooks: true,
    phase4: true,
    phase5: true,
    phase6_database: true,
    phase6_cal_auto: true,
    phase6_ops: true,
    transcription: true,
  };
  let mut cursor = None;
  let mut names = BTreeSet::new();
  loop {
    let params = cursor
      .as_ref()
      .map_or_else(|| json!({}), |cursor| json!({"cursor": cursor}));
    let page = list_tools(&params, &full_auth, availability).unwrap();
    let page_tools = &page.tools;
    assert!(page_tools.len() <= TOOL_PAGE_SIZE);
    names.extend(page_tools.iter().map(|tool| tool.name.to_string()));
    cursor = page.next_cursor;
    if cursor.is_none() {
      break;
    }
  }
  assert_eq!(names.len(), tools().len());

  let restricted = list_tools(&json!({}), &auth(&["read:docs"]), ToolAvailability::default()).unwrap();
  let restricted_names = restricted
    .tools
    .iter()
    .map(|tool| tool.name.as_ref())
    .collect::<BTreeSet<_>>();
  assert!(restricted_names.contains("read_doc"));
  assert!(!restricted_names.contains("search_docs"));
  assert!(!restricted_names.contains("create_page"));
}

#[test]
fn workspace_tag_reads_are_discovered_only_when_the_application_owner_is_wired() {
  let auth = auth(&["read:docs"]);
  let discovered_names = |availability| {
    let mut cursor = None;
    let mut names = BTreeSet::new();
    loop {
      let params = cursor
        .as_ref()
        .map_or_else(|| json!({}), |cursor| json!({ "cursor": cursor }));
      let page = list_tools(&params, &auth, availability).expect("list MCP tools");
      names.extend(page.tools.iter().map(|tool| tool.name.to_string()));
      cursor = page.next_cursor;
      if cursor.is_none() {
        break;
      }
    }
    names
  };

  let disabled = discovered_names(ToolAvailability::default());
  for name in ["workspace_tag_list", "workspace_tag_get", "document_tags_get"] {
    assert!(
      !disabled.contains(name),
      "{name} must fail closed without WorkspaceTagService"
    );
  }

  let enabled = discovered_names(ToolAvailability {
    workspace_tags: true,
    ..ToolAvailability::default()
  });
  for name in ["workspace_tag_list", "workspace_tag_get", "document_tags_get"] {
    assert!(
      enabled.contains(name),
      "{name} must be discoverable when its owner is wired"
    );
  }
}

#[test]
fn workspace_tag_writes_are_scope_service_and_idempotency_guarded_without_slug_input() {
  let write_names = [
    "workspace_tag_create",
    "workspace_tag_rename",
    "workspace_tag_recolor",
    "workspace_tag_description_update",
    "workspace_tag_archive",
    "workspace_tag_restore",
  ];
  for name in write_names {
    let tool = find_tool(name).expect("workspace Tag lifecycle tool");
    assert_eq!(tool.required_scope, "write:docs");
    assert!(tool.required_services.contains(&ToolService::WorkspaceTags));
    assert!(tool.required_services.contains(&ToolService::Idempotency));
    assert_eq!(tool.annotations.idempotent_hint, Some(true));
    assert_eq!(tool.annotations.read_only_hint, Some(false));
    assert!(
      tool.input_schema["required"]
        .as_array()
        .is_some_and(|required| required.contains(&json!("idempotency_key")))
    );
    assert!(tool.input_schema["properties"].get("slug").is_none());
    assert_eq!(tool.output_schema["additionalProperties"], false);
    assert!(tool.output_schema["properties"].get("slug").is_none());
    assert!(tool.output_schema["properties"].get("description").is_some());
  }

  let permanent_delete = find_tool("workspace_tag_delete_permanently").expect("permanent Tag deletion tool");
  assert_eq!(permanent_delete.required_scope, "write:docs");
  assert!(permanent_delete.required_services.contains(&ToolService::WorkspaceTags));
  assert!(permanent_delete.required_services.contains(&ToolService::Idempotency));
  assert_eq!(permanent_delete.annotations.idempotent_hint, Some(true));
  assert_eq!(permanent_delete.annotations.destructive_hint, Some(true));
  assert_eq!(
    permanent_delete.input_schema["properties"]["confirm_permanent_delete"]["const"],
    true
  );
  assert_eq!(permanent_delete.output_schema["required"], json!(["tagId", "deleted"]));
  assert_eq!(permanent_delete.output_schema["properties"]["deleted"]["const"], true);

  let auth = auth(&["write:docs"]);
  let enabled = ToolAvailability {
    workspace_tags: true,
    idempotency: true,
    ..ToolAvailability::default()
  };
  for name in write_names {
    let tool = find_tool(name).unwrap();
    assert!(!tool.visible_to(&auth, ToolAvailability::default()));
    assert!(tool.visible_to(&auth, enabled));
  }
  assert!(!permanent_delete.visible_to(&auth, ToolAvailability::default()));
  assert!(permanent_delete.visible_to(&auth, enabled));

  let assignment = find_tool("document_tags_set").expect("document Tag replacement tool");
  assert_eq!(assignment.required_scope, "write:docs");
  assert!(assignment.required_services.contains(&ToolService::WorkspaceTags));
  assert!(assignment.required_services.contains(&ToolService::Idempotency));
  assert_eq!(assignment.annotations.idempotent_hint, Some(true));
  assert!(assignment.input_schema["properties"].get("external_id").is_some());
  assert_eq!(assignment.input_schema["properties"]["tag_ids"]["uniqueItems"], true);
  for forbidden in ["name", "tag_name", "slug"] {
    assert!(assignment.input_schema["properties"].get(forbidden).is_none());
  }
  assert!(assignment.visible_to(&auth, enabled));
  assert_eq!(assignment.output_schema["additionalProperties"], false);
  assert_eq!(assignment.annotations.destructive_hint, Some(true));
  assert_eq!(assignment.annotations.read_only_hint, Some(false));
  for semantic in [
    "Label",
    "canonical UUIDs",
    "workspace-local",
    "entire ordered",
    "omitted IDs",
    "[] clears",
    "archived",
    "idempotency_key",
    "without reapplying",
  ] {
    assert!(
      assignment.description.contains(semantic),
      "served assignment announcement must explain {semantic}"
    );
  }
  for name in ["workspace_tag_list", "workspace_tag_create", "document_tags_get"] {
    let tool = find_tool(name).unwrap();
    assert!(tool.description.contains("Label"));
    assert!(tool.description.contains("document_tags_set"));
    assert!(tool.description.contains("UUID"));
  }
  assert_eq!(
    find_tool("workspace_tag_create").unwrap().annotations.destructive_hint,
    Some(false)
  );
}

#[test]
fn export_tool_catalog_json_is_sorted_complete_and_deterministic() {
  let first = super::export_tool_catalog_json();
  let second = super::export_tool_catalog_json();
  assert_eq!(first, second);
  assert_eq!(first["schemaVersion"], 1);
  let exported = first["tools"].as_array().expect("exported tools array");
  assert_eq!(exported.len(), tools().len());
  let names: Vec<&str> = exported
    .iter()
    .map(|item| item["name"].as_str().expect("tool name"))
    .collect();
  let mut sorted = names.clone();
  sorted.sort_unstable();
  assert_eq!(names, sorted, "exported MCP tool catalog must be sorted by name");
  for item in exported {
    assert!(item["requiredScope"].as_str().is_some_and(|s| !s.is_empty()));
    assert!(item["inputSchema"].is_object());
    assert!(item["outputSchema"].is_object());
  }
  let scopes = first["scopes"].as_array().expect("scopes array");
  assert_eq!(scopes.len(), 16, "canonical MCP catalog must list all 16 OAuth scopes");
}
