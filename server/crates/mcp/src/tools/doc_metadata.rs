// SPDX-License-Identifier: AGPL-3.0-or-later
//! MCP document metadata get, validate, transition, and update handlers and patch parsers.

use chrono::{DateTime, NaiveDate, Utc};
use serde_json::{Value, json};
use uuid::Uuid;

use myoxus_application::doc::{DocumentCustomProperty, DocumentCustomPropertyValueType};
use myoxus_application::document_metadata::DocumentMetadataValidationService;
use myoxus_application::document_metadata::review::ReviewPlanningView;
use myoxus_application::document_metadata_policy::DocumentStatusTransitionRequest;
use myoxus_application::mcp::McpDocumentOperations;
use myoxus_application::mcp::phase4::{McpCustomPropertiesUpdateRequest, validate_okf_declarations_patch};
use myoxus_domain::entities::{DocumentMetadataPatch, DocumentMetadataValidation};
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use crate::auth::McpAuthContext;

use super::McpToolState;
use super::pages::{map_phase4_error, phase4_services};
use super::shared::{
  assert_doc_permission, assert_workspace_permission, begin_mcp_idempotency_with_payload, check_workspace_membership,
  finish_or_abort_mcp_write, mcp_json_response, optional_mcp_write, parse_uuid, require_mcp_scope, required_string,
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

// ─── MCP-FC-15: Taxonomy Catalog, Custom Properties & Review Planning ────────

pub(super) async fn document_metadata_catalog_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;

  let catalog = phase4_services(state)?
    .metadata_catalog(auth.user_id, workspace_id)
    .await
    .map_err(map_phase4_error)?;

  let payload = serde_json::to_value(&catalog)
    .map_err(|_| (-32002, "document_metadata_catalog_get serialization failed".to_string()))?;
  Ok(mcp_json_response(payload))
}

pub(super) async fn doc_custom_properties_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Read).await?;

  let result = phase4_services(state)?
    .custom_properties_get(auth.user_id, workspace_id, doc_id)
    .await
    .map_err(map_phase4_error)?;

  let payload = serde_json::to_value(&result)
    .map_err(|_| (-32002, "doc_custom_properties_get serialization failed".to_string()))?;
  Ok(mcp_json_response(payload))
}

pub(super) async fn doc_custom_properties_update(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::PropertiesUpdate).await?;

  let aliases = match params.get("aliases") {
    None => None,
    Some(Value::Array(items)) => Some(
      items
        .iter()
        .map(|item| {
          item
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| (-32602, "aliases must contain strings".to_string()))
        })
        .collect::<Result<Vec<_>, _>>()?,
    ),
    Some(_) => return Err((-32602, "aliases must be an array of strings".to_string())),
  };

  let properties = match params.get("properties") {
    None => None,
    Some(Value::Array(items)) => Some(
      items
        .iter()
        .map(parse_custom_property_input)
        .collect::<Result<Vec<_>, _>>()?,
    ),
    Some(_) => {
      return Err((
        -32602,
        "properties must be an array of custom property objects".to_string(),
      ));
    }
  };

  let okf_declarations = match params.get("okf_declarations") {
    None => None,
    Some(Value::Object(map)) => {
      validate_okf_declarations_patch(map).map_err(map_phase4_error)?;
      Some(map.clone())
    }
    Some(_) => return Err((-32602, "okf_declarations must be an object".to_string())),
  };

  let replace_okf_declarations = match params.get("replace_okf_declarations") {
    None | Some(Value::Null) => false,
    Some(Value::Bool(flag)) => *flag,
    Some(_) => return Err((-32602, "replace_okf_declarations must be a boolean".to_string())),
  };

  if aliases.is_none() && properties.is_none() && okf_declarations.is_none() {
    return Err((
      -32602,
      "at least one of aliases, properties, or okf_declarations is required".to_string(),
    ));
  }

  let semantic = json!({
    "workspace_id": workspace_id,
    "external_id": resolved.external_id,
    "aliases": aliases,
    "properties": properties,
    "okf_declarations": okf_declarations,
    "replace_okf_declarations": replace_okf_declarations,
  });

  let guard =
    match begin_mcp_idempotency_with_payload("doc_custom_properties_update", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let services = phase4_services(state)?;
  let outcome = async {
    let updated = services
      .custom_properties_update(McpCustomPropertiesUpdateRequest {
        user_id: auth.user_id,
        workspace_id,
        doc_id,
        aliases,
        properties,
        okf_declarations,
        replace_okf_declarations,
      })
      .await
      .map_err(map_phase4_error)?;

    let payload = serde_json::to_value(&updated)
      .map_err(|_| (-32002, "doc_custom_properties_update serialization failed".to_string()))?;
    Ok(with_internal_document_identity(mcp_json_response(payload), doc_id))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

pub(super) async fn doc_review_planning_get(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "read:docs")?;
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::Read).await?;

  let view = phase4_services(state)?
    .review_planning_get(auth.user_id, workspace_id, doc_id)
    .await
    .map_err(map_phase4_error)?;

  Ok(mcp_json_response(review_planning_json(&resolved.external_id, view)))
}

pub(super) async fn doc_review_planning_configure(
  params: &Value,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<Value, (i32, String)> {
  require_mcp_scope(auth, "write:docs")?;
  const ALLOWED_ARGS: &[&str] = &[
    "workspace_id",
    "external_id",
    "enabled",
    "expected_metadata_revision",
    "lead_days",
    "renewal_interval",
    "renew_valid_until",
    "destination_database_id",
    "reviewer_override_id",
    "auto_transition_status",
    "auto_version_on_approval",
    "create_handover_task",
    "idempotency_key",
  ];
  let obj = params
    .as_object()
    .ok_or_else(|| (-32602, "parameters must be a JSON object".to_string()))?;
  if let Some(unknown) = obj.keys().find(|key| !ALLOWED_ARGS.contains(&key.as_str())) {
    return Err((
      -32602,
      format!("Unknown parameter for doc_review_planning_configure: {unknown}"),
    ));
  }
  let workspace_id = parse_uuid(params, "workspace_id")?;
  check_workspace_membership(&state.workspace_service, auth.user_id, workspace_id).await?;
  let external_id = required_string(params, "external_id")?;
  let resolved = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &external_id).await?;
  let doc_id = resolved.internal_id;
  resolve_doc_in_workspace(&state.doc_service, workspace_id, doc_id).await?;
  assert_doc_permission(state, auth.user_id, workspace_id, doc_id, DocAction::PropertiesUpdate).await?;

  let enabled = params
    .get("enabled")
    .and_then(Value::as_bool)
    .ok_or_else(|| (-32602, "Missing required boolean parameter: enabled".to_string()))?;
  let expected_metadata_revision = params
    .get("expected_metadata_revision")
    .and_then(Value::as_i64)
    .filter(|rev| *rev >= 0)
    .ok_or_else(|| {
      (
        -32602,
        "Missing or invalid required parameter: expected_metadata_revision (must be integer >= 0)".to_string(),
      )
    })?;
  let lead_days = match params.get("lead_days") {
    None | Some(Value::Null) => None,
    Some(value) => Some(
      value
        .as_u64()
        .and_then(|v| u32::try_from(v).ok())
        .filter(|v| (1..=90).contains(v))
        .ok_or_else(|| (-32602, "lead_days must be an integer between 1 and 90".to_string()))?,
    ),
  };
  let renewal_interval = match params.get("renewal_interval") {
    None | Some(Value::Null) => None,
    Some(Value::Object(obj)) => {
      if let Some(unknown) = obj.keys().find(|key| !matches!(key.as_str(), "amount" | "unit")) {
        return Err((-32602, format!("Unknown field in renewal_interval: {unknown}")));
      }
      let amount = obj
        .get("amount")
        .and_then(Value::as_u64)
        .and_then(|v| u32::try_from(v).ok())
        .and_then(std::num::NonZeroU32::new)
        .filter(|v| v.get() <= 3650)
        .ok_or_else(|| (-32602, "renewal_interval.amount must be between 1 and 3650".to_string()))?;
      let unit = match obj.get("unit").and_then(Value::as_str) {
        Some("days") => myoxus_domain::scheduling::RelativeUnit::Days,
        Some("weeks") => myoxus_domain::scheduling::RelativeUnit::Weeks,
        Some("months") => myoxus_domain::scheduling::RelativeUnit::Months,
        _ => {
          return Err((
            -32602,
            "renewal_interval.unit must be days, weeks, or months".to_string(),
          ));
        }
      };
      Some(myoxus_domain::scheduling::RelativeInterval { amount, unit })
    }
    Some(_) => return Err((-32602, "renewal_interval must be an object or null".to_string())),
  };
  let parse_opt_bool = |key: &str| -> Result<Option<bool>, (i32, String)> {
    match params.get(key) {
      None | Some(Value::Null) => Ok(None),
      Some(Value::Bool(b)) => Ok(Some(*b)),
      Some(_) => Err((-32602, format!("{key} must be a boolean or null"))),
    }
  };
  let parse_opt_uuid = |key: &str| -> Result<Option<Uuid>, (i32, String)> {
    match params.get(key) {
      None | Some(Value::Null) => Ok(None),
      Some(Value::String(s)) => Uuid::parse_str(s)
        .map(Some)
        .map_err(|_| (-32602, format!("{key} must be a valid UUID"))),
      Some(_) => Err((-32602, format!("{key} must be a UUID string or null"))),
    }
  };
  let renew_valid_until = parse_opt_bool("renew_valid_until")?;
  let destination_database_id = parse_opt_uuid("destination_database_id")?;
  let reviewer_override_id = parse_opt_uuid("reviewer_override_id")?;
  let auto_transition_status = parse_opt_bool("auto_transition_status")?;
  let auto_version_on_approval = parse_opt_bool("auto_version_on_approval")?;
  let create_handover_task = parse_opt_bool("create_handover_task")?;

  let semantic = json!({
    "workspace_id": workspace_id,
    "external_id": resolved.external_id,
    "enabled": enabled,
    "expected_metadata_revision": expected_metadata_revision,
    "lead_days": lead_days,
    "renewal_interval": renewal_interval.map(|i| json!({
      "amount": i.amount.get(),
      "unit": match i.unit {
        myoxus_domain::scheduling::RelativeUnit::Days => "days",
        myoxus_domain::scheduling::RelativeUnit::Weeks => "weeks",
        myoxus_domain::scheduling::RelativeUnit::Months => "months",
      }
    })),
    "renew_valid_until": renew_valid_until,
    "destination_database_id": destination_database_id,
    "reviewer_override_id": reviewer_override_id,
    "auto_transition_status": auto_transition_status,
    "auto_version_on_approval": auto_version_on_approval,
    "create_handover_task": create_handover_task,
  });

  let guard =
    match begin_mcp_idempotency_with_payload("doc_review_planning_configure", params, Some(&semantic), auth, state)
      .await?
    {
      Ok(guard) => guard,
      Err(response) => return Ok(response),
    };

  let services = phase4_services(state)?;
  let options = myoxus_application::document_metadata::review::ReviewPlanningConfigInput {
    lead_days,
    renewal_interval,
    renew_valid_until,
    destination_database_id,
    reviewer_override_id,
    auto_transition_status,
    auto_version_on_approval,
    create_handover_task,
  };
  let outcome = async {
    let view = services
      .review_planning_configure(
        auth.user_id,
        workspace_id,
        doc_id,
        enabled,
        expected_metadata_revision,
        options,
      )
      .await
      .map_err(map_phase4_error)?;
    Ok(with_internal_document_identity(
      mcp_json_response(review_planning_json(&resolved.external_id, view)),
      doc_id,
    ))
  }
  .await;

  finish_or_abort_mcp_write(guard, state, auth, outcome).await
}

fn parse_custom_property_input(value: &Value) -> Result<DocumentCustomProperty, (i32, String)> {
  let obj = value
    .as_object()
    .ok_or_else(|| (-32602, "each custom property must be an object".to_string()))?;
  for field in obj.keys() {
    if !matches!(
      field.as_str(),
      "key" | "valueType" | "textValue" | "numberValue" | "boolValue" | "dateValue" | "listValues"
    ) {
      return Err((-32602, format!("unknown custom property field: {field}")));
    }
  }
  let key = obj
    .get("key")
    .and_then(Value::as_str)
    .ok_or_else(|| (-32602, "custom property requires string 'key'".to_string()))?
    .to_string();
  let value_type = match obj.get("valueType").and_then(Value::as_str) {
    Some("text") => DocumentCustomPropertyValueType::Text,
    Some("number") => DocumentCustomPropertyValueType::Number,
    Some("checkbox") => DocumentCustomPropertyValueType::Checkbox,
    Some("date") => DocumentCustomPropertyValueType::Date,
    Some("list") => DocumentCustomPropertyValueType::List,
    _ => {
      return Err((
        -32602,
        "custom property 'valueType' must be one of: text, number, checkbox, date, list".to_string(),
      ));
    }
  };
  let text_value = match obj.get("textValue") {
    None | Some(Value::Null) => None,
    Some(Value::String(s)) => Some(s.clone()),
    Some(_) => return Err((-32602, "textValue must be a string or null".to_string())),
  };
  let number_value = match obj.get("numberValue") {
    None | Some(Value::Null) => None,
    Some(v) => Some(
      v.as_f64()
        .filter(|n| n.is_finite())
        .ok_or_else(|| (-32602, "numberValue must be a finite number or null".to_string()))?,
    ),
  };
  let bool_value = match obj.get("boolValue") {
    None | Some(Value::Null) => None,
    Some(Value::Bool(b)) => Some(*b),
    Some(_) => return Err((-32602, "boolValue must be a boolean or null".to_string())),
  };
  let date_value = match obj.get("dateValue") {
    None | Some(Value::Null) => None,
    Some(Value::String(s)) => Some(s.clone()),
    Some(_) => return Err((-32602, "dateValue must be a YYYY-MM-DD string or null".to_string())),
  };
  let list_values = match obj.get("listValues") {
    None | Some(Value::Null) => Vec::new(),
    Some(Value::Array(items)) => items
      .iter()
      .map(|item| {
        item
          .as_str()
          .map(str::to_owned)
          .ok_or_else(|| (-32602, "listValues must contain strings".to_string()))
      })
      .collect::<Result<Vec<_>, _>>()?,
    Some(_) => return Err((-32602, "listValues must be an array of strings".to_string())),
  };
  Ok(DocumentCustomProperty {
    key,
    value_type,
    text_value,
    number_value,
    bool_value,
    date_value,
    list_values,
  })
}

fn review_planning_json(external_id: &str, view: ReviewPlanningView) -> Value {
  let renewal_interval = view.renewal_interval.map(|interval| {
    json!({
      "amount": interval.amount.get(),
      "unit": match interval.unit {
        myoxus_domain::scheduling::RelativeUnit::Days => "days",
        myoxus_domain::scheduling::RelativeUnit::Weeks => "weeks",
        myoxus_domain::scheduling::RelativeUnit::Months => "months",
      }
    })
  });
  json!({
    "externalId": external_id,
    "enabled": view.enabled,
    "metadataRevision": view.metadata_revision,
    "responsibleId": view.responsible_id.map(|id| id.to_string()),
    "sourceDeadline": view.source_deadline.map(|dt| dt.to_rfc3339()),
    "nextStart": view.next_start.map(|dt| dt.to_rfc3339()),
    "processDeadline": view.process_deadline.map(|dt| dt.to_rfc3339()),
    "zone": view.zone,
    "leadDays": view.lead_days,
    "renewalInterval": renewal_interval,
    "renewValidUntil": view.renew_valid_until,
    "destinationDatabaseId": view.destination_database_id.map(|id| id.to_string()),
    "reviewerOverrideId": view.reviewer_override_id.map(|id| id.to_string()),
    "autoTransitionStatus": view.auto_transition_status,
    "autoVersionOnApproval": view.auto_version_on_approval,
    "createHandoverTask": view.create_handover_task,
    "ready": view.ready,
    "blockedReason": view.blocked_reason,
    "runId": view.run_id.map(|id| id.to_string()),
  })
}
