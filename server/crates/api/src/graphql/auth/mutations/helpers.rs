// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared input-normalization, rate-limit, audit, and mail helpers for auth mutations.

use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use async_graphql::{Context, ID, MaybeUndefined, Result};
use tracing::{instrument, warn};
use uuid::Uuid;

use myoxus_application::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_application::auth::AuthError;
use myoxus_application::doc::{
  PermanentDeleteDocumentResult as AppPermanentDeleteDocumentResult, PermanentDeleteStatus as AppPermanentDeleteStatus,
  PermanentDeleteSummary,
};
use myoxus_domain::repositories::CalendarEventSourceAnchor;

use crate::graphql::utils::{map_gql_error, require_session};
use crate::state::ApiState;

use super::super::{
  DeleteDocumentPermanentlyResultType, DeleteDocumentPermanentlyStatusType, DeleteDocumentsPermanentlyPayload,
  HotkeyOverrideInput, TemplateCatalogViewInput, WorkbenchToolLayoutInput, WorkspaceDashboardLayoutInput,
  WorkspaceDocumentMetadataVisibilityInput,
};

pub(super) const EMAIL_RATE_LIMIT_SECONDS: u64 = 60;

pub(super) fn email_rate_limit_key(user_id: Uuid, mutation: &'static str) -> String {
  format!("auth:email-mutation-cooldown:{mutation}:{user_id}")
}

pub(super) fn email_rate_limit_error(remaining_seconds: u64) -> async_graphql::Error {
  async_graphql::Error::new(format!(
    "Too many requests. Please wait {remaining_seconds} seconds before retrying."
  ))
}

/// Enforce the existing per-user, per-mutation cooldown across every API node.
///
/// Redis is a required startup dependency. Coordination failures therefore
/// fail closed with the existing user-facing rate-limit contract rather than
/// allowing an email side effect from an uncoordinated node.
pub(super) async fn check_email_rate_limit(state: &ApiState, user_id: Uuid, mutation: &'static str) -> Result<()> {
  let key = email_rate_limit_key(user_id, mutation);
  match state
    .redis_port()
    .setnx_string(&key, "1", Some(EMAIL_RATE_LIMIT_SECONDS))
    .await
  {
    Ok(true) => Ok(()),
    Ok(false) => {
      let remaining_seconds = match state.redis_port().ttl_seconds(&key).await {
        Ok(Some(ttl)) => ttl.max(1),
        Ok(None) => EMAIL_RATE_LIMIT_SECONDS,
        Err(error) => {
          warn!(
            user_id = %user_id,
            mutation,
            error = %error,
            "email mutation cooldown TTL unavailable; rejecting conservatively"
          );
          EMAIL_RATE_LIMIT_SECONDS
        }
      };
      Err(email_rate_limit_error(remaining_seconds))
    }
    Err(error) => {
      warn!(
        user_id = %user_id,
        mutation,
        error = %error,
        "email mutation cooldown unavailable; rejecting conservatively"
      );
      Err(email_rate_limit_error(EMAIL_RATE_LIMIT_SECONDS))
    }
  }
}

pub(super) fn map_delete_status(status: AppPermanentDeleteStatus) -> DeleteDocumentPermanentlyStatusType {
  match status {
    AppPermanentDeleteStatus::Deleted => DeleteDocumentPermanentlyStatusType::Deleted,
    AppPermanentDeleteStatus::NotFound => DeleteDocumentPermanentlyStatusType::NotFound,
    AppPermanentDeleteStatus::Forbidden => DeleteDocumentPermanentlyStatusType::Forbidden,
    AppPermanentDeleteStatus::AlreadyDeleted => DeleteDocumentPermanentlyStatusType::AlreadyDeleted,
    AppPermanentDeleteStatus::NotTrashed => DeleteDocumentPermanentlyStatusType::NotTrashed,
    AppPermanentDeleteStatus::Failed => DeleteDocumentPermanentlyStatusType::Failed,
  }
}

pub(super) fn map_delete_document_result(
  result: AppPermanentDeleteDocumentResult,
) -> DeleteDocumentPermanentlyResultType {
  DeleteDocumentPermanentlyResultType {
    client_doc_id: result.client_doc_id,
    resolved_doc_id: result.resolved_doc_id.map(|id| ID(id.to_string())),
    title: result.title,
    status: map_delete_status(result.status),
    reason: result.reason,
  }
}

pub(super) fn map_delete_summary(summary: PermanentDeleteSummary) -> DeleteDocumentsPermanentlyPayload {
  DeleteDocumentsPermanentlyPayload {
    requested: summary.requested as i32,
    deleted: summary.deleted as i32,
    not_found: summary.not_found as i32,
    forbidden: summary.forbidden as i32,
    already_deleted: summary.already_deleted as i32,
    not_trashed: summary.not_trashed as i32,
    failed: summary.failed as i32,
    root_meta_removed: summary.root_meta_removed as i32,
    documents: summary.documents.into_iter().map(map_delete_document_result).collect(),
  }
}

pub(super) fn workspace_import_service(
  state: &Arc<ApiState>,
) -> Result<Arc<myoxus_application::workspace_import::WorkspaceImportService>> {
  state
    .workspace_import_service()
    .ok_or_else(|| async_graphql::Error::new("workspace import service is not configured"))
}

pub(super) fn parse_workspace_import_id(value: &ID) -> Result<Uuid> {
  Uuid::parse_str(value.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace import id".to_string())))
}

pub(super) fn map_workspace_import_result(
  record: myoxus_domain::workspace_import::WorkspaceImportRecord,
) -> Result<super::super::WorkspaceImportType> {
  super::super::map_workspace_import(record)
    .map_err(|_| async_graphql::Error::new("workspace import projection is invalid"))
}

pub(super) fn validate_workspace_import_manifest(
  source_size_bytes: i64,
  source_hash: &str,
  parts: &[super::super::WorkspaceImportPartManifestInput],
  max_upload_bytes: u64,
) -> myoxus_application::auth::AuthResult<()> {
  let part_bytes = myoxus_application::workspace_import::WORKSPACE_IMPORT_PART_BYTES as i64;
  if source_size_bytes < 1
    || source_size_bytes as u64 > max_upload_bytes
    || source_hash.len() != 64
    || !source_hash
      .bytes()
      .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
  {
    return Err(AuthError::InvalidInput(
      "workspace import source manifest is invalid".to_string(),
    ));
  }
  let expected_count = ((source_size_bytes + part_bytes - 1) / part_bytes) as usize;
  if parts.len() != expected_count {
    return Err(AuthError::InvalidInput(
      "workspace import part manifest is not contiguous".to_string(),
    ));
  }
  for (index, part) in parts.iter().enumerate() {
    let expected_size = (source_size_bytes - index as i64 * part_bytes).min(part_bytes);
    if part.part_number != index as i32 + 1
      || part.size_bytes != expected_size
      || part.content_hash.len() != 64
      || !part
        .content_hash
        .bytes()
        .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
    {
      return Err(AuthError::InvalidInput(
        "workspace import part manifest is invalid".to_string(),
      ));
    }
  }
  Ok(())
}

pub(super) async fn record_permanent_delete_audit(
  state: &ApiState,
  actor_user_id: Uuid,
  actor_label: Option<String>,
  workspace_id: Uuid,
  mode: &'static str,
  summary: &PermanentDeleteSummary,
) {
  let target = if summary.documents.len() == 1 {
    summary
      .documents
      .first()
      .and_then(|doc| doc.resolved_doc_id)
      .map(|doc_id| AuditTarget::entity("document", doc_id, None::<String>))
      .unwrap_or_else(|| AuditTarget::entity("workspace", workspace_id, None::<String>))
  } else {
    AuditTarget::entity("workspace", workspace_id, None::<String>)
  };

  let mut event = AuditEvent::mutation(
    "document.delete_permanent",
    AuditCategory::Document,
    Some(target),
    AuditActor::user(actor_user_id, actor_label),
    Some(serde_json::json!({
      "requested": summary.requested,
      "rootMetaRemoved": summary.root_meta_removed,
    })),
    None,
  );
  event.metadata = Some(serde_json::json!({
    "workspaceId": workspace_id,
    "mode": mode,
    "deleted": summary.deleted,
    "notFound": summary.not_found,
    "forbidden": summary.forbidden,
    "alreadyDeleted": summary.already_deleted,
    "failed": summary.failed,
  }));
  state.audit_recorder().record(event).await;
}

pub(super) fn source_anchor_from_input(
  block_id: Option<String>,
  start_offset: Option<i32>,
  end_offset: Option<i32>,
  kind: Option<String>,
) -> Result<Option<CalendarEventSourceAnchor>> {
  let block_id = block_id
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(str::to_string);
  let kind = kind
    .as_deref()
    .map(str::trim)
    .filter(|value| !value.is_empty())
    .map(str::to_string);
  if let Some(value) = start_offset
    && value < 0
  {
    return Err(map_gql_error(AuthError::InvalidInput(
      "sourceStartOffset must be >= 0".to_string(),
    )));
  }
  if let Some(value) = end_offset
    && value < 0
  {
    return Err(map_gql_error(AuthError::InvalidInput(
      "sourceEndOffset must be >= 0".to_string(),
    )));
  }
  if let (Some(start), Some(end)) = (start_offset, end_offset)
    && end < start
  {
    return Err(map_gql_error(AuthError::InvalidInput(
      "sourceEndOffset must be >= sourceStartOffset".to_string(),
    )));
  }
  if let Some(kind) = kind.as_deref()
    && !matches!(kind, "document" | "block" | "text_range")
  {
    return Err(map_gql_error(AuthError::InvalidInput(
      "sourceKind must be document, block or text_range".to_string(),
    )));
  }
  if block_id.is_none() && start_offset.is_none() && end_offset.is_none() && kind.is_none() {
    return Ok(None);
  }
  Ok(Some(CalendarEventSourceAnchor {
    block_id,
    start_offset,
    end_offset,
    kind,
  }))
}

pub(super) fn optional_uuid_patch(
  value: MaybeUndefined<Option<String>>,
  field: &'static str,
) -> Result<Option<Option<Uuid>>> {
  match value {
    MaybeUndefined::Undefined => Ok(None),
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Ok(Some(None)),
    MaybeUndefined::Value(Some(value)) => {
      if value.trim().is_empty() {
        return Err(map_gql_error(AuthError::InvalidInput(format!(
          "{field} must be null or a UUID"
        ))));
      }
      Uuid::parse_str(&value)
        .map(|id| Some(Some(id)))
        .map_err(|_| map_gql_error(AuthError::InvalidInput(format!("invalid {field}"))))
    }
  }
}

pub(super) fn optional_string_patch(value: MaybeUndefined<Option<String>>) -> Option<Option<String>> {
  match value {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(value)) => Some(Some(value)),
  }
}

pub(super) fn assistance_mode_patch(
  value: MaybeUndefined<Option<super::super::AssistanceModeType>>,
) -> Option<Option<myoxus_application::auth::AssistanceMode>> {
  match value {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(value)) => Some(Some(value.into())),
  }
}

pub(super) fn scoped_assistance_mode(
  value: MaybeUndefined<Option<super::super::AssistanceModeType>>,
) -> Result<Option<myoxus_application::auth::AssistanceMode>> {
  assistance_mode_patch(value).ok_or_else(|| {
    map_gql_error(AuthError::InvalidInput(
      "scoped assistance mode must be supplied or null".into(),
    ))
  })
}

pub(super) fn assistance_scope_id(value: &ID) -> Result<Uuid> {
  Uuid::parse_str(value.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid assistance scope UUID".into())))
}

pub(super) fn source_external_id_input(
  source_external_id: MaybeUndefined<Option<String>>,
  legacy_source_doc_id: MaybeUndefined<Option<String>>,
) -> Result<MaybeUndefined<Option<String>>> {
  match (source_external_id, legacy_source_doc_id) {
    (MaybeUndefined::Undefined, MaybeUndefined::Undefined) => Ok(MaybeUndefined::Undefined),
    (MaybeUndefined::Undefined, legacy_source_doc_id) => Ok(legacy_source_doc_id),
    (source_external_id, MaybeUndefined::Undefined) => Ok(source_external_id),
    _ => Err(map_gql_error(AuthError::InvalidInput(
      "sourceExternalId and sourceDocId cannot be supplied together".to_string(),
    ))),
  }
}

pub(super) fn optional_i32_patch(value: MaybeUndefined<Option<i32>>) -> Option<Option<i32>> {
  match value {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(value)) => Some(Some(value)),
  }
}

pub(super) fn optional_bool_patch(value: MaybeUndefined<Option<bool>>) -> Option<Option<bool>> {
  match value {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(value)) => Some(Some(value)),
  }
}

type DocumentMetadataVisibilityByWorkspace = HashMap<Uuid, HashMap<String, bool>>;

pub(super) fn optional_document_metadata_visibility_patch(
  value: MaybeUndefined<Option<Vec<WorkspaceDocumentMetadataVisibilityInput>>>,
) -> Result<Option<Option<DocumentMetadataVisibilityByWorkspace>>> {
  let MaybeUndefined::Value(Some(workspaces)) = value else {
    return Ok(match value {
      MaybeUndefined::Undefined => None,
      MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
      MaybeUndefined::Value(Some(_)) => unreachable!(),
    });
  };
  let mut result = HashMap::new();
  for workspace in workspaces {
    let workspace_id = Uuid::parse_str(workspace.workspace_id.as_str())
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
    let mut fields = HashMap::new();
    for field in workspace.fields {
      if fields.insert(field.field, field.visible).is_some() {
        return Err(map_gql_error(AuthError::InvalidInput(
          "duplicate document metadata visibility field".to_string(),
        )));
      }
    }
    if result.insert(workspace_id, fields).is_some() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "duplicate document metadata visibility workspace".to_string(),
      )));
    }
  }
  Ok(Some(Some(result)))
}

pub(super) fn optional_template_catalog_views_patch(
  value: MaybeUndefined<Option<Vec<TemplateCatalogViewInput>>>,
) -> Result<Option<Option<HashMap<Uuid, String>>>> {
  let MaybeUndefined::Value(Some(views)) = value else {
    return Ok(match value {
      MaybeUndefined::Undefined => None,
      _ => Some(None),
    });
  };
  let mut result = HashMap::new();
  for entry in views {
    let id = Uuid::parse_str(entry.workspace_id.as_str())
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".into())))?;
    if result.insert(id, entry.view).is_some() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "duplicate templateCatalogViews workspace".into(),
      )));
    }
  }
  Ok(Some(Some(result)))
}

pub(super) type HotkeyOverridesPatch = Option<Option<BTreeMap<String, Option<String>>>>;

pub(super) fn optional_hotkey_overrides_patch(
  value: MaybeUndefined<Option<Vec<HotkeyOverrideInput>>>,
) -> Result<HotkeyOverridesPatch> {
  let MaybeUndefined::Value(Some(entries)) = value else {
    return Ok(match value {
      MaybeUndefined::Undefined => None,
      _ => Some(None),
    });
  };
  let mut result = BTreeMap::new();
  for entry in entries {
    if result.insert(entry.command_id, entry.binding).is_some() {
      return Err(map_gql_error(AuthError::InvalidInput(
        "duplicate hotkeyOverrides commandId".into(),
      )));
    }
  }
  Ok(Some(Some(result)))
}

pub(super) fn optional_workbench_tool_layouts_patch(
  value: MaybeUndefined<Option<Vec<WorkbenchToolLayoutInput>>>,
) -> Result<Option<Option<Vec<myoxus_application::auth::WorkbenchToolLayout>>>> {
  let MaybeUndefined::Value(Some(layouts)) = value else {
    return Ok(match value {
      MaybeUndefined::Undefined => None,
      MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
      MaybeUndefined::Value(Some(_)) => unreachable!(),
    });
  };
  layouts
    .into_iter()
    .map(|layout| {
      let workspace_id = Uuid::parse_str(layout.workspace_id.as_str())
        .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
      Ok(myoxus_application::auth::WorkbenchToolLayout {
        workspace_id,
        view_family: layout.view_family.into(),
        ordered_tool_ids: layout.ordered_tool_ids.into_iter().map(Into::into).collect(),
        visible_tool_ids: layout.visible_tool_ids.into_iter().map(Into::into).collect(),
        collapsed_tool_ids: layout.collapsed_tool_ids.into_iter().map(Into::into).collect(),
      })
    })
    .collect::<Result<Vec<_>>>()
    .map(|layouts| Some(Some(layouts)))
}

pub(super) fn optional_workspace_dashboard_layouts_patch(
  value: MaybeUndefined<Option<Vec<WorkspaceDashboardLayoutInput>>>,
) -> Result<Option<Option<Vec<myoxus_application::auth::WorkspaceDashboardLayout>>>> {
  let MaybeUndefined::Value(Some(layouts)) = value else {
    return Ok(match value {
      MaybeUndefined::Undefined => None,
      MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
      MaybeUndefined::Value(Some(_)) => unreachable!(),
    });
  };
  layouts
    .into_iter()
    .map(|layout| {
      let workspace_id = Uuid::parse_str(layout.workspace_id.as_str())
        .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
      Ok(myoxus_application::auth::WorkspaceDashboardLayout {
        workspace_id,
        ordered_dashlet_ids: layout.ordered_dashlet_ids.into_iter().map(Into::into).collect(),
        dashlet_sizes: layout
          .dashlet_sizes
          .into_iter()
          .map(
            |value| myoxus_application::auth::WorkspaceDashboardDashletSizeOverride {
              dashlet_id: value.dashlet_id.into(),
              size: value.size.into(),
            },
          )
          .collect(),
        favorites_sort: layout.favorites_sort.map(Into::into),
      })
    })
    .collect::<Result<Vec<_>>>()
    .map(|layouts| Some(Some(layouts)))
}

/// Enforce MIME policy on upload bytes, returning a GraphQL-compatible error on denial.
///
/// Reads MIME policy from the universal live configuration snapshot. Returns
/// `Ok(())` for Allow/Warn and `Err` for Deny.
pub(super) async fn enforce_mime_policy_gql(
  state: &ApiState,
  bytes: &[u8],
  file_name: &str,
  declared_mime: &str,
) -> Result<(), async_graphql::Error> {
  use myoxus_application::mime_policy::{MimePolicyDecision, detect_mime, evaluate_policy};
  use myoxus_infrastructure::mime_policy_config::{MimePolicyFallback, resolve_mime_policy_config};

  let effective = state.effective_config().await;
  let fallback = MimePolicyFallback {
    allowlist: &effective.base.git_sync.mime_allowlist_admin,
    blocklist: &effective.base.git_sync.mime_blocklist_admin,
    validation_mode: &effective.base.git_sync.mime_validation_mode,
  };
  let config = resolve_mime_policy_config(&effective.overrides.overrides, &fallback);

  let detection = detect_mime(bytes, file_name, declared_mime);
  let decision = evaluate_policy(&detection, &config);

  match decision {
    MimePolicyDecision::Allow | MimePolicyDecision::Warn { .. } => Ok(()),
    MimePolicyDecision::Deny { reason } => {
      warn!(
        file_name = file_name,
        effective_mime = %detection.effective_mime,
        confidence = %detection.confidence,
        reason = %reason,
        "MIME policy denied upload"
      );
      Err(map_gql_error(myoxus_application::auth::AuthError::InvalidInput(
        format!(
          "Upload denied: {} (detected MIME: {}, confidence: {})",
          reason, detection.effective_mime, detection.confidence
        ),
      )))
    }
  }
}

// append_query_params is defined in crate::graphql::config and re-exported via mod.rs.

pub(super) fn validate_callback_url(callback_url: &str, server_origin: &str) -> Result<(), async_graphql::Error> {
  let normalized_origin = server_origin.trim_end_matches('/');
  let normalized_callback = callback_url.trim();
  if let Some(rest) = normalized_callback.strip_prefix(normalized_origin) {
    // Ensure the match is at a path boundary (origin + "/" or origin + "?"),
    // not a prefix like "https://example.com.evil.com".
    if rest.is_empty() || rest.starts_with('/') || rest.starts_with('?') {
      return Ok(());
    }
  }
  warn!("callback URL rejected because it does not match the server origin");
  Err(map_gql_error(AuthError::InvalidInput(
    "callback_url must start with the server origin".to_string(),
  )))
}

#[instrument(skip_all)]
pub(super) async fn send_password_email(
  ctx: &Context<'_>,
  callback_url: Option<String>,
  email: Option<String>,
  template: myoxus_application::ports::MailTemplate,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  check_email_rate_limit(state.as_ref(), snapshot.user.id, "send_change_password_email").await?;

  if snapshot.user.email_verified_at.is_none() {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }

  let server_origin = state.effective_config().await.server_origin();
  let url = state
    .auth()
    .create_password_reset_link(snapshot.user.id, &server_origin, callback_url.as_deref())
    .await
    .map_err(map_gql_error)?;
  // SC-C-02: Always send to the authenticated user's own email.
  // Ignoring the `email` parameter prevents an attacker from redirecting
  // password-reset emails to an attacker-controlled address.
  if email.is_some() {
    tracing::warn!(
      user_id = %snapshot.user.id,
      "send_change_password_email: ignoring caller-supplied email, using authenticated user email"
    );
  }
  let mail = state
    .auth()
    .prepare_mail_for_user(
      Some(snapshot.user.id),
      &snapshot.user.email,
      template,
      serde_json::json!({"url":url.url}),
    )
    .await
    .map_err(map_gql_error)?;
  state
    .auth()
    .mailer
    .send_template(mail)
    .await
    .map_err(|e| map_gql_error(AuthError::Storage(e.to_string())))?;
  Ok(true)
}

#[cfg(test)]
mod email_rate_limit_tests {
  use super::*;
  use async_trait::async_trait;
  use myoxus_application::ports::{PortError, PortResult, RedisPort};
  use myoxus_infrastructure::redis::InMemoryRedisAdapter;

  fn test_config() -> crate::config::AppConfig {
    yaml_serde::from_str(
      r#"
server:
  port: 3001
  host: "127.0.0.1"
  origin: "http://localhost:3001"
  session_ttl: 3600
  session_ttr: 3600
database:
  url: "postgres://localhost/test"
redis:
  enabled: false
  url: null
  namespace: "myoxus"
mail:
  sender: "noreply@test.local"
  smtp_port: 587
storage:
  backend: "local"
  root: "./test-storage"
oauth:
  google_client_id: null
  google_client_secret: null
  github_client_id: null
  github_client_secret: null
"#,
    )
    .expect("test config must parse")
  }

  fn state_with_redis(redis: Arc<dyn RedisPort>) -> ApiState {
    ApiState::new(test_config()).with_redis_port(redis)
  }

  #[tokio::test]
  async fn email_rate_limit_is_shared_across_states_and_recovers_after_expiry() {
    let redis = Arc::new(InMemoryRedisAdapter::new("email-cooldown-test"));
    let redis_port: Arc<dyn RedisPort> = redis.clone();
    let state_a = state_with_redis(redis_port.clone());
    let state_b = state_with_redis(redis_port);
    let user_id = Uuid::new_v4();
    let mutation = "send_verify_email";

    check_email_rate_limit(&state_a, user_id, mutation)
      .await
      .expect("first node must acquire the cooldown");

    let rejection = check_email_rate_limit(&state_b, user_id, mutation)
      .await
      .expect_err("a second node must observe the shared cooldown");
    let remaining = rejection
      .message
      .strip_prefix("Too many requests. Please wait ")
      .and_then(|value| value.strip_suffix(" seconds before retrying."))
      .and_then(|value| value.parse::<u64>().ok())
      .expect("the established rate-limit message must contain the remaining TTL");
    assert!((1..=EMAIL_RATE_LIMIT_SECONDS).contains(&remaining));

    let key = email_rate_limit_key(user_id, mutation);
    assert!(
      redis.expire_key(&key, 1).await.expect("shorten test TTL"),
      "the shared key must exist"
    );
    tokio::time::sleep(std::time::Duration::from_millis(1_100)).await;

    check_email_rate_limit(&state_b, user_id, mutation)
      .await
      .expect("another node must acquire after expiry");
    check_email_rate_limit(&state_b, user_id, "send_change_email")
      .await
      .expect("different mutations retain independent cooldowns");
  }

  struct FailingRedis;

  #[async_trait]
  impl RedisPort for FailingRedis {
    async fn get_string(&self, _key: &str) -> PortResult<Option<String>> {
      Err(PortError::Transport("scripted unavailable Redis".to_string()))
    }

    async fn set_string(&self, _key: &str, _value: &str, _ttl_seconds: Option<u64>) -> PortResult<()> {
      Err(PortError::Transport("scripted unavailable Redis".to_string()))
    }

    async fn delete_key(&self, _key: &str) -> PortResult<()> {
      Err(PortError::Transport("scripted unavailable Redis".to_string()))
    }

    async fn setnx_string(&self, _key: &str, _value: &str, _ttl_seconds: Option<u64>) -> PortResult<bool> {
      Err(PortError::Transport("scripted unavailable Redis".to_string()))
    }
  }

  #[tokio::test]
  async fn email_rate_limit_fails_closed_when_redis_is_unavailable() {
    let state = state_with_redis(Arc::new(FailingRedis));

    let rejection = check_email_rate_limit(&state, Uuid::new_v4(), "send_change_password_email")
      .await
      .expect_err("an uncoordinated node must not reach the mail side effect");

    assert_eq!(
      rejection.message,
      "Too many requests. Please wait 60 seconds before retrying."
    );
  }
}
