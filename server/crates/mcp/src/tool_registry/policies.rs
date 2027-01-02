// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP tool access, scope, idempotency, and required-service policy catalog.

use super::{ToolAccess, ToolService};

pub(super) struct ToolPolicy {
  pub(super) scope: &'static str,
  pub(super) services: &'static [ToolService],
  pub(super) target: &'static str,
  pub(super) audit_event: Option<&'static str>,
  pub(super) access: ToolAccess,
  pub(super) destructive: bool,
  pub(super) idempotent: bool,
}

pub(super) const COMMENTS_WRITE: &[ToolService] = &[ToolService::Comments, ToolService::Blob, ToolService::Idempotency];

pub(super) const COMMENTS_LIFECYCLE: &[ToolService] = &[ToolService::Comments, ToolService::Idempotency];

pub(super) const COMMENTS_READ: &[ToolService] = &[ToolService::Comments, ToolService::Users];

pub(super) const SEARCH: &[ToolService] = &[ToolService::Search];

pub(super) const DATABASE: &[ToolService] = &[ToolService::Database];

pub(super) const CALENDAR: &[ToolService] = &[ToolService::Calendar];

pub(super) const CALENDAR_WRITE: &[ToolService] = &[ToolService::Calendar, ToolService::Idempotency];

pub(super) const USERS: &[ToolService] = &[ToolService::Users];

pub(super) const USERS_WRITE: &[ToolService] = &[ToolService::Users, ToolService::Idempotency];

pub(super) const ORGANIZATION: &[ToolService] = &[ToolService::Organization];

pub(super) const ORGANIZATION_WRITE: &[ToolService] = &[ToolService::Organization, ToolService::Idempotency];

pub(super) const WORKSPACE_PUBLICATION: &[ToolService] = &[ToolService::WorkspacePublication];

pub(super) const WORKSPACE_OVERVIEW: &[ToolService] = &[ToolService::WorkspaceOverview];

pub(super) const WORKSPACE_SETTINGS_WRITE: &[ToolService] = &[
  ToolService::WorkspacePublication,
  ToolService::WorkspaceSettings,
  ToolService::Idempotency,
];

pub(super) const DOCUMENT_PUBLICATION_READ: &[ToolService] = &[ToolService::WorkspacePublication];

pub(super) const DOCUMENT_PUBLICATION_WRITE: &[ToolService] = &[
  ToolService::WorkspacePublication,
  ToolService::DocumentPublication,
  ToolService::Idempotency,
];

pub(super) const WORKSPACE_TAGS: &[ToolService] = &[ToolService::WorkspaceTags];

pub(super) const WORKSPACE_TAG_WRITE: &[ToolService] = &[ToolService::WorkspaceTags, ToolService::Idempotency];

pub(super) const DATABASE_WRITE: &[ToolService] = &[ToolService::Database, ToolService::Idempotency];

pub(super) const DATABASE_TEMPLATE_READ: &[ToolService] = &[ToolService::Database, ToolService::TemplateRegistry];

pub(super) const DATABASE_TEMPLATE_WRITE: &[ToolService] = &[
  ToolService::Database,
  ToolService::TemplateRegistry,
  ToolService::Idempotency,
];

pub(super) const DOCUMENT_GRAPH: &[ToolService] = &[ToolService::DocumentGraph];

pub(super) const TEMPLATE_REGISTRY: &[ToolService] = &[ToolService::TemplateRegistry];

pub(super) const DOCUMENT_TEMPLATES: &[ToolService] = &[ToolService::DocumentTemplates];

pub(super) const DOCUMENT_TEMPLATE_WRITES: &[ToolService] = &[ToolService::DocumentTemplates, ToolService::Idempotency];

pub(super) const TEMPLATE_SUGGESTIONS: &[ToolService] = &[ToolService::TemplateSuggestions];

pub(super) const AUTOMATION_WRITE: &[ToolService] = &[ToolService::WorkspaceAutomation, ToolService::Idempotency];

pub(super) const PDF_TEMPLATES: &[ToolService] = &[ToolService::PdfTemplates];

pub(super) const DOCUMENT_PERSISTENCE: &[ToolService] = &[ToolService::DocumentPersistence];

pub(super) const IDEMPOTENCY: &[ToolService] = &[ToolService::Idempotency];

pub(super) const BLOB: &[ToolService] = &[ToolService::Blob];

pub(super) const BLOB_UPLOAD: &[ToolService] = &[ToolService::Blob, ToolService::BlobUpload];

pub(super) const BLOB_IDEMPOTENCY: &[ToolService] = &[ToolService::Blob, ToolService::Idempotency];

pub(super) const PRESENTATIONS: &[ToolService] = &[ToolService::Presentations];

pub(super) const PRESENTATIONS_WRITE: &[ToolService] = &[ToolService::Presentations, ToolService::Idempotency];

pub(super) const TEXT_DOCS: &[ToolService] = &[ToolService::DocumentPersistence, ToolService::TextDocs];

pub(super) const TEXT_DOCS_WRITE: &[ToolService] = &[
  ToolService::DocumentPersistence,
  ToolService::TextDocs,
  ToolService::Idempotency,
];

pub(super) const WORKBOOKS: &[ToolService] = &[ToolService::DocumentPersistence, ToolService::Workbooks];

pub(super) const WORKBOOKS_WRITE: &[ToolService] = &[
  ToolService::DocumentPersistence,
  ToolService::Workbooks,
  ToolService::Idempotency,
];

pub(super) const WORKBOOKS_BLOB_WRITE: &[ToolService] = &[
  ToolService::DocumentPersistence,
  ToolService::Workbooks,
  ToolService::Blob,
  ToolService::Idempotency,
];

pub(super) const PHASE4: &[ToolService] = &[ToolService::Phase4];

pub(super) const PHASE4_GRAPH: &[ToolService] = &[ToolService::Phase4, ToolService::DocumentGraph];

pub(super) const PHASE4_WRITE: &[ToolService] = &[ToolService::Phase4, ToolService::Idempotency];

pub(super) const PHASE5: &[ToolService] = &[ToolService::Phase5];

pub(super) const PHASE5_WRITE: &[ToolService] = &[ToolService::Phase5, ToolService::Idempotency];

pub(super) const PHASE5_BLOB: &[ToolService] = &[ToolService::Phase5, ToolService::Blob];

pub(super) const PHASE5_BLOB_WRITE: &[ToolService] =
  &[ToolService::Phase5, ToolService::Blob, ToolService::Idempotency];

pub(super) const PHASE5_PDF_READ: &[ToolService] = &[ToolService::Phase5, ToolService::PdfExport];

pub(super) const PHASE5_PDF_WRITE: &[ToolService] =
  &[ToolService::Phase5, ToolService::PdfExport, ToolService::Idempotency];

pub(super) const PHASE6_DATABASE: &[ToolService] = &[ToolService::Database, ToolService::Phase6Database];

pub(super) const PHASE6_DATABASE_WRITE: &[ToolService] = &[
  ToolService::Database,
  ToolService::Phase6Database,
  ToolService::Idempotency,
];

pub(super) const PHASE6_ASSISTANT_WRITE: &[ToolService] = &[
  ToolService::Database,
  ToolService::AssistantPackages,
  ToolService::Phase6Database,
  ToolService::Idempotency,
];

pub(super) const PHASE6_CAL_READ: &[ToolService] = &[ToolService::Calendar, ToolService::Phase6CalAuto];

pub(super) const PHASE6_CAL_WRITE: &[ToolService] = &[
  ToolService::Calendar,
  ToolService::Phase6CalAuto,
  ToolService::Idempotency,
];

pub(super) const PHASE6_AUTO_READ: &[ToolService] = &[ToolService::WorkspaceAutomation, ToolService::Phase6CalAuto];

pub(super) const PHASE6_AUTO_WRITE: &[ToolService] = &[
  ToolService::WorkspaceAutomation,
  ToolService::Phase6CalAuto,
  ToolService::Idempotency,
];

pub(super) const PHASE6_OPS: &[ToolService] = &[ToolService::Phase6Ops];

pub(super) const PHASE6_OPS_WRITE: &[ToolService] = &[ToolService::Phase6Ops, ToolService::Idempotency];

pub(super) const TRANSCRIPTION: &[ToolService] = &[ToolService::Transcription];

pub(super) const TRANSCRIPTION_WRITE: &[ToolService] =
  &[ToolService::Transcription, ToolService::Blob, ToolService::Idempotency];

/// Shipped write tools keep keyless compatibility. Supplying a key activates
/// durable replay protection without making idempotency-store wiring a tools/list
/// availability requirement.
pub(super) const OPTIONAL_IDEMPOTENCY_TOOLS: &[&str] = &[
  "create_page",
  "delete_page",
  "restore_page",
  "folder_create",
  "folder_update",
  "folder_delete",
  "folder_overview_create",
  "folder_overview_delete",
  "folder_entry_create",
  "folder_entry_update",
  "folder_entry_delete",
  "blob_upload",
  "blob_delete",
  "doc_version_create",
  "doc_metadata_transition",
  "doc_metadata_update",
  "database_json_import",
  "database_notion_import",
];

#[cfg(test)]
pub(super) const NATURALLY_IDEMPOTENT_WRITE_TOOLS: &[&str] =
  &["document_asset_upload_prepare", "database_assistant_stop"];

pub(super) fn policy(name: &str) -> Option<ToolPolicy> {
  let read = |scope, services, target| ToolPolicy {
    scope,
    services,
    target,
    audit_event: None,
    access: ToolAccess::Read,
    destructive: false,
    idempotent: true,
  };
  let write = |scope, services, target, audit_event, destructive, idempotent| ToolPolicy {
    scope,
    services,
    target,
    audit_event,
    access: ToolAccess::Write,
    destructive,
    idempotent,
  };

  Some(match name {
    "user_list" | "user_get" => read("read:users", USERS, "user"),
    "user_delete" => write("write:users", USERS_WRITE, "user", Some("mcp.user.delete"), true, true),
    "user_set_admin" => write(
      "write:users",
      USERS_WRITE,
      "user",
      Some("mcp.user.admin_role_set"),
      true,
      true,
    ),
    "user_create" => write("write:users", USERS_WRITE, "user", Some("mcp.user.create"), false, true),
    "user_update" => write("write:users", USERS_WRITE, "user", Some("mcp.user.update"), false, true),
    "user_suspend" => write("write:users", USERS_WRITE, "user", Some("mcp.user.suspend"), true, true),
    "user_enable" => write("write:users", USERS_WRITE, "user", Some("mcp.user.enable"), false, true),
    "user_reset_link" => write(
      "write:users",
      USERS_WRITE,
      "user",
      Some("mcp.user.reset_link"),
      false,
      true,
    ),
    "calendar_events_list" | "calendar_conflicts_check" => read("read:calendar", CALENDAR, "calendar_event"),
    "calendar_event_create" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event",
      Some("mcp.calendar_event.create"),
      false,
      true,
    ),
    "calendar_event_update" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event",
      Some("mcp.calendar_event.update"),
      true,
      true,
    ),
    "calendar_event_delete" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event",
      Some("mcp.calendar_event.delete"),
      true,
      true,
    ),
    "organization_get"
    | "organization_unit_type_list"
    | "organization_unit_member_list"
    | "user_organization_memberships" => read("read:organization", &[ToolService::OrganizationReads], "organization"),
    "organization_unit_list" | "organization_unit_get" | "organization_unit_delete_preview" => {
      read("read:organization", ORGANIZATION, "organization_unit")
    }
    "organization_unit_member_add" => write(
      "write:organization",
      &[ToolService::OrganizationMemberships, ToolService::Idempotency],
      "organization_unit_member",
      Some("mcp.organization_unit.member.add"),
      false,
      true,
    ),
    "organization_unit_member_set_role" => write(
      "write:organization",
      &[ToolService::OrganizationMemberships, ToolService::Idempotency],
      "organization_unit_member",
      Some("mcp.organization_unit.member.set_role"),
      true,
      true,
    ),
    "organization_unit_member_remove" => write(
      "write:organization",
      &[ToolService::OrganizationMemberships, ToolService::Idempotency],
      "organization_unit_member",
      Some("mcp.organization_unit.member.remove"),
      true,
      true,
    ),
    "organization_unit_create" => write(
      "write:organization",
      ORGANIZATION_WRITE,
      "organization_unit",
      Some("mcp.organization_unit.create"),
      false,
      true,
    ),
    "organization_unit_update" => write(
      "write:organization",
      ORGANIZATION_WRITE,
      "organization_unit",
      Some("mcp.organization_unit.update"),
      true,
      true,
    ),
    "organization_unit_move" => write(
      "write:organization",
      ORGANIZATION_WRITE,
      "organization_unit",
      Some("mcp.organization_unit.move"),
      true,
      true,
    ),
    "organization_unit_set_status" => write(
      "write:organization",
      ORGANIZATION_WRITE,
      "organization_unit",
      Some("mcp.organization_unit.status.update"),
      true,
      true,
    ),
    "organization_unit_delete_permanent" => write(
      "write:organization",
      ORGANIZATION_WRITE,
      "organization_unit",
      Some("mcp.organization_unit.delete"),
      true,
      true,
    ),
    "comment_create" => write(
      "write:docs",
      COMMENTS_WRITE,
      "comment",
      Some("mcp.comment.create"),
      false,
      true,
    ),
    "comment_update" => write(
      "write:docs",
      COMMENTS_LIFECYCLE,
      "comment",
      Some("mcp.comment.update"),
      false,
      true,
    ),
    "comment_set_resolved" => write(
      "write:docs",
      COMMENTS_LIFECYCLE,
      "comment",
      Some("mcp.comment.resolve"),
      false,
      true,
    ),
    "comment_delete" => write(
      "write:docs",
      COMMENTS_LIFECYCLE,
      "comment",
      Some("mcp.comment.delete"),
      true,
      true,
    ),
    "comment_thread_mark_read" => write(
      "write:docs",
      COMMENTS_LIFECYCLE,
      "comment",
      Some("mcp.comment.read"),
      false,
      true,
    ),
    "comment_threads_mark_all_read" => write(
      "write:docs",
      COMMENTS_LIFECYCLE,
      "document",
      Some("mcp.comment.read_all"),
      false,
      true,
    ),
    "comment_thread_list" | "comment_reply_list" | "comment_history_list" => {
      read("read:docs", COMMENTS_READ, "comment")
    }
    "list_workspaces" => read("read:workspaces", &[], "workspace"),
    "workspace_owner_transfer" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.owner.transfer"),
      true,
      true,
    ),
    "workspace_management_unit_set" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.management_unit.set"),
      false,
      true,
    ),
    "workspace_member_invite" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.member.invite"),
      false,
      true,
    ),
    "workspace_invite_link_get" => read("read:workspaces", &[], "workspace"),
    "workspace_invite_link_create" => write(
      "write:workspaces",
      IDEMPOTENCY,
      "workspace",
      Some("mcp.workspace.invite_link.create"),
      false,
      true,
    ),
    "workspace_invite_link_revoke" => write(
      "write:workspaces",
      IDEMPOTENCY,
      "workspace",
      Some("mcp.workspace.invite_link.revoke"),
      true,
      true,
    ),
    "workspace_member_list" => read("read:workspaces", &[], "workspace"),
    "workspace_member_add" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.member.add"),
      false,
      true,
    ),
    "workspace_member_set_role" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.member.role"),
      true,
      true,
    ),
    "workspace_member_remove" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.member.remove"),
      true,
      true,
    ),
    "workspace_delete" => write(
      "write:workspaces",
      IDEMPOTENCY,
      "workspace",
      Some("mcp.workspace.delete"),
      true,
      true,
    ),
    "workspace_restore" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.restore"),
      false,
      true,
    ),
    "workspace_create" => write(
      "write:workspaces",
      USERS_WRITE,
      "workspace",
      Some("mcp.workspace.create"),
      false,
      true,
    ),
    "workspace_get" => read("read:workspaces", WORKSPACE_PUBLICATION, "workspace"),
    "workspace_update" => write(
      "write:workspaces",
      WORKSPACE_SETTINGS_WRITE,
      "workspace",
      Some("mcp.workspace.update"),
      true,
      true,
    ),
    "doc_publication_get" => read("read:docs", DOCUMENT_PUBLICATION_READ, "document"),
    "doc_publication_set" => write(
      "write:docs",
      DOCUMENT_PUBLICATION_WRITE,
      "document",
      Some("mcp.doc.publication.update"),
      true,
      true,
    ),
    "list_pages" | "read_doc" => read("read:docs", &[], "document"),
    "search_docs" => read("read:docs", SEARCH, "document"),
    "create_page" => write("write:docs", &[], "document", Some("mcp.doc.create"), false, false),
    "document_import" => write(
      "write:docs",
      IDEMPOTENCY,
      "document",
      Some("mcp.doc.import"),
      false,
      true,
    ),
    "document_image_insert" => write(
      "write:docs",
      BLOB_IDEMPOTENCY,
      "document",
      Some("mcp.doc.image.insert"),
      false,
      true,
    ),
    "document_reference_insert" => write(
      "write:docs",
      IDEMPOTENCY,
      "document",
      Some("mcp.doc.reference.insert"),
      false,
      true,
    ),
    "update_doc" => write(
      "write:docs",
      IDEMPOTENCY,
      "document",
      Some("mcp.doc.update"),
      true,
      true,
    ),
    "doc_patch" => write("write:docs", IDEMPOTENCY, "document", Some("mcp.doc.patch"), true, true),
    "delete_page" => write("write:docs", &[], "document", Some("mcp.doc.trash"), true, false),
    "restore_page" => write("write:docs", &[], "document", Some("mcp.doc.restore"), false, false),
    "page_projection_scan" | "page_projection_inspect" => read("read:docs", &[], "workspace"),
    "page_projection_repair" => write(
      "write:docs",
      IDEMPOTENCY,
      "document",
      Some("mcp.doc.projection.repair"),
      true,
      true,
    ),
    "folder_tree" | "folder_list" => read("read:docs", &[], "folder"),
    "folder_path_ensure" => write(
      "write:docs",
      IDEMPOTENCY,
      "folder",
      Some("mcp.folder.path.ensure"),
      false,
      true,
    ),
    "folder_entry_place" => write(
      "write:docs",
      IDEMPOTENCY,
      "folder_entry",
      Some("mcp.folder_entry.place"),
      true,
      true,
    ),
    "folder_create" => write("write:docs", &[], "folder", Some("mcp.folder.create"), false, false),
    "folder_update" => write("write:docs", &[], "folder", Some("mcp.folder.update"), true, false),
    "folder_delete" => write("write:docs", &[], "folder", Some("mcp.folder.delete"), true, false),
    "folder_overview_get" => read("read:docs", WORKSPACE_OVERVIEW, "folder_overview"),
    "folder_overview_create" => write(
      "write:docs",
      WORKSPACE_OVERVIEW,
      "folder_overview",
      Some("mcp.folder_overview.create"),
      false,
      false,
    ),
    "folder_overview_delete" => write(
      "write:docs",
      WORKSPACE_OVERVIEW,
      "folder_overview",
      Some("mcp.folder_overview.delete"),
      true,
      false,
    ),
    "folder_entry_list" => read("read:docs", &[], "folder_entry"),
    "folder_entry_create" => write(
      "write:docs",
      &[],
      "folder_entry",
      Some("mcp.folder_entry.create"),
      false,
      false,
    ),
    "folder_entry_update" => write(
      "write:docs",
      &[],
      "folder_entry",
      Some("mcp.folder_entry.update"),
      true,
      false,
    ),
    "folder_entry_delete" => write(
      "write:docs",
      &[],
      "folder_entry",
      Some("mcp.folder_entry.delete"),
      true,
      false,
    ),
    "workspace_tag_list" | "workspace_tag_get" => read("read:docs", WORKSPACE_TAGS, "workspace_tag"),
    "document_tags_get" => read("read:docs", WORKSPACE_TAGS, "document_tag"),
    "workspace_tag_create" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.create"),
      false,
      true,
    ),
    "workspace_tag_rename" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.rename"),
      true,
      true,
    ),
    "workspace_tag_recolor" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.recolor"),
      true,
      true,
    ),
    "workspace_tag_description_update" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.description.update"),
      true,
      true,
    ),
    "workspace_tag_archive" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.archive"),
      true,
      true,
    ),
    "workspace_tag_restore" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.restore"),
      true,
      true,
    ),
    "workspace_tag_delete_permanently" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "workspace_tag",
      Some("mcp.workspace_tag.delete_permanently"),
      true,
      true,
    ),
    "document_tags_set" => write(
      "write:docs",
      WORKSPACE_TAG_WRITE,
      "document_tag",
      Some("mcp.document_tags.set"),
      true,
      true,
    ),
    "blob_list" | "blob_get_metadata" | "blob_read" => read("read:docs", BLOB, "blob"),
    "blob_upload" => write("write:docs", BLOB_UPLOAD, "blob", Some("mcp.blob.upload"), false, false),
    "document_asset_upload_prepare" => write(
      "write:docs",
      BLOB_UPLOAD,
      "blob",
      Some("mcp.document_asset.upload.prepare"),
      false,
      true,
    ),
    "blob_delete" => write("write:docs", BLOB, "blob", Some("mcp.blob.delete"), true, false),
    "template_list_for_workspace" | "template_request_reconcile" => {
      read("read:workspaces", TEMPLATE_REGISTRY, "workspace")
    }
    // `read:docs` is the delegated API-key capability, not an ACL shortcut.
    // The Application owner additionally requires Workspace Read for catalog
    // discovery and Document Read for every item, so External members cannot
    // discover templates they were not explicitly granted.
    "document_template_list" | "document_template_get" => read("read:docs", DOCUMENT_TEMPLATES, "document_template"),
    // `write:docs` delegates the API key to request a document-property or
    // creation mutation; it does not grant workspace membership. The
    // Application owner separately requires Workspace CreateDoc for create,
    // source Document Read plus referenced-asset BlobsRead for instantiate,
    // and Document PropertiesUpdate for mark/unmark. Those are the narrow
    // product permissions for the resources each operation actually changes
    // or discloses; the MCP scope never substitutes for them.
    "document_template_create" | "document_template_instantiate" => write(
      "write:docs",
      DOCUMENT_TEMPLATE_WRITES,
      "document_template",
      Some("mcp.document_template.write"),
      false,
      true,
    ),
    "document_template_mark" | "document_template_unmark" => write(
      "write:docs",
      DOCUMENT_TEMPLATE_WRITES,
      "document_template",
      Some("mcp.document_template.write"),
      true,
      true,
    ),
    "pdf_template_list" => read("read:workspaces", PDF_TEMPLATES, "workspace"),
    "pdf_export_get" => read("read:docs", &[ToolService::PdfExport], "pdf_export_job"),
    "pdf_export_create" => write(
      "read:docs",
      &[ToolService::PdfExport, ToolService::Idempotency],
      "pdf_export_job",
      None,
      false,
      true,
    ),
    "database_assistants_list" | "database_assistant_prepare" | "database_assistant_status" => read(
      "read:databases",
      &[ToolService::Database, ToolService::AssistantPackages],
      "database",
    ),
    "database_assistant_stop" => write(
      "write:databases",
      &[ToolService::Database, ToolService::AssistantPackages],
      "database",
      Some("mcp.database.assistant.stop"),
      false,
      true,
    ),
    "database_view_get"
    | "database_get"
    | "database_list"
    | "database_query"
    | "database_row_get"
    | "database_csv_export"
    | "database_json_export"
    | "database_json_import_preview"
    | "database_notion_export"
    | "database_notion_import_preview" => read("read:databases", DATABASE, "database"),
    "database_json_import" | "database_notion_import" => write(
      "write:databases",
      DATABASE,
      "database",
      Some("mcp.database.import"),
      true,
      false,
    ),
    "database_create" | "database_update" | "database_trash" | "database_restore" | "database_delete_permanently" => {
      write(
        "write:databases",
        DATABASE_WRITE,
        "database",
        Some(match name {
          "database_create" => "mcp.database.create",
          "database_update" => "mcp.database.update",
          "database_trash" => "mcp.database.trash",
          "database_restore" => "mcp.database.restore",
          _ => "mcp.database.delete_permanently",
        }),
        matches!(name, "database_trash" | "database_delete_permanently"),
        true,
      )
    }
    "database_view_create" | "database_view_update" | "database_view_delete" | "database_view_reorder" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some(match name {
        "database_view_create" => "mcp.database.view.create",
        "database_view_update" => "mcp.database.view.update",
        "database_view_delete" => "mcp.database.view.delete",
        _ => "mcp.database.view.reorder",
      }),
      name == "database_view_delete",
      true,
    ),
    "database_field_create" | "database_field_update" | "database_field_delete" | "database_field_reorder" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some(match name {
        "database_field_create" => "mcp.database.field.create",
        "database_field_update" => "mcp.database.field.update",
        "database_field_delete" => "mcp.database.field.delete",
        _ => "mcp.database.field.reorder",
      }),
      name == "database_field_delete",
      true,
    ),
    "database_row_create" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.row.create"),
      false,
      true,
    ),
    "database_cell_update" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.cell.update"),
      true,
      true,
    ),
    "database_row_update" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.update"),
      true,
      true,
    ),
    "database_row_delete" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.delete"),
      true,
      true,
    ),
    "database_row_restore" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.restore"),
      false,
      true,
    ),
    "database_row_from_template" => write(
      "write:databases",
      DATABASE_TEMPLATE_WRITE,
      "database",
      Some("mcp.database.row.from_template"),
      false,
      true,
    ),
    "document_graph_read" => read("read:document_graph", DOCUMENT_GRAPH, "document_graph"),
    "template_suggestions" => read("read:templates", TEMPLATE_SUGGESTIONS, "template"),
    "database_row_templates_list" => read("read:templates", DATABASE_TEMPLATE_READ, "database"),
    "automation_list" | "automation_run_list" | "automation_run_get" | "automation_dead_letter_list" => read(
      "read:automations",
      &[ToolService::WorkspaceAutomation],
      "workspace_automation_run",
    ),
    "automation_run_retry" => write(
      "write:automations",
      AUTOMATION_WRITE,
      "workspace_automation_run",
      Some("mcp.workspace_automation.run.retry"),
      false,
      true,
    ),
    "automation_run_stop" => write(
      "write:automations",
      AUTOMATION_WRITE,
      "workspace_automation_run",
      Some("mcp.workspace_automation.run.stop"),
      false,
      true,
    ),
    "doc_version_list" => read("read:docs", DOCUMENT_PERSISTENCE, "document_version"),
    "doc_version_read" => read("read:docs", DOCUMENT_PERSISTENCE, "document_version"),
    // The canonical history transaction records the API-key actor atomically.
    "doc_version_restore" => write(
      "write:docs",
      &[ToolService::DocumentPersistence, ToolService::Idempotency],
      "document_version",
      None,
      true,
      true,
    ),
    "doc_version_create" => write(
      "write:docs",
      DOCUMENT_PERSISTENCE,
      "document_version",
      Some("mcp.doc_version.create"),
      false,
      false,
    ),
    "doc_metadata_get" | "doc_metadata_validate" => read("read:docs", DOCUMENT_PERSISTENCE, "document_metadata"),
    "doc_metadata_transition" | "doc_metadata_update" => write(
      "write:docs",
      DOCUMENT_PERSISTENCE,
      "document_metadata",
      Some("mcp.doc.metadata.update"),
      true,
      false,
    ),
    "presentation_template_list" => read("read:workspaces", PRESENTATIONS, "presentation_template"),
    "presentation_create" => write(
      "write:docs",
      PRESENTATIONS_WRITE,
      "document",
      Some("mcp.presentation.create"),
      false,
      true,
    ),
    "presentation_get" | "presentation_slide_get" | "presentation_preview" | "presentation_export_pptx" => {
      read("read:docs", PRESENTATIONS, "document")
    }
    "presentation_patch" => write(
      "write:docs",
      PRESENTATIONS_WRITE,
      "document",
      Some("mcp.presentation.patch"),
      true,
      true,
    ),
    "presentation_import_pptx" => write(
      "write:docs",
      PRESENTATIONS_WRITE,
      "document",
      Some("mcp.presentation.import_pptx"),
      false,
      true,
    ),
    "text_doc_get" | "text_doc_read" | "text_doc_export" => read("read:docs", TEXT_DOCS, "text_doc"),
    "text_doc_create" => write(
      "write:docs",
      TEXT_DOCS_WRITE,
      "text_doc",
      Some("mcp.text_doc.create"),
      false,
      true,
    ),
    "text_doc_edit" => write(
      "write:docs",
      TEXT_DOCS_WRITE,
      "text_doc",
      Some("mcp.text_doc.edit"),
      true,
      true,
    ),
    "workbook_list"
    | "workbook_get"
    | "workbook_read_range"
    | "workbook_formula_get"
    | "workbook_find"
    | "workbook_filter_choices"
    | "workbook_functions_list"
    | "workbook_export"
    | "workbook_calc_table_read" => read("read:docs", WORKBOOKS, "workbook"),
    "workbook_create" => write(
      "write:docs",
      WORKBOOKS_BLOB_WRITE,
      "workbook",
      Some("mcp.workbook.create"),
      false,
      true,
    ),
    "workbook_edit" => write(
      "write:docs",
      WORKBOOKS_WRITE,
      "workbook",
      Some("mcp.workbook.edit"),
      true,
      true,
    ),
    "workbook_import" => write(
      "write:docs",
      WORKBOOKS_BLOB_WRITE,
      "workbook",
      Some("mcp.workbook.import"),
      false,
      true,
    ),
    "workbook_duplicate" => write(
      "write:docs",
      WORKBOOKS_WRITE,
      "workbook",
      Some("mcp.workbook.duplicate"),
      false,
      true,
    ),
    "workbook_calc_table_insert" => write(
      "write:docs",
      WORKBOOKS_WRITE,
      "workbook",
      Some("mcp.workbook.calc_table_insert"),
      false,
      true,
    ),
    // ─── Phase 4: Search, Metadata Taxonomies & OKF v0.3 ─────────────────────
    "document_metadata_index_query" => read("read:docs", PHASE4, "document_metadata"),
    "database_search" => read("read:databases", DATABASE, "database"),
    "rag_context_match" => read("read:docs", PHASE4, "document"),
    "document_unlinked_mentions" => read("read:docs", PHASE4_GRAPH, "document_graph"),
    "document_metadata_catalog_get" => read("read:docs", PHASE4, "document_metadata"),
    "doc_custom_properties_get" => read("read:docs", PHASE4, "document_metadata"),
    "doc_custom_properties_update" => write(
      "write:docs",
      PHASE4_WRITE,
      "document_metadata",
      Some("mcp.doc.custom_properties.update"),
      true,
      true,
    ),
    "doc_review_planning_get" => read("read:docs", PHASE4, "document_metadata"),
    "doc_review_planning_configure" => write(
      "write:docs",
      PHASE4_WRITE,
      "document_metadata",
      Some("mcp.doc.review_planning.configure"),
      true,
      true,
    ),
    "okf_bundle_validate" | "okf_bundle_export" | "okf_log_read" => read("read:docs", PHASE4, "okf"),
    "okf_bundle_import" => write(
      "write:docs",
      PHASE4_WRITE,
      "workspace",
      Some("mcp.okf.bundle.import"),
      true,
      true,
    ),
    "okf_verification_record" => write(
      "write:docs",
      PHASE4_WRITE,
      "document_metadata",
      Some("mcp.okf.verification.record"),
      false,
      true,
    ),
    // ─── Phase 5: Document Governance, Diagrams & Office Hub ─────────────────
    "doc_permissions_get" => read("read:docs", PHASE5, "document"),
    "doc_access_update" => write(
      "write:docs",
      PHASE5_WRITE,
      "document",
      Some("mcp.doc.access.update"),
      true,
      true,
    ),
    "doc_version_diff" => read("read:docs", PHASE5, "document_version"),
    "doc_version_update" => write(
      "write:docs",
      PHASE5_WRITE,
      "document_version",
      Some("mcp.doc_version.update"),
      true,
      true,
    ),
    "doc_version_delete" => write(
      "write:docs",
      PHASE5_WRITE,
      "document_version",
      Some("mcp.doc_version.delete"),
      true,
      true,
    ),
    "doc_history_capture" => write(
      "write:docs",
      PHASE5_WRITE,
      "document_version",
      Some("mcp.doc_history.capture"),
      false,
      true,
    ),
    "trash_list" => read("read:docs", PHASE5, "document"),
    "doc_delete_permanently" => write(
      "write:docs",
      PHASE5_WRITE,
      "document",
      Some("mcp.doc.delete_permanently"),
      true,
      true,
    ),
    "attachment_page_create" => write(
      "write:docs",
      PHASE5_BLOB_WRITE,
      "document",
      Some("mcp.doc.attachment_page.create"),
      false,
      true,
    ),
    "diagram_mermaid_validate" => read("read:docs", PHASE5, "diagram"),
    "diagram_template_list" | "diagram_template_get" => read("read:workspaces", PHASE5, "diagram_template"),
    "document_import_office" => write(
      "write:docs",
      PHASE5_WRITE,
      "document",
      Some("mcp.doc.import_office"),
      false,
      true,
    ),
    "document_export_office" => read("read:docs", PHASE5, "document"),
    "blob_extract_text" => read("read:docs", PHASE5_BLOB, "blob"),
    "pdf_export_history_list" => read("read:docs", PHASE5_PDF_READ, "pdf_export_job"),
    "pdf_export_cancel" => write(
      "read:docs",
      PHASE5_PDF_WRITE,
      "pdf_export_job",
      Some("mcp.pdf_export.cancel"),
      true,
      true,
    ),
    "workspace_export_bundle" => read("read:docs", PHASE5, "workspace"),
    // ─── Phase 6 (MCP-FC-20): Databases, Tasks, Recurrence, Reminders & 6 Assistants ───
    "database_row_groups_list"
    | "database_progress_get"
    | "database_activity_list"
    | "database_csv_import_preview"
    | "workspace_tasks_list" => read("read:databases", DATABASE, "database"),
    "database_starter_templates_list" => read("read:templates", DATABASE, "database"),
    "task_recurrence_list" => read("read:databases", PHASE6_DATABASE, "database"),
    "document_review_list" => read("read:databases", PHASE6_DATABASE, "document_review"),
    "document_review_preflight" => read("read:docs", PHASE6_DATABASE, "document_review"),
    "database_row_reminder_list" => read("read:databases", DATABASE, "database_row"),
    "database_rows_bulk_update" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.rows.bulk_update"),
      false,
      true,
    ),
    "database_rows_bulk_delete" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.rows.bulk_delete"),
      true,
      true,
    ),
    "database_rows_bulk_restore" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.rows.bulk_restore"),
      false,
      true,
    ),
    "database_row_reorder" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.row.reorder"),
      false,
      true,
    ),
    "database_row_content_doc_manage" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.content_doc.manage"),
      false,
      true,
    ),
    "database_csv_import" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.csv.import"),
      false,
      true,
    ),
    "database_create_from_template" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.create_from_template"),
      false,
      true,
    ),
    "database_row_template_create" => write(
      "write:databases",
      DATABASE_TEMPLATE_WRITE,
      "database",
      Some("mcp.database.row_template.create"),
      false,
      true,
    ),
    "database_row_template_update" => write(
      "write:databases",
      DATABASE_TEMPLATE_WRITE,
      "database",
      Some("mcp.database.row_template.update"),
      false,
      true,
    ),
    "database_row_template_delete" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.database.row_template.delete"),
      true,
      true,
    ),
    "workspace_task_create_from_source" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.workspace.task.create_from_source"),
      false,
      true,
    ),
    "workspace_task_move" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.workspace.task.move"),
      false,
      true,
    ),
    "project_create" => write(
      "write:databases",
      DATABASE_WRITE,
      "database",
      Some("mcp.project.create"),
      false,
      true,
    ),
    "task_recurrence_configure" => write(
      "write:databases",
      PHASE6_DATABASE_WRITE,
      "database_row",
      Some("mcp.task.recurrence.configure"),
      false,
      true,
    ),
    "task_recurrence_control" => write(
      "write:databases",
      PHASE6_DATABASE_WRITE,
      "database",
      Some("mcp.task.recurrence.control"),
      false,
      true,
    ),
    "database_row_reminder_set" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.reminder.set"),
      false,
      true,
    ),
    "database_row_reminder_delete" => write(
      "write:databases",
      DATABASE_WRITE,
      "database_row",
      Some("mcp.database.row.reminder.delete"),
      true,
      true,
    ),
    "database_assistant_execute" => write(
      "write:databases",
      PHASE6_ASSISTANT_WRITE,
      "database",
      Some("mcp.database.assistant.execute"),
      false,
      true,
    ),
    // ─── Phase 6 (MCP-FC-21): Calendar & Automations ─────────────────────────
    "calendar_event_get" | "calendar_free_busy" | "calendar_series_list" => {
      read("read:calendar", CALENDAR, "calendar_event")
    }
    "calendar_event_tags_list" => read("read:calendar", CALENDAR, "calendar_event_tag"),
    "calendar_ics_export" => read("read:calendar", PHASE6_CAL_READ, "calendar_event"),
    "calendar_accounts_list" => read("read:calendar", PHASE6_CAL_READ, "calendar_account"),
    "calendar_event_rsvp_update" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event",
      Some("mcp.calendar_event.rsvp.update"),
      false,
      true,
    ),
    "calendar_recurrence_control" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event",
      Some("mcp.calendar_event.recurrence.control"),
      true,
      true,
    ),
    "calendar_event_tag_manage" => write(
      "write:calendar",
      CALENDAR_WRITE,
      "calendar_event_tag",
      Some("mcp.calendar_event_tag.manage"),
      true,
      true,
    ),
    "calendar_ics_import" => write(
      "write:calendar",
      PHASE6_CAL_WRITE,
      "calendar_event",
      Some("mcp.calendar.ics.import"),
      false,
      true,
    ),
    "automation_get" => read("read:automations", PHASE6_AUTO_READ, "workspace_automation"),
    "automation_create" => write(
      "write:automations",
      AUTOMATION_WRITE,
      "workspace_automation",
      Some("mcp.workspace_automation.create"),
      false,
      true,
    ),
    "automation_disable" => write(
      "write:automations",
      PHASE6_AUTO_WRITE,
      "workspace_automation",
      Some("mcp.workspace_automation.disable"),
      true,
      true,
    ),
    // ─── Phase 6 (MCP-FC-22 & MCP-FC-23): XWS, Git Sync, Ops & Transcription ─
    "workspace_content_op_preflight" | "workspace_content_op_status" => {
      read("read:docs", PHASE6_OPS, "workspace_content_operation")
    }
    "workspace_content_op_execute" => write(
      "write:docs",
      PHASE6_OPS_WRITE,
      "workspace_content_operation",
      Some("mcp.xws.execute"),
      true,
      true,
    ),
    "workspace_content_op_undo" => write(
      "write:docs",
      PHASE6_OPS_WRITE,
      "workspace_content_operation",
      Some("mcp.xws.undo"),
      true,
      true,
    ),
    "git_sync_status" | "git_sync_runs_list" | "git_sync_bindings_list" | "git_sync_conflicts_list" => {
      read("read:workspaces", PHASE6_OPS, "git_sync")
    }
    "git_sync_trigger" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "git_sync",
      Some("mcp.git_sync.trigger"),
      false,
      true,
    ),
    "git_sync_conflict_resolve" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "git_sync",
      Some("mcp.git_sync.conflict_resolve"),
      true,
      true,
    ),
    "notification_list" => read("read:workspaces", PHASE6_OPS, "notification"),
    "notification_mark_read" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "notification",
      Some("mcp.notification.mark_read"),
      false,
      true,
    ),
    "notification_mark_all_read" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "notification",
      Some("mcp.notification.mark_all_read"),
      false,
      true,
    ),
    "workspace_recent_activity_list" => read("read:docs", PHASE6_OPS, "workspace"),
    "doc_audit_list" => read("read:docs", PHASE6_OPS, "document_audit"),
    "user_preferences_get" => read("read:workspaces", PHASE6_OPS, "user_preferences"),
    "workspace_branding_get" | "workspace_theme_catalog_list" | "document_branding_get" | "pdf_export_settings_get" => {
      read("read:workspaces", PHASE6_OPS, "workspace")
    }
    "document_branding_update" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "workspace",
      Some("mcp.document_branding.update"),
      true,
      true,
    ),
    "pdf_export_settings_update" => write(
      "write:workspaces",
      PHASE6_OPS_WRITE,
      "workspace",
      Some("mcp.pdf_export_settings.update"),
      true,
      true,
    ),
    "transcription_status_get" => read("read:docs", TRANSCRIPTION, "transcription"),
    "transcription_submit" => write(
      "write:docs",
      TRANSCRIPTION_WRITE,
      "transcription",
      Some("mcp.transcription.submit"),
      false,
      true,
    ),
    _ => return None,
  })
}
