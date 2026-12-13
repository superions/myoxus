// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP document metadata get, validate, transition, and update handlers and patch parsers.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use myoxus_application::document_metadata::DocumentMetadataValidationService;
use myoxus_application::document_metadata_policy::DocumentStatusTransitionRequest;
use myoxus_application::mcp::McpDocumentOperations;
use myoxus_domain::entities::{DocumentMetadataPatch, DocumentMetadataValidation};
use myoxus_domain::permission::DocAction;

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::shared::{
  assert_doc_permission, check_workspace_membership, optional_mcp_write, parse_uuid, required_string,
  resolve_doc_in_workspace, resolve_external_document_for_mcp, with_internal_document_identity,
};

// ─── Document-attribute tools ───────────────────────────────────────────────

pub(super) async fn doc_metadata_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  let services = document_services(state);
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Read).await?;
  let metadata = load_document_metadata(services, doc_id, workspace_id).await?;
  let metadata = document_metadata_domain_json(metadata, &resolved.external_id);

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "documentMetadata": metadata,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn doc_metadata_validate(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("read:docs") {
    return Err((-32003, "Scope 'read:docs' required".to_string()));
  }
  let services = document_services(state);
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Read).await?;
  let metadata = load_document_metadata(services, doc_id, workspace_id).await?;
  let definitions = services
    .policy(doc_id, workspace_id)
    .await
    .map_err(|e| (-32002, format!("document metadata policy load failed: {e}")))?
    .definitions;
  let validation = DocumentMetadataValidationService::new().validate(
    &definitions,
    &metadata,
    myoxus_application::document_metadata_policy::DocumentMetadataAction::Read,
  );
  let validation = validation_json(&validation);

  Ok(json!({
    "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
      "externalId": resolved.external_id,
      "validation": validation,
    })).unwrap_or_default()}]
  }))
}

pub(super) async fn doc_metadata_transition(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }
  let services = document_services(state);
  let target = params
    .get("to")
    .and_then(|value| value.as_str())
    .filter(|value| !value.trim().is_empty())
    .ok_or_else(|| (-32602, "Missing required parameter: to".to_string()))?;
  let create_version = params.get("create_version").and_then(Value::as_bool).unwrap_or(false);
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::PropertiesUpdate).await?;

  optional_mcp_write("doc_metadata_transition", params, auth, state, async {
    let metadata = load_document_metadata(services, doc_id, workspace_id).await?;
    let from_status_id = metadata
      .fields
      .iter()
      .find(|field| field.key == "status")
      .and_then(|field| field.reference.as_ref())
      .map(|reference| reference.id)
      .ok_or_else(|| (-32009, "document has no effective source status".to_string()))?;
    let to_status_id = services
      .resolve_status_in_schema(from_status_id, target)
      .await
      .map_err(|e| (-32002, format!("resolve target status failed: {e}")))?
      .ok_or_else(|| (-32602, format!("unknown status key in active schema: {target}")))?;
    let validation = services
      .transition(DocumentStatusTransitionRequest {
        doc_id,
        workspace_id,
        from_status_id,
        to_status_id,
        actor_id: Some(auth.user_id),
        actor_roles: Vec::new(),
        create_version,
        audit_actor: Some(myoxus_application::audit::AuditActor::api_key(
          auth.user_id,
          auth.key_id,
        )),
      })
      .await
      .map_err(|e| (-32002, format!("doc_metadata_transition failed: {e}")))?;
    let validation = validation_json(&validation);

    Ok(with_internal_document_identity(
      json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
          "externalId": resolved.external_id,
          "fromStatusId": from_status_id.to_string(),
          "toStatusId": to_status_id.to_string(),
          "validation": validation,
        })).unwrap_or_default()}]
      }),
      doc_id,
    ))
  })
  .await
}

pub(super) async fn doc_metadata_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  if !auth.has_scope("write:docs") {
    return Err((-32003, "Scope 'write:docs' required".to_string()));
  }

  let services = document_services(state);
  let patch_value = params
    .get("patch")
    .ok_or_else(|| (-32602, "Missing required parameter: patch".to_string()))?;
  let patch = parse_document_metadata_patch(patch_value)?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::PropertiesUpdate).await?;

  optional_mcp_write("doc_metadata_update", params, auth, state, async {
    services
      .set_metadata(doc_id, auth.user_id, patch)
      .await
      .map_err(|e| (-32002, format!("doc_metadata_update failed: {e}")))?;
    let metadata = load_document_metadata(services, doc_id, workspace_id).await?;
    let definitions = services
      .policy(doc_id, workspace_id)
      .await
      .map_err(|e| (-32002, format!("document metadata policy load failed: {e}")))?
      .definitions;
    let validation = DocumentMetadataValidationService::new().validate(
      &definitions,
      &metadata,
      myoxus_application::document_metadata_policy::DocumentMetadataAction::Read,
    );
    let validation = validation_json(&validation);
    let metadata = document_metadata_domain_json(metadata, &resolved.external_id);

    Ok(with_internal_document_identity(
      json!({
        "content": [{"type": "text", "text": serde_json::to_string_pretty(&json!({
          "externalId": resolved.external_id,
          "documentMetadata": metadata,
          "validation": validation,
        })).unwrap_or_default()}]
      }),
      doc_id,
    ))
  })
  .await
}

pub(super) fn parse_document_metadata_patch(value: &Value) -> Result<DocumentMetadataPatch, (i32, String)> {
  let patch = value
    .as_object()
    .ok_or_else(|| (-32602, "patch must be an object".to_string()))?;
  Ok(DocumentMetadataPatch {
    expected_metadata_revision: patch.get("expectedMetadataRevision").map(parse_i64_field).transpose()?,
    document_type_id: parse_optional_uuid_patch(patch, "documentTypeId")?,
    classification_id: parse_optional_uuid_patch(patch, "classificationId")?,
    retention_policy_id: parse_optional_uuid_patch(patch, "retentionPolicyId")?,
    language_id: parse_optional_uuid_patch(patch, "languageId")?,
    responsible_user_id: parse_optional_uuid_patch(patch, "responsibleUserId")?,
    document_number: parse_optional_string_patch(patch, "documentNumber")?,
    review_due_at: parse_optional_datetime_patch(patch, "reviewDueAt")?,
    valid_from: parse_optional_datetime_patch(patch, "validFrom")?,
    valid_until: parse_optional_datetime_patch(patch, "validUntil")?,
    journal_date: parse_optional_date_patch(patch, "journalDate")?,
    audience_ids: parse_audience_ids_patch(patch)?,
    template_state: parse_optional_string_patch(patch, "templateState")?,
    template_origin: None,
    template_category: None,
    template_tags: None,
    template_id: parse_optional_uuid_patch(patch, "templateId")?,
    template_revision_id: parse_optional_uuid_patch(patch, "templateRevisionId")?,
    template_instance_id: parse_optional_uuid_patch(patch, "templateInstanceId")?,
    primary_mode: parse_optional_string_patch(patch, "primaryMode")?,
    page_width: parse_optional_string_patch(patch, "pageWidth")?,
    edgeless_color_theme: parse_optional_string_patch(patch, "edgelessColorTheme")?,
    integration_type: parse_optional_string_patch(patch, "integrationType")?,
  })
}

pub(super) fn parse_i64_field(value: &Value) -> Result<i64, (i32, String)> {
  value
    .as_i64()
    .ok_or_else(|| (-32602, "expectedMetadataRevision must be an integer".to_string()))
}

pub(super) fn parse_optional_uuid_patch(
  patch: &serde_json::Map<String, Value>,
  field: &str,
) -> Result<Option<Option<Uuid>>, (i32, String)> {
  match patch.get(field) {
    None => Ok(None),
    Some(Value::Null) => Ok(Some(None)),
    Some(Value::String(value)) => Uuid::parse_str(value)
      .map(Some)
      .map(Some)
      .map_err(|_| (-32602, format!("invalid {field}"))),
    Some(_) => Err((-32602, format!("{field} must be a UUID string or null"))),
  }
}

pub(super) fn parse_optional_string_patch(
  patch: &serde_json::Map<String, Value>,
  field: &str,
) -> Result<Option<Option<String>>, (i32, String)> {
  match patch.get(field) {
    None => Ok(None),
    Some(Value::Null) => Ok(Some(None)),
    Some(Value::String(value)) => Ok(Some(Some(value.clone()))),
    Some(_) => Err((-32602, format!("{field} must be a string or null"))),
  }
}

pub(super) fn parse_optional_datetime_patch(
  patch: &serde_json::Map<String, Value>,
  field: &str,
) -> Result<Option<Option<DateTime<Utc>>>, (i32, String)> {
  match patch.get(field) {
    None => Ok(None),
    Some(Value::Null) => Ok(Some(None)),
    Some(Value::String(value)) => DateTime::parse_from_rfc3339(value)
      .map(|datetime| Some(Some(datetime.with_timezone(&Utc))))
      .map_err(|_| (-32602, format!("{field} must be an RFC3339 date-time"))),
    Some(_) => Err((-32602, format!("{field} must be an RFC3339 date-time or null"))),
  }
}

pub(super) fn parse_optional_date_patch(
  patch: &serde_json::Map<String, Value>,
  field: &str,
) -> Result<Option<Option<NaiveDate>>, (i32, String)> {
  match patch.get(field) {
    None => Ok(None),
    Some(Value::Null) => Ok(Some(None)),
    Some(Value::String(value)) => NaiveDate::parse_from_str(value, "%Y-%m-%d")
      .map(|date| Some(Some(date)))
      .map_err(|_| (-32602, format!("{field} must use YYYY-MM-DD"))),
    Some(_) => Err((-32602, format!("{field} must be a date string or null"))),
  }
}

pub(super) fn parse_audience_ids_patch(
  patch: &serde_json::Map<String, Value>,
) -> Result<Option<Vec<Uuid>>, (i32, String)> {
  match patch.get("audienceIds") {
    None | Some(Value::Null) => Ok(None),
    Some(Value::Array(values)) => values
      .iter()
      .map(|value| {
        value
          .as_str()
          .ok_or_else(|| (-32602, "audienceIds must contain UUID strings".to_string()))
          .and_then(|value| Uuid::parse_str(value).map_err(|_| (-32602, "invalid audienceIds".to_string())))
      })
      .collect::<Result<Vec<_>, _>>()
      .map(Some),
    Some(_) => Err((-32602, "audienceIds must be an array of UUID strings".to_string())),
  }
}

pub(super) fn document_services(state: &McpToolState) -> &dyn McpDocumentOperations {
  state.document_services.as_ref()
}

pub(super) async fn load_document_metadata(
  services: &dyn McpDocumentOperations,
  doc_id: Uuid,
  workspace_id: Uuid,
) -> Result<myoxus_domain::entities::DocumentMetadataProjection, (i32, String)> {
  services
    .projection(doc_id, workspace_id)
    .await
    .map_err(|e| (-32002, format!("document metadata load failed: {e}")))
}

pub(super) fn validation_json(validation: &DocumentMetadataValidation) -> Value {
  let mut value = serde_json::to_value(validation).unwrap_or_else(|_| json!({}));
  value["valid"] = json!(validation.valid());
  value
}

pub(super) fn document_metadata_domain_json(
  metadata: myoxus_domain::entities::DocumentMetadataProjection,
  external_id: &str,
) -> Value {
  let mut value = serde_json::to_value(metadata).unwrap_or_else(|_| json!({}));
  if let Some(object) = value.as_object_mut() {
    object.remove("doc_id");
    object.insert("externalId".to_string(), json!(external_id));
  }
  value
}
