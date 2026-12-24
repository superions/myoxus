// SPDX-License-Identifier: AGPL-3.0-or-later
//! SCIM 2.0 (RFC 7643 / RFC 7644) User & Group provisioning service.
//!
//! Owns bearer-token lifecycle, RFC resource mapping, filter/pagination
//! semantics, and orchestrates existing domain owners (`AdminUserService`,
//! `OrganizationUnitLifecycleService`, `OrganizationUnitMemberRepository`)
//! without duplicating account-suspension or OU-membership logic.

pub mod filter;

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use async_trait::async_trait;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};
use chrono::{DateTime, Utc};
use rand::RngCore;
use rand::rngs::OsRng;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use thiserror::Error;
use tracing::{instrument, warn};
use uuid::Uuid;

use myoxus_domain::audit::{AuditActor, AuditCategory, AuditEvent, AuditTarget};
use myoxus_domain::entities::{
  AccountStatus, OrganizationUnit, OrganizationUnitMember, OrganizationUnitMemberSource, OrganizationUnitRole,
  OrganizationUnitStatus,
};
use myoxus_domain::ids::{OrganizationUnitId, UserId};
use myoxus_domain::repositories::{
  OrganizationRepository, OrganizationUnitMemberRepository, OrganizationUnitRepository, OrganizationUnitTypeRepository,
};

use crate::admin::{AdminUserCreationError, AdminUserProfile, AdminUserService};
use crate::audit::AuditRecorder;
use crate::auth::{AuthError, UpdateAuthUser};
use crate::organization::{OrganizationUnitLifecycleError, OrganizationUnitLifecycleService};

use self::filter::{evaluate_filter, parse_filter};

pub const SCIM_SCHEMA_USER: &str = "urn:ietf:params:scim:schemas:core:2.0:User";
pub const SCIM_SCHEMA_GROUP: &str = "urn:ietf:params:scim:schemas:core:2.0:Group";
pub const SCIM_SCHEMA_LIST_RESPONSE: &str = "urn:ietf:params:scim:api:messages:2.0:ListResponse";
pub const SCIM_SCHEMA_PATCH_OP: &str = "urn:ietf:params:scim:api:messages:2.0:PatchOp";
pub const SCIM_SCHEMA_ERROR: &str = "urn:ietf:params:scim:api:messages:2.0:Error";
pub const SCIM_SCHEMA_SERVICE_PROVIDER_CONFIG: &str = "urn:ietf:params:scim:schemas:core:2.0:ServiceProviderConfig";
pub const SCIM_SCHEMA_RESOURCE_TYPE: &str = "urn:ietf:params:scim:schemas:core:2.0:ResourceType";
pub const SCIM_SCHEMA_SCHEMA: &str = "urn:ietf:params:scim:schemas:core:2.0:Schema";

const DEFAULT_PAGE_COUNT: usize = 100;
const MAX_PAGE_COUNT: usize = 200;
const DEFAULT_SCIM_GROUP_MAX_MEMBERS: i32 = 1000;
const DEFAULT_ORG_KEY: &str = "myoxus";
const SCIM_TOKEN_PREFIX: &str = "scim_";

/// Persisted SCIM bearer token metadata (never includes raw token).
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ScimTokenRecord {
  pub id: Uuid,
  pub label: String,
  pub token_prefix: String,
  #[serde(skip_serializing)]
  pub token_hash: String,
  pub created_by: Option<Uuid>,
  pub created_at: DateTime<Utc>,
  pub last_used_at: Option<DateTime<Utc>>,
  pub revoked_at: Option<DateTime<Utc>>,
}

impl ScimTokenRecord {
  pub fn is_active(&self) -> bool {
    self.revoked_at.is_none()
  }
}

/// One-time creation/rotation response carrying the plaintext bearer token.
#[derive(Debug, Clone)]
pub struct ScimTokenCreated {
  pub token: ScimTokenRecord,
  pub plaintext_token: String,
}

#[derive(Debug, Clone)]
pub struct ScimUserMapping {
  pub id: Uuid,
  pub external_id: String,
  pub user_id: Uuid,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Clone)]
pub struct ScimGroupMapping {
  pub id: Uuid,
  pub external_id: Option<String>,
  pub organization_unit_id: OrganizationUnitId,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(Debug, Error)]
pub enum ScimError {
  #[error("SCIM provisioning is disabled")]
  Disabled,
  #[error("invalid or revoked SCIM bearer token")]
  Unauthorized,
  #[error("invalid SCIM request: {0}")]
  InvalidValue(String),
  #[error("invalid SCIM filter: {0}")]
  InvalidFilter(String),
  #[error("SCIM resource not found: {0}")]
  NotFound(String),
  #[error("SCIM uniqueness conflict: {0}")]
  Conflict(String),
  #[error("SCIM storage error: {0}")]
  Internal(String),
}

impl ScimError {
  pub fn http_status(&self) -> u16 {
    match self {
      Self::Disabled => 404,
      Self::Unauthorized => 401,
      Self::InvalidValue(_) | Self::InvalidFilter(_) => 400,
      Self::NotFound(_) => 404,
      Self::Conflict(_) => 409,
      Self::Internal(_) => 500,
    }
  }

  pub fn scim_type(&self) -> Option<&'static str> {
    match self {
      Self::InvalidValue(_) => Some("invalidValue"),
      Self::InvalidFilter(_) => Some("invalidFilter"),
      Self::Conflict(_) => Some("uniqueness"),
      _ => None,
    }
  }

  /// Serialize into an RFC 7644 §3.12 Error JSON payload.
  pub fn to_scim_json(&self) -> Value {
    let mut obj = serde_json::Map::new();
    obj.insert("schemas".to_string(), json!([SCIM_SCHEMA_ERROR]));
    obj.insert("status".to_string(), json!(self.http_status().to_string()));
    if let Some(scim_type) = self.scim_type() {
      obj.insert("scimType".to_string(), json!(scim_type));
    }
    obj.insert("detail".to_string(), json!(self.to_string()));
    Value::Object(obj)
  }
}

/// Persistence port for SCIM bearer tokens and external-ID mappings.
#[async_trait]
pub trait ScimStore: Send + Sync {
  async fn create_token(
    &self,
    label: &str,
    token_prefix: &str,
    token_hash: &str,
    created_by: Option<Uuid>,
  ) -> Result<ScimTokenRecord, ScimError>;

  async fn list_tokens(&self) -> Result<Vec<ScimTokenRecord>, ScimError>;

  async fn get_token_by_id(&self, id: Uuid) -> Result<Option<ScimTokenRecord>, ScimError>;

  async fn get_token_by_hash(&self, token_hash: &str) -> Result<Option<ScimTokenRecord>, ScimError>;

  async fn touch_token_last_used(&self, id: Uuid, at: DateTime<Utc>) -> Result<(), ScimError>;

  async fn revoke_token(&self, id: Uuid, at: DateTime<Utc>) -> Result<Option<ScimTokenRecord>, ScimError>;

  async fn get_user_mapping_by_external_id(&self, external_id: &str) -> Result<Option<ScimUserMapping>, ScimError>;

  async fn get_user_mapping_by_user_id(&self, user_id: Uuid) -> Result<Option<ScimUserMapping>, ScimError>;

  async fn upsert_user_mapping(&self, user_id: Uuid, external_id: &str) -> Result<ScimUserMapping, ScimError>;

  async fn list_user_mappings_by_user_ids(&self, user_ids: &[Uuid]) -> Result<Vec<ScimUserMapping>, ScimError>;

  async fn get_group_mapping_by_external_id(&self, external_id: &str) -> Result<Option<ScimGroupMapping>, ScimError>;

  async fn get_group_mapping_by_unit_id(
    &self,
    unit_id: OrganizationUnitId,
  ) -> Result<Option<ScimGroupMapping>, ScimError>;

  async fn upsert_group_mapping(
    &self,
    unit_id: OrganizationUnitId,
    external_id: Option<&str>,
  ) -> Result<ScimGroupMapping, ScimError>;

  async fn delete_group_mapping_by_unit_id(&self, unit_id: OrganizationUnitId) -> Result<(), ScimError>;

  async fn list_group_mappings_by_unit_ids(
    &self,
    unit_ids: &[OrganizationUnitId],
  ) -> Result<Vec<ScimGroupMapping>, ScimError>;
}

// ─── RFC 7643/7644 Request Payloads ──────────────────────────────────────────

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimListQuery {
  pub filter: Option<String>,
  pub start_index: Option<usize>,
  pub count: Option<usize>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimNameInput {
  pub formatted: Option<String>,
  pub given_name: Option<String>,
  pub family_name: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimEmailInput {
  pub value: String,
  #[serde(rename = "type")]
  pub email_type: Option<String>,
  pub primary: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimUserUpsertRequest {
  pub external_id: Option<String>,
  pub user_name: Option<String>,
  pub display_name: Option<String>,
  pub name: Option<ScimNameInput>,
  pub emails: Option<Vec<ScimEmailInput>>,
  pub active: Option<bool>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimGroupMemberInput {
  pub value: String,
  pub display: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScimGroupUpsertRequest {
  pub external_id: Option<String>,
  pub display_name: String,
  pub members: Option<Vec<ScimGroupMemberInput>>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimPatchRequest {
  #[serde(default)]
  pub schemas: Vec<String>,
  #[serde(rename = "Operations", alias = "operations", default)]
  pub operations: Vec<ScimPatchOperation>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct ScimPatchOperation {
  pub op: String,
  pub path: Option<String>,
  pub value: Option<Value>,
}

// ─── Service Implementation ──────────────────────────────────────────────────

#[derive(Clone)]
pub struct ScimProvisioningService {
  store: Arc<dyn ScimStore>,
  admin_users: AdminUserService,
  org_repo: Arc<dyn OrganizationRepository>,
  unit_type_repo: Arc<dyn OrganizationUnitTypeRepository>,
  unit_repo: Arc<dyn OrganizationUnitRepository>,
  unit_lifecycle: OrganizationUnitLifecycleService,
  unit_members: Arc<dyn OrganizationUnitMemberRepository>,
  audit: AuditRecorder,
}

impl ScimProvisioningService {
  #[allow(clippy::too_many_arguments)]
  pub fn new(
    store: Arc<dyn ScimStore>,
    admin_users: AdminUserService,
    org_repo: Arc<dyn OrganizationRepository>,
    unit_type_repo: Arc<dyn OrganizationUnitTypeRepository>,
    unit_repo: Arc<dyn OrganizationUnitRepository>,
    unit_lifecycle: OrganizationUnitLifecycleService,
    unit_members: Arc<dyn OrganizationUnitMemberRepository>,
    audit: AuditRecorder,
  ) -> Self {
    Self {
      store,
      admin_users,
      org_repo,
      unit_type_repo,
      unit_repo,
      unit_lifecycle,
      unit_members,
      audit,
    }
  }

  // ── Token Lifecycle & Authentication ───────────────────────────────────────

  /// Create a new hashed SCIM 2.0 bearer token. Plaintext is returned once.
  #[instrument(skip_all)]
  pub async fn create_token(
    &self,
    label: &str,
    created_by: Option<Uuid>,
    actor: AuditActor,
  ) -> Result<ScimTokenCreated, ScimError> {
    let label = validate_token_label(label)?;
    let (plaintext, prefix, hash) = generate_bearer_token();
    let token = self.store.create_token(&label, &prefix, &hash, created_by).await?;
    self
      .audit
      .record(
        AuditEvent::mutation(
          "auth.scim.token.created",
          AuditCategory::Auth,
          Some(AuditTarget::entity("scim_token", token.id, Some(token.label.clone()))),
          actor,
          None,
          Some(json!({
            "id": token.id,
            "label": token.label,
            "tokenPrefix": token.token_prefix,
          })),
        )
        .with_metadata(json!({ "source": "admin" })),
      )
      .await;
    Ok(ScimTokenCreated {
      token,
      plaintext_token: plaintext,
    })
  }

  /// List all SCIM tokens (metadata only; hashes/plaintext are never exposed).
  #[instrument(skip_all)]
  pub async fn list_tokens(&self) -> Result<Vec<ScimTokenRecord>, ScimError> {
    self.store.list_tokens().await
  }

  /// Revoke an existing SCIM bearer token immediately.
  #[instrument(skip_all, fields(token_id = %id))]
  pub async fn revoke_token(&self, id: Uuid, actor: AuditActor) -> Result<ScimTokenRecord, ScimError> {
    let Some(revoked) = self.store.revoke_token(id, Utc::now()).await? else {
      return Err(ScimError::NotFound(format!("SCIM token {id} not found")));
    };
    self
      .audit
      .record(
        AuditEvent::mutation(
          "auth.scim.token.revoked",
          AuditCategory::Auth,
          Some(AuditTarget::entity(
            "scim_token",
            revoked.id,
            Some(revoked.label.clone()),
          )),
          actor,
          Some(json!({ "active": true })),
          Some(json!({ "active": false, "revokedAt": revoked.revoked_at })),
        )
        .with_metadata(json!({ "source": "admin" })),
      )
      .await;
    Ok(revoked)
  }

  /// Rotate an existing SCIM token: revokes the old token and mints a replacement
  /// carrying the same label, returning the new plaintext secret once.
  #[instrument(skip_all, fields(token_id = %id))]
  pub async fn rotate_token(
    &self,
    id: Uuid,
    created_by: Option<Uuid>,
    actor: AuditActor,
  ) -> Result<ScimTokenCreated, ScimError> {
    let existing = self
      .store
      .get_token_by_id(id)
      .await?
      .ok_or_else(|| ScimError::NotFound(format!("SCIM token {id} not found")))?;
    let now = Utc::now();
    let _ = self.store.revoke_token(id, now).await?;
    let (plaintext, prefix, hash) = generate_bearer_token();
    let replacement = self
      .store
      .create_token(&existing.label, &prefix, &hash, created_by)
      .await?;
    self
      .audit
      .record(
        AuditEvent::mutation(
          "auth.scim.token.rotated",
          AuditCategory::Auth,
          Some(AuditTarget::entity(
            "scim_token",
            replacement.id,
            Some(replacement.label.clone()),
          )),
          actor,
          Some(json!({ "previousTokenId": existing.id, "previousPrefix": existing.token_prefix })),
          Some(json!({ "newTokenId": replacement.id, "newPrefix": replacement.token_prefix })),
        )
        .with_metadata(json!({ "source": "admin" })),
      )
      .await;
    Ok(ScimTokenCreated {
      token: replacement,
      plaintext_token: plaintext,
    })
  }

  /// Authenticate an inbound `Authorization: Bearer <token>` header against
  /// stored SHA-256 hashes using constant-time comparison. Never logs the token.
  #[instrument(skip_all)]
  pub async fn authenticate_bearer_token(&self, raw_token: &str) -> Result<(ScimTokenRecord, AuditActor), ScimError> {
    let trimmed = raw_token.trim();
    if trimmed.len() < 16 || !trimmed.starts_with(SCIM_TOKEN_PREFIX) {
      return Err(ScimError::Unauthorized);
    }
    let presented_hash = hash_bearer_token(trimmed);
    let Some(record) = self.store.get_token_by_hash(&presented_hash).await? else {
      return Err(ScimError::Unauthorized);
    };
    if !constant_time_eq(record.token_hash.as_bytes(), presented_hash.as_bytes()) || !record.is_active() {
      return Err(ScimError::Unauthorized);
    }
    if let Err(error) = self.store.touch_token_last_used(record.id, Utc::now()).await {
      warn!(token_id = %record.id, error = %error, "failed to update SCIM token last_used_at");
    }
    let actor = AuditActor::scim_token(record.id);
    Ok((record, actor))
  }

  // ── RFC 7643/7644 Discovery Endpoints ──────────────────────────────────────

  pub fn service_provider_config(&self, base_url: &str) -> Value {
    json!({
      "schemas": [SCIM_SCHEMA_SERVICE_PROVIDER_CONFIG],
      "documentationUri": format!("{base_url}/docs"),
      "patch": { "supported": true },
      "bulk": { "supported": false, "maxOperations": 0, "maxPayloadSize": 0 },
      "filter": { "supported": true, "maxResults": MAX_PAGE_COUNT },
      "changePassword": { "supported": false },
      "sort": { "supported": false },
      "etag": { "supported": false },
      "authenticationSchemes": [
        {
          "type": "oauthbearertoken",
          "name": "SCIM Bearer Token",
          "description": "Authentication using a hashed Myoxus SCIM 2.0 Bearer token",
          "primary": true
        }
      ],
      "meta": {
        "resourceType": "ServiceProviderConfig",
        "location": format!("{base_url}/scim/v2/ServiceProviderConfig")
      }
    })
  }

  pub fn resource_types(&self, base_url: &str) -> Value {
    let resources = vec![self.user_resource_type(base_url), self.group_resource_type(base_url)];
    list_response(resources, 2, 1)
  }

  pub fn resource_type(&self, base_url: &str, id: &str) -> Result<Value, ScimError> {
    if id.eq_ignore_ascii_case("User") {
      Ok(self.user_resource_type(base_url))
    } else if id.eq_ignore_ascii_case("Group") {
      Ok(self.group_resource_type(base_url))
    } else {
      Err(ScimError::NotFound(format!("ResourceType '{id}' not found")))
    }
  }

  fn user_resource_type(&self, base_url: &str) -> Value {
    json!({
      "schemas": [SCIM_SCHEMA_RESOURCE_TYPE],
      "id": "User",
      "name": "User",
      "endpoint": "/Users",
      "description": "Myoxus user account",
      "schema": SCIM_SCHEMA_USER,
      "meta": {
        "resourceType": "ResourceType",
        "location": format!("{base_url}/scim/v2/ResourceTypes/User")
      }
    })
  }

  fn group_resource_type(&self, base_url: &str) -> Value {
    json!({
      "schemas": [SCIM_SCHEMA_RESOURCE_TYPE],
      "id": "Group",
      "name": "Group",
      "endpoint": "/Groups",
      "description": "Myoxus organization unit mapped as SCIM 2.0 Group",
      "schema": SCIM_SCHEMA_GROUP,
      "meta": {
        "resourceType": "ResourceType",
        "location": format!("{base_url}/scim/v2/ResourceTypes/Group")
      }
    })
  }

  pub fn schemas(&self, base_url: &str) -> Value {
    let resources = vec![self.user_schema(base_url), self.group_schema(base_url)];
    list_response(resources, 2, 1)
  }

  pub fn schema(&self, base_url: &str, id: &str) -> Result<Value, ScimError> {
    if id == SCIM_SCHEMA_USER {
      Ok(self.user_schema(base_url))
    } else if id == SCIM_SCHEMA_GROUP {
      Ok(self.group_schema(base_url))
    } else {
      Err(ScimError::NotFound(format!("Schema '{id}' not found")))
    }
  }

  fn user_schema(&self, base_url: &str) -> Value {
    json!({
      "schemas": [SCIM_SCHEMA_SCHEMA],
      "id": SCIM_SCHEMA_USER,
      "name": "User",
      "description": "User Account",
      "attributes": [
        { "name": "userName", "type": "string", "multiValued": false, "required": true, "caseExact": false, "mutability": "readWrite", "returned": "default", "uniqueness": "server" },
        { "name": "displayName", "type": "string", "multiValued": false, "required": false, "caseExact": false, "mutability": "readWrite", "returned": "default", "uniqueness": "none" },
        { "name": "active", "type": "boolean", "multiValued": false, "required": false, "mutability": "readWrite", "returned": "default", "uniqueness": "none" },
        { "name": "emails", "type": "complex", "multiValued": true, "required": false, "mutability": "readWrite", "returned": "default", "uniqueness": "none" }
      ],
      "meta": {
        "resourceType": "Schema",
        "location": format!("{base_url}/scim/v2/Schemas/{SCIM_SCHEMA_USER}")
      }
    })
  }

  fn group_schema(&self, base_url: &str) -> Value {
    json!({
      "schemas": [SCIM_SCHEMA_SCHEMA],
      "id": SCIM_SCHEMA_GROUP,
      "name": "Group",
      "description": "Group (Organization Unit)",
      "attributes": [
        { "name": "displayName", "type": "string", "multiValued": false, "required": true, "caseExact": false, "mutability": "readWrite", "returned": "default", "uniqueness": "none" },
        { "name": "members", "type": "complex", "multiValued": true, "required": false, "mutability": "readWrite", "returned": "default", "uniqueness": "none" }
      ],
      "meta": {
        "resourceType": "Schema",
        "location": format!("{base_url}/scim/v2/Schemas/{SCIM_SCHEMA_GROUP}")
      }
    })
  }

  // ── Users (`/scim/v2/Users`) ───────────────────────────────────────────────

  #[instrument(skip_all)]
  pub async fn list_users(&self, base_url: &str, query: ScimListQuery) -> Result<Value, ScimError> {
    let parsed_filter = query
      .filter
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(parse_filter)
      .transpose()
      .map_err(ScimError::InvalidFilter)?;

    let operational_users: Vec<AdminUserProfile> = self.admin_users.list_all(None).await.map_err(map_auth_error)?;
    let user_ids: Vec<Uuid> = operational_users.iter().map(|u| u.id).collect();
    let mappings = self.store.list_user_mappings_by_user_ids(&user_ids).await?;
    let ext_by_user: HashMap<Uuid, String> = mappings.into_iter().map(|m| (m.user_id, m.external_id)).collect();

    let mut resources: Vec<Value> = operational_users
      .iter()
      .map(|u| serialize_scim_user(base_url, u, ext_by_user.get(&u.id).map(String::as_str)))
      .collect();

    if let Some(ref f) = parsed_filter {
      resources.retain(|res| evaluate_filter(f, res));
    }

    let (page, total, start_index) = paginate(resources, query.start_index, query.count);
    Ok(list_response(page, total, start_index))
  }

  #[instrument(skip_all, fields(user_id = %user_id))]
  pub async fn get_user(&self, base_url: &str, user_id: Uuid) -> Result<Value, ScimError> {
    let profile = self
      .admin_users
      .get_by_id(user_id)
      .await
      .map_err(map_auth_error)?
      .ok_or_else(|| ScimError::NotFound(format!("User {user_id} not found")))?;
    let mapping = self.store.get_user_mapping_by_user_id(user_id).await?;
    Ok(serialize_scim_user(
      base_url,
      &profile,
      mapping.as_ref().map(|m| m.external_id.as_str()),
    ))
  }

  #[instrument(skip_all)]
  pub async fn create_user(
    &self,
    base_url: &str,
    req: ScimUserUpsertRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let email = extract_scim_email(&req)?;
    let display_name = extract_scim_display_name(&req);
    let external_id = req
      .external_id
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(ToOwned::to_owned);

    if let Some(ref ext) = external_id
      && self.store.get_user_mapping_by_external_id(ext).await?.is_some()
    {
      return Err(ScimError::Conflict(format!("externalId '{ext}' already exists")));
    }

    let mut profile = self
      .admin_users
      .create(&email, display_name.as_deref(), None, actor.clone(), "scim")
      .await
      .map_err(map_creation_error)?;

    if let Some(ref ext) = external_id {
      self.store.upsert_user_mapping(profile.id, ext).await?;
    }

    if req.active == Some(false) {
      let _ = self
        .admin_users
        .suspend(profile.id, actor, "scim")
        .await
        .map_err(map_auth_error)?;
      if let Some(updated) = self.admin_users.get_by_id(profile.id).await.map_err(map_auth_error)? {
        profile = updated;
      }
    }

    Ok(serialize_scim_user(base_url, &profile, external_id.as_deref()))
  }

  #[instrument(skip_all, fields(user_id = %user_id))]
  pub async fn replace_user(
    &self,
    base_url: &str,
    user_id: Uuid,
    req: ScimUserUpsertRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let current = self
      .admin_users
      .get_by_id(user_id)
      .await
      .map_err(map_auth_error)?
      .ok_or_else(|| ScimError::NotFound(format!("User {user_id} not found")))?;

    let email = extract_scim_email(&req)?;
    let display_name = extract_scim_display_name(&req);
    let mut update = UpdateAuthUser::default();
    if email != current.email {
      update.email = Some(email);
    }
    if let Some(name) = display_name
      && name != current.name
    {
      update.name = Some(Some(name));
    }
    if update.email.is_some() || update.name.is_some() {
      self
        .admin_users
        .update(user_id, update, actor.clone(), "scim")
        .await
        .map_err(map_auth_error)?;
    }

    if let Some(active) = req.active {
      self
        .apply_user_active_state(user_id, current.disabled, active, actor)
        .await?;
    }

    if let Some(ext) = req.external_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      self.check_external_id_conflict(user_id, ext).await?;
      self.store.upsert_user_mapping(user_id, ext).await?;
    }

    self.get_user(base_url, user_id).await
  }

  #[instrument(skip_all, fields(user_id = %user_id))]
  pub async fn patch_user(
    &self,
    base_url: &str,
    user_id: Uuid,
    patch: ScimPatchRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let current = self
      .admin_users
      .get_by_id(user_id)
      .await
      .map_err(map_auth_error)?
      .ok_or_else(|| ScimError::NotFound(format!("User {user_id} not found")))?;

    let mut next_email: Option<String> = None;
    let mut next_name: Option<String> = None;
    let mut next_active: Option<bool> = None;
    let mut next_external_id: Option<String> = None;

    for op in &patch.operations {
      let verb = op.op.to_ascii_lowercase();
      if verb != "add" && verb != "replace" && verb != "remove" {
        return Err(ScimError::InvalidValue(format!("unsupported PATCH op '{}'", op.op)));
      }
      if verb == "remove" {
        continue;
      }
      match op.path.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        None => {
          // Pathless object patch (used by Entra ID / Okta).
          let Some(obj) = op.value.as_ref().and_then(Value::as_object) else {
            return Err(ScimError::InvalidValue(
              "pathless PATCH operation requires a JSON object value".to_string(),
            ));
          };
          for (k, v) in obj {
            apply_user_patch_attr(
              k,
              v,
              &mut next_email,
              &mut next_name,
              &mut next_active,
              &mut next_external_id,
            )?;
          }
        }
        Some(path) => {
          let Some(ref val) = op.value else {
            return Err(ScimError::InvalidValue(format!("PATCH '{path}' requires a value")));
          };
          apply_user_patch_attr(
            path,
            val,
            &mut next_email,
            &mut next_name,
            &mut next_active,
            &mut next_external_id,
          )?;
        }
      }
    }

    let mut update = UpdateAuthUser::default();
    if let Some(email) = next_email
      && email != current.email
    {
      update.email = Some(email);
    }
    if let Some(name) = next_name
      && name != current.name
    {
      update.name = Some(Some(name));
    }
    if update.email.is_some() || update.name.is_some() {
      self
        .admin_users
        .update(user_id, update, actor.clone(), "scim")
        .await
        .map_err(map_auth_error)?;
    }

    if let Some(active) = next_active {
      self
        .apply_user_active_state(user_id, current.disabled, active, actor)
        .await?;
    }

    if let Some(ext) = next_external_id {
      self.check_external_id_conflict(user_id, &ext).await?;
      self.store.upsert_user_mapping(user_id, &ext).await?;
    }

    self.get_user(base_url, user_id).await
  }

  /// RFC 7644 `DELETE /scim/v2/Users/{id}`: atomically suspends the user and
  /// revokes all sessions, API keys, and MCP OAuth grants.
  #[instrument(skip_all, fields(user_id = %user_id))]
  pub async fn delete_user(&self, user_id: Uuid, actor: AuditActor) -> Result<(), ScimError> {
    let exists = self.admin_users.get_by_id(user_id).await.map_err(map_auth_error)?;
    if exists.is_none() {
      return Err(ScimError::NotFound(format!("User {user_id} not found")));
    }
    self
      .admin_users
      .suspend(user_id, actor, "scim")
      .await
      .map_err(map_auth_error)?;
    Ok(())
  }

  async fn apply_user_active_state(
    &self,
    user_id: Uuid,
    currently_disabled: bool,
    desired_active: bool,
    actor: AuditActor,
  ) -> Result<(), ScimError> {
    if !desired_active && !currently_disabled {
      self
        .admin_users
        .suspend(user_id, actor, "scim")
        .await
        .map_err(map_auth_error)?;
    } else if desired_active && currently_disabled {
      self
        .admin_users
        .enable(user_id, actor, "scim")
        .await
        .map_err(map_auth_error)?;
    }
    Ok(())
  }

  async fn check_external_id_conflict(&self, user_id: Uuid, external_id: &str) -> Result<(), ScimError> {
    if let Some(existing) = self.store.get_user_mapping_by_external_id(external_id).await?
      && existing.user_id != user_id
    {
      return Err(ScimError::Conflict(format!(
        "externalId '{external_id}' is already mapped to another user"
      )));
    }
    Ok(())
  }

  // ── Groups (`/scim/v2/Groups`) → Organization Units ────────────────────────

  #[instrument(skip_all)]
  pub async fn list_groups(&self, base_url: &str, query: ScimListQuery) -> Result<Value, ScimError> {
    let parsed_filter = query
      .filter
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(parse_filter)
      .transpose()
      .map_err(ScimError::InvalidFilter)?;

    let org = self.default_organization().await?;
    let units = self
      .unit_repo
      .list(org.id, Some(OrganizationUnitStatus::Active))
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?;

    let unit_ids: Vec<OrganizationUnitId> = units.iter().map(|u| u.id).collect();
    let mappings = self.store.list_group_mappings_by_unit_ids(&unit_ids).await?;
    let ext_by_unit: HashMap<OrganizationUnitId, Option<String>> = mappings
      .into_iter()
      .map(|m| (m.organization_unit_id, m.external_id))
      .collect();

    let mut resources = Vec::with_capacity(units.len());
    for unit in &units {
      let ext = ext_by_unit.get(&unit.id).and_then(|v| v.as_deref());
      resources.push(self.serialize_scim_group(base_url, unit, ext).await?);
    }

    if let Some(ref f) = parsed_filter {
      resources.retain(|res| evaluate_filter(f, res));
    }

    let (page, total, start_index) = paginate(resources, query.start_index, query.count);
    Ok(list_response(page, total, start_index))
  }

  #[instrument(skip_all, fields(unit_id = %unit_id))]
  pub async fn get_group(&self, base_url: &str, unit_id: OrganizationUnitId) -> Result<Value, ScimError> {
    let unit = self
      .unit_repo
      .get_by_id(unit_id)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?
      .filter(|u| u.status == OrganizationUnitStatus::Active)
      .ok_or_else(|| ScimError::NotFound(format!("Group {unit_id} not found")))?;
    let mapping = self.store.get_group_mapping_by_unit_id(unit_id).await?;
    self
      .serialize_scim_group(base_url, &unit, mapping.as_ref().and_then(|m| m.external_id.as_deref()))
      .await
  }

  #[instrument(skip_all)]
  pub async fn create_group(
    &self,
    base_url: &str,
    req: ScimGroupUpsertRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let display_name = req.display_name.trim();
    if display_name.is_empty() || display_name.len() > 200 {
      return Err(ScimError::InvalidValue(
        "Group displayName must be between 1 and 200 characters".to_string(),
      ));
    }
    let external_id = req
      .external_id
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(ToOwned::to_owned);

    if let Some(ref ext) = external_id
      && self.store.get_group_mapping_by_external_id(ext).await?.is_some()
    {
      return Err(ScimError::Conflict(format!("Group externalId '{ext}' already exists")));
    }

    let org = self.default_organization().await?;
    let unit_type = self.default_unit_type(org.id).await?;
    let now = Utc::now();
    let unit_id = Uuid::new_v4();
    let base_slug = slugify_group_name(display_name, unit_id);

    let mut unit = OrganizationUnit {
      id: unit_id,
      organization_id: org.id,
      parent_unit_id: None,
      unit_type_id: unit_type.id,
      name: display_name.to_string(),
      slug: base_slug,
      description: Some("Provisioned via SCIM 2.0".to_string()),
      status: OrganizationUnitStatus::Active,
      max_members: DEFAULT_SCIM_GROUP_MAX_MEMBERS,
      metadata: json!({ "source": "scim" }),
      created_by: None,
      child_unit_count: 0,
      member_count: 0,
      workspace_count: 0,
      created_at: now,
      updated_at: now,
    };

    let created = match self.unit_lifecycle.create(&unit, actor.clone()).await {
      Ok(saved) => saved,
      Err(OrganizationUnitLifecycleError::SlugConflict) => {
        // Retry with unique short suffix when displayName collides with an existing slug.
        let short = &unit_id.simple().to_string()[..8];
        unit.slug = format!("{}-{short}", truncate_slug(&unit.slug, 54));
        self
          .unit_lifecycle
          .create(&unit, actor.clone())
          .await
          .map_err(map_unit_error)?
      }
      Err(err) => return Err(map_unit_error(err)),
    };

    self
      .store
      .upsert_group_mapping(created.id, external_id.as_deref())
      .await?;

    if let Some(members) = req.members {
      let desired = parse_member_ids(&members)?;
      self.reconcile_scim_group_members(created.id, &desired, &actor).await?;
    }

    self
      .serialize_scim_group(base_url, &created, external_id.as_deref())
      .await
  }

  #[instrument(skip_all, fields(unit_id = %unit_id))]
  pub async fn replace_group(
    &self,
    base_url: &str,
    unit_id: OrganizationUnitId,
    req: ScimGroupUpsertRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let mut unit = self
      .unit_repo
      .get_by_id(unit_id)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?
      .filter(|u| u.status == OrganizationUnitStatus::Active)
      .ok_or_else(|| ScimError::NotFound(format!("Group {unit_id} not found")))?;

    let display_name = req.display_name.trim();
    if display_name.is_empty() || display_name.len() > 200 {
      return Err(ScimError::InvalidValue(
        "Group displayName must be between 1 and 200 characters".to_string(),
      ));
    }
    if unit.name != display_name {
      unit.name = display_name.to_string();
      unit = self
        .unit_lifecycle
        .update(&unit, actor.clone())
        .await
        .map_err(map_unit_error)?;
    }

    if let Some(ext) = req.external_id.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      if let Some(existing) = self.store.get_group_mapping_by_external_id(ext).await?
        && existing.organization_unit_id != unit_id
      {
        return Err(ScimError::Conflict(format!(
          "Group externalId '{ext}' is already mapped to another group"
        )));
      }
      self.store.upsert_group_mapping(unit_id, Some(ext)).await?;
    }

    let desired = parse_member_ids(req.members.as_deref().unwrap_or(&[]))?;
    self.reconcile_scim_group_members(unit_id, &desired, &actor).await?;

    let mapping = self.store.get_group_mapping_by_unit_id(unit_id).await?;
    self
      .serialize_scim_group(base_url, &unit, mapping.as_ref().and_then(|m| m.external_id.as_deref()))
      .await
  }

  #[instrument(skip_all, fields(unit_id = %unit_id))]
  pub async fn patch_group(
    &self,
    base_url: &str,
    unit_id: OrganizationUnitId,
    patch: ScimPatchRequest,
    actor: AuditActor,
  ) -> Result<Value, ScimError> {
    let mut unit = self
      .unit_repo
      .get_by_id(unit_id)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?
      .filter(|u| u.status == OrganizationUnitStatus::Active)
      .ok_or_else(|| ScimError::NotFound(format!("Group {unit_id} not found")))?;

    for op in &patch.operations {
      let verb = op.op.to_ascii_lowercase();
      let path = op.path.as_deref().map(str::trim).unwrap_or("");
      let path_lower = path.to_ascii_lowercase();

      if path_lower.is_empty() {
        let Some(obj) = op.value.as_ref().and_then(Value::as_object) else {
          return Err(ScimError::InvalidValue(
            "pathless Group PATCH requires a JSON object value".to_string(),
          ));
        };
        if let Some(dn) = obj.get("displayName").and_then(Value::as_str).map(str::trim) {
          if dn.is_empty() || dn.len() > 200 {
            return Err(ScimError::InvalidValue("invalid displayName".to_string()));
          }
          if unit.name != dn {
            unit.name = dn.to_string();
            unit = self
              .unit_lifecycle
              .update(&unit, actor.clone())
              .await
              .map_err(map_unit_error)?;
          }
        }
        if let Some(ext) = obj.get("externalId").and_then(Value::as_str).map(str::trim)
          && !ext.is_empty()
        {
          if let Some(existing) = self.store.get_group_mapping_by_external_id(ext).await?
            && existing.organization_unit_id != unit_id
          {
            return Err(ScimError::Conflict(format!("Group externalId '{ext}' already exists")));
          }
          self.store.upsert_group_mapping(unit_id, Some(ext)).await?;
        }
        if let Some(members_val) = obj.get("members") {
          let ids = extract_member_ids_from_value(members_val)?;
          match verb.as_str() {
            "replace" => self.reconcile_scim_group_members(unit_id, &ids, &actor).await?,
            "add" => self.add_scim_group_members(unit_id, &ids, &actor).await?,
            "remove" => self.remove_scim_group_members(unit_id, &ids, &actor).await?,
            _ => return Err(ScimError::InvalidValue(format!("unsupported PATCH op '{}'", op.op))),
          }
        }
        continue;
      }

      if path_lower == "displayname" {
        if verb == "remove" {
          return Err(ScimError::InvalidValue("displayName cannot be removed".to_string()));
        }
        let dn = op
          .value
          .as_ref()
          .and_then(Value::as_str)
          .map(str::trim)
          .filter(|s| !s.is_empty() && s.len() <= 200)
          .ok_or_else(|| ScimError::InvalidValue("displayName must be a non-empty string".to_string()))?;
        if unit.name != dn {
          unit.name = dn.to_string();
          unit = self
            .unit_lifecycle
            .update(&unit, actor.clone())
            .await
            .map_err(map_unit_error)?;
        }
      } else if path_lower == "externalid" {
        if let Some(ext) = op.value.as_ref().and_then(Value::as_str).map(str::trim)
          && !ext.is_empty()
        {
          if let Some(existing) = self.store.get_group_mapping_by_external_id(ext).await?
            && existing.organization_unit_id != unit_id
          {
            return Err(ScimError::Conflict(format!("Group externalId '{ext}' already exists")));
          }
          self.store.upsert_group_mapping(unit_id, Some(ext)).await?;
        }
      } else if path_lower == "members" {
        match verb.as_str() {
          "replace" => {
            let ids = match op.value.as_ref() {
              Some(v) => extract_member_ids_from_value(v)?,
              None => HashSet::new(),
            };
            self.reconcile_scim_group_members(unit_id, &ids, &actor).await?;
          }
          "add" => {
            let Some(ref v) = op.value else {
              return Err(ScimError::InvalidValue("PATCH add members requires value".to_string()));
            };
            let ids = extract_member_ids_from_value(v)?;
            self.add_scim_group_members(unit_id, &ids, &actor).await?;
          }
          "remove" => {
            if let Some(ref v) = op.value {
              let ids = extract_member_ids_from_value(v)?;
              self.remove_scim_group_members(unit_id, &ids, &actor).await?;
            } else {
              // Remove all SCIM-managed members only; preserve Manual/OIDC/SAML rows.
              self
                .reconcile_scim_group_members(unit_id, &HashSet::new(), &actor)
                .await?;
            }
          }
          _ => return Err(ScimError::InvalidValue(format!("unsupported PATCH op '{}'", op.op))),
        }
      } else if path_lower.starts_with("members[") && verb == "remove" {
        // Entra ID / Okta syntax: `members[value eq "<uuid>"]`
        let target_id = extract_member_id_from_path_filter(path)?;
        let mut set = HashSet::new();
        set.insert(target_id);
        self.remove_scim_group_members(unit_id, &set, &actor).await?;
      } else {
        return Err(ScimError::InvalidValue(format!(
          "unsupported Group PATCH path '{path}'"
        )));
      }
    }

    let mapping = self.store.get_group_mapping_by_unit_id(unit_id).await?;
    self
      .serialize_scim_group(base_url, &unit, mapping.as_ref().and_then(|m| m.external_id.as_deref()))
      .await
  }

  /// `DELETE /scim/v2/Groups/{id}`: strips SCIM-managed memberships (never
  /// removing Manual/OIDC/SAML rows), deletes the SCIM mapping, and archives
  /// the OU via `OrganizationUnitLifecycleService`.
  #[instrument(skip_all, fields(unit_id = %unit_id))]
  pub async fn delete_group(&self, unit_id: OrganizationUnitId, actor: AuditActor) -> Result<(), ScimError> {
    let unit = self
      .unit_repo
      .get_by_id(unit_id)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?
      .filter(|u| u.status == OrganizationUnitStatus::Active)
      .ok_or_else(|| ScimError::NotFound(format!("Group {unit_id} not found")))?;

    self
      .reconcile_scim_group_members(unit.id, &HashSet::new(), &actor)
      .await?;
    self.store.delete_group_mapping_by_unit_id(unit.id).await?;
    self
      .unit_lifecycle
      .set_status(unit.id, OrganizationUnitStatus::Archived, actor)
      .await
      .map_err(map_unit_error)?;
    Ok(())
  }

  /// Replace-style reconciliation of SCIM-owned OU memberships.
  /// Non-SCIM rows (`Manual`, `Import`, `Oidc`, `Saml`, `Ldap`) are NEVER
  /// overwritten or deleted.
  async fn reconcile_scim_group_members(
    &self,
    unit_id: OrganizationUnitId,
    desired: &HashSet<UserId>,
    actor: &AuditActor,
  ) -> Result<(), ScimError> {
    let existing = self
      .unit_members
      .list_members(unit_id, None)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?;
    let existing_by_user: HashMap<UserId, OrganizationUnitMember> =
      existing.into_iter().map(|m| (m.user_id, m)).collect();

    // Remove SCIM-only memberships no longer in `desired`.
    for (uid, member) in &existing_by_user {
      if member.source == OrganizationUnitMemberSource::Scim && !desired.contains(uid) {
        self
          .unit_members
          .remove(unit_id, *uid)
          .await
          .map_err(|e| ScimError::Internal(e.to_string()))?;
        self
          .record_member_audit("organization.unit.member.remove", unit_id, *uid, actor)
          .await;
      }
    }

    // Add missing members (skipping any existing non-SCIM membership untouched).
    let now = Utc::now();
    for uid in desired {
      if let Some(existing_member) = existing_by_user.get(uid) {
        if existing_member.source != OrganizationUnitMemberSource::Scim {
          // Preserve Manual / OIDC / SAML / Import / LDAP membership untouched.
          continue;
        }
        continue;
      }
      self.ensure_operational_user(*uid).await?;
      let member = OrganizationUnitMember {
        unit_id,
        user_id: *uid,
        role: OrganizationUnitRole::Member,
        source: OrganizationUnitMemberSource::Scim,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
      };
      self
        .unit_members
        .upsert(&member)
        .await
        .map_err(|e| ScimError::Internal(e.to_string()))?;
      self
        .record_member_audit("organization.unit.member.add", unit_id, *uid, actor)
        .await;
    }

    Ok(())
  }

  async fn add_scim_group_members(
    &self,
    unit_id: OrganizationUnitId,
    to_add: &HashSet<UserId>,
    actor: &AuditActor,
  ) -> Result<(), ScimError> {
    let now = Utc::now();
    for uid in to_add {
      if let Some(existing) = self
        .unit_members
        .get(unit_id, *uid)
        .await
        .map_err(|e| ScimError::Internal(e.to_string()))?
      {
        // Never overwrite non-SCIM rows (and existing SCIM row is already present).
        let _ = existing;
        continue;
      }
      self.ensure_operational_user(*uid).await?;
      let member = OrganizationUnitMember {
        unit_id,
        user_id: *uid,
        role: OrganizationUnitRole::Member,
        source: OrganizationUnitMemberSource::Scim,
        metadata: json!({}),
        created_at: now,
        updated_at: now,
      };
      self
        .unit_members
        .upsert(&member)
        .await
        .map_err(|e| ScimError::Internal(e.to_string()))?;
      self
        .record_member_audit("organization.unit.member.add", unit_id, *uid, actor)
        .await;
    }
    Ok(())
  }

  async fn remove_scim_group_members(
    &self,
    unit_id: OrganizationUnitId,
    to_remove: &HashSet<UserId>,
    actor: &AuditActor,
  ) -> Result<(), ScimError> {
    for uid in to_remove {
      let Some(existing) = self
        .unit_members
        .get(unit_id, *uid)
        .await
        .map_err(|e| ScimError::Internal(e.to_string()))?
      else {
        continue;
      };
      // Strictly preserve Manual/OIDC/SAML/Import/LDAP rows!
      if existing.source != OrganizationUnitMemberSource::Scim {
        continue;
      }
      self
        .unit_members
        .remove(unit_id, *uid)
        .await
        .map_err(|e| ScimError::Internal(e.to_string()))?;
      self
        .record_member_audit("organization.unit.member.remove", unit_id, *uid, actor)
        .await;
    }
    Ok(())
  }

  async fn ensure_operational_user(&self, user_id: UserId) -> Result<(), ScimError> {
    let exists = self.admin_users.get_by_id(user_id).await.map_err(map_auth_error)?;
    if exists.is_none() {
      return Err(ScimError::InvalidValue(format!(
        "Group member user '{user_id}' does not exist"
      )));
    }
    Ok(())
  }

  async fn record_member_audit(
    &self,
    event_key: &'static str,
    unit_id: OrganizationUnitId,
    user_id: UserId,
    actor: &AuditActor,
  ) {
    self
      .audit
      .record(
        AuditEvent::mutation(
          event_key,
          AuditCategory::Organization,
          Some(AuditTarget::entity("organization_unit", unit_id, None)),
          actor.clone(),
          None,
          Some(json!({ "userId": user_id, "source": "scim" })),
        )
        .with_unit(unit_id)
        .with_metadata(json!({ "source": "scim" })),
      )
      .await;
  }

  async fn serialize_scim_group(
    &self,
    base_url: &str,
    unit: &OrganizationUnit,
    external_id: Option<&str>,
  ) -> Result<Value, ScimError> {
    let members = self
      .unit_members
      .list_members(unit.id, None)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?;
    let mut member_values = Vec::with_capacity(members.len());
    for member in members {
      member_values.push(json!({
        "value": member.user_id.to_string(),
        "$ref": format!("{base_url}/scim/v2/Users/{}", member.user_id),
        "type": "User"
      }));
    }
    let mut obj = serde_json::Map::new();
    obj.insert("schemas".to_string(), json!([SCIM_SCHEMA_GROUP]));
    obj.insert("id".to_string(), json!(unit.id.to_string()));
    if let Some(ext) = external_id {
      obj.insert("externalId".to_string(), json!(ext));
    }
    obj.insert("displayName".to_string(), json!(unit.name));
    obj.insert("members".to_string(), Value::Array(member_values));
    obj.insert(
      "meta".to_string(),
      json!({
        "resourceType": "Group",
        "created": unit.created_at.to_rfc3339(),
        "lastModified": unit.updated_at.to_rfc3339(),
        "location": format!("{base_url}/scim/v2/Groups/{}", unit.id)
      }),
    );
    Ok(Value::Object(obj))
  }

  async fn default_organization(&self) -> Result<myoxus_domain::entities::Organization, ScimError> {
    self
      .org_repo
      .get_by_key(DEFAULT_ORG_KEY)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?
      .ok_or_else(|| ScimError::Internal("default organization 'myoxus' not found".to_string()))
  }

  async fn default_unit_type(
    &self,
    org_id: myoxus_domain::ids::OrganizationId,
  ) -> Result<myoxus_domain::entities::OrganizationUnitType, ScimError> {
    let types = self
      .unit_type_repo
      .list(org_id, false)
      .await
      .map_err(|e| ScimError::Internal(e.to_string()))?;
    types
      .iter()
      .find(|t| t.is_active && t.can_be_root_level && (t.key == "department" || t.key == "team"))
      .or_else(|| types.iter().find(|t| t.is_active && t.can_be_root_level))
      .or_else(|| types.iter().find(|t| t.is_active))
      .cloned()
      .ok_or_else(|| ScimError::Internal("no active organization unit type available".to_string()))
  }
}

// ─── Pure Helpers ────────────────────────────────────────────────────────────

fn validate_token_label(label: &str) -> Result<String, ScimError> {
  let trimmed = label.trim();
  if trimmed.is_empty() || trimmed.len() > 120 {
    return Err(ScimError::InvalidValue(
      "SCIM token label must be between 1 and 120 characters".to_string(),
    ));
  }
  Ok(trimmed.to_string())
}

pub fn hash_bearer_token(raw_token: &str) -> String {
  let digest = Sha256::digest(raw_token.as_bytes());
  hex::encode(digest)
}

fn generate_bearer_token() -> (String, String, String) {
  let mut bytes = [0u8; 32];
  OsRng.fill_bytes(&mut bytes);
  let plaintext = format!("{SCIM_TOKEN_PREFIX}{}", URL_SAFE_NO_PAD.encode(bytes));
  let prefix: String = plaintext.chars().take(12).collect();
  let hash = hash_bearer_token(&plaintext);
  (plaintext, prefix, hash)
}

fn constant_time_eq(a: &[u8], b: &[u8]) -> bool {
  if a.len() != b.len() {
    return false;
  }
  let mut diff: u8 = 0;
  for (&x, &y) in a.iter().zip(b.iter()) {
    diff |= x ^ y;
  }
  diff == 0
}

fn serialize_scim_user(base_url: &str, user: &AdminUserProfile, external_id: Option<&str>) -> Value {
  let mut obj = serde_json::Map::new();
  obj.insert("schemas".to_string(), json!([SCIM_SCHEMA_USER]));
  obj.insert("id".to_string(), json!(user.id.to_string()));
  if let Some(ext) = external_id {
    obj.insert("externalId".to_string(), json!(ext));
  }
  obj.insert("userName".to_string(), json!(user.email));
  obj.insert("displayName".to_string(), json!(user.name));
  obj.insert("name".to_string(), json!({ "formatted": user.name }));
  obj.insert(
    "active".to_string(),
    json!(!user.disabled && user.status == AccountStatus::Active),
  );
  obj.insert(
    "emails".to_string(),
    json!([{
      "value": user.email,
      "type": "work",
      "primary": true
    }]),
  );
  obj.insert(
    "meta".to_string(),
    json!({
      "resourceType": "User",
      "created": user.created_at.to_rfc3339(),
      "lastModified": user.updated_at.to_rfc3339(),
      "location": format!("{base_url}/scim/v2/Users/{}", user.id)
    }),
  );
  Value::Object(obj)
}

fn extract_scim_email(req: &ScimUserUpsertRequest) -> Result<String, ScimError> {
  if let Some(un) = req.user_name.as_deref().map(str::trim)
    && un.contains('@')
  {
    return Ok(un.to_lowercase());
  }
  if let Some(ref emails) = req.emails {
    if let Some(primary) = emails.iter().find(|e| e.primary == Some(true) && e.value.contains('@')) {
      return Ok(primary.value.trim().to_lowercase());
    }
    if let Some(first) = emails.iter().find(|e| e.value.contains('@')) {
      return Ok(first.value.trim().to_lowercase());
    }
  }
  Err(ScimError::InvalidValue(
    "User requires a valid email address in userName or emails".to_string(),
  ))
}

fn extract_scim_display_name(req: &ScimUserUpsertRequest) -> Option<String> {
  if let Some(dn) = req.display_name.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
    return Some(dn.to_string());
  }
  if let Some(ref name) = req.name {
    if let Some(formatted) = name.formatted.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
      return Some(formatted.to_string());
    }
    let combined = [
      name.given_name.as_deref().map(str::trim).unwrap_or(""),
      name.family_name.as_deref().map(str::trim).unwrap_or(""),
    ]
    .into_iter()
    .filter(|s| !s.is_empty())
    .collect::<Vec<_>>()
    .join(" ");
    if !combined.is_empty() {
      return Some(combined);
    }
  }
  None
}

fn apply_user_patch_attr(
  path: &str,
  value: &Value,
  email: &mut Option<String>,
  name: &mut Option<String>,
  active: &mut Option<bool>,
  external_id: &mut Option<String>,
) -> Result<(), ScimError> {
  let lower = path.trim().to_ascii_lowercase();
  if lower == "active" {
    let flag = match value {
      Value::Bool(b) => *b,
      Value::String(s) if s.eq_ignore_ascii_case("true") => true,
      Value::String(s) if s.eq_ignore_ascii_case("false") => false,
      _ => return Err(ScimError::InvalidValue("active must be a boolean".to_string())),
    };
    *active = Some(flag);
  } else if lower == "username" || lower.starts_with("emails") {
    if let Some(s) = value.as_str().map(str::trim).filter(|s| s.contains('@')) {
      *email = Some(s.to_lowercase());
    } else if let Some(arr) = value.as_array() {
      let chosen = arr
        .iter()
        .find(|e| e.get("primary").and_then(Value::as_bool) == Some(true))
        .or_else(|| arr.first())
        .and_then(|e| e.get("value").and_then(Value::as_str))
        .map(str::trim)
        .filter(|s| s.contains('@'));
      if let Some(s) = chosen {
        *email = Some(s.to_lowercase());
      }
    }
  } else if lower == "displayname" || lower == "name.formatted" {
    if let Some(s) = value.as_str().map(str::trim).filter(|s| !s.is_empty()) {
      *name = Some(s.to_string());
    }
  } else if lower == "name" {
    if let Some(obj) = value.as_object() {
      if let Some(f) = obj
        .get("formatted")
        .and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
      {
        *name = Some(f.to_string());
      } else {
        let combined = [
          obj
            .get("givenName")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(""),
          obj
            .get("familyName")
            .and_then(Value::as_str)
            .map(str::trim)
            .unwrap_or(""),
        ]
        .into_iter()
        .filter(|s| !s.is_empty())
        .collect::<Vec<_>>()
        .join(" ");
        if !combined.is_empty() {
          *name = Some(combined);
        }
      }
    }
  } else if lower == "externalid"
    && let Some(s) = value.as_str().map(str::trim).filter(|s| !s.is_empty())
  {
    *external_id = Some(s.to_string());
  }
  Ok(())
}

fn parse_member_ids(members: &[ScimGroupMemberInput]) -> Result<HashSet<UserId>, ScimError> {
  let mut set = HashSet::with_capacity(members.len());
  for m in members {
    let uid = Uuid::parse_str(m.value.trim())
      .map_err(|_| ScimError::InvalidValue(format!("invalid member user ID '{}'", m.value)))?;
    set.insert(uid);
  }
  Ok(set)
}

fn extract_member_ids_from_value(value: &Value) -> Result<HashSet<UserId>, ScimError> {
  let mut set = HashSet::new();
  match value {
    Value::Array(items) => {
      for item in items {
        let raw = item
          .get("value")
          .and_then(Value::as_str)
          .or_else(|| item.as_str())
          .ok_or_else(|| ScimError::InvalidValue("member entry requires string 'value'".to_string()))?;
        let uid = Uuid::parse_str(raw.trim())
          .map_err(|_| ScimError::InvalidValue(format!("invalid member user ID '{raw}'")))?;
        set.insert(uid);
      }
    }
    Value::Object(map) => {
      let raw = map
        .get("value")
        .and_then(Value::as_str)
        .ok_or_else(|| ScimError::InvalidValue("member object requires string 'value'".to_string()))?;
      let uid =
        Uuid::parse_str(raw.trim()).map_err(|_| ScimError::InvalidValue(format!("invalid member user ID '{raw}'")))?;
      set.insert(uid);
    }
    Value::String(raw) => {
      let uid =
        Uuid::parse_str(raw.trim()).map_err(|_| ScimError::InvalidValue(format!("invalid member user ID '{raw}'")))?;
      set.insert(uid);
    }
    _ => return Err(ScimError::InvalidValue("invalid members PATCH value".to_string())),
  }
  Ok(set)
}

fn extract_member_id_from_path_filter(path: &str) -> Result<UserId, ScimError> {
  let open = path
    .find('[')
    .ok_or_else(|| ScimError::InvalidValue(format!("invalid member path '{path}'")))?;
  let close = path
    .rfind(']')
    .ok_or_else(|| ScimError::InvalidValue(format!("invalid member path '{path}'")))?;
  let inner = &path[open + 1..close];
  let first_quote = inner
    .find('"')
    .ok_or_else(|| ScimError::InvalidValue(format!("expected quoted member ID in '{path}'")))?;
  let last_quote = inner
    .rfind('"')
    .filter(|&q| q > first_quote)
    .ok_or_else(|| ScimError::InvalidValue(format!("expected quoted member ID in '{path}'")))?;
  let raw = &inner[first_quote + 1..last_quote];
  Uuid::parse_str(raw.trim()).map_err(|_| ScimError::InvalidValue(format!("invalid member user ID '{raw}'")))
}

fn paginate(items: Vec<Value>, start_index: Option<usize>, count: Option<usize>) -> (Vec<Value>, usize, usize) {
  let total = items.len();
  let start = start_index.unwrap_or(1).max(1);
  let limit = count.unwrap_or(DEFAULT_PAGE_COUNT).min(MAX_PAGE_COUNT);
  let skip = start.saturating_sub(1);
  let page = if limit == 0 || skip >= total {
    Vec::new()
  } else {
    items.into_iter().skip(skip).take(limit).collect()
  };
  (page, total, start)
}

fn list_response(resources: Vec<Value>, total_results: usize, start_index: usize) -> Value {
  let items_per_page = resources.len();
  json!({
    "schemas": [SCIM_SCHEMA_LIST_RESPONSE],
    "totalResults": total_results,
    "startIndex": start_index,
    "itemsPerPage": items_per_page,
    "Resources": resources
  })
}

fn slugify_group_name(display_name: &str, fallback_id: Uuid) -> String {
  let mut slug = String::new();
  let mut last_dash = false;
  for ch in display_name.chars() {
    if ch.is_ascii_alphanumeric() {
      slug.push(ch.to_ascii_lowercase());
      last_dash = false;
    } else if !last_dash && !slug.is_empty() {
      slug.push('-');
      last_dash = true;
    }
  }
  let trimmed = slug.trim_matches('-');
  if trimmed.is_empty() {
    format!("scim-{}", &fallback_id.simple().to_string()[..8])
  } else {
    truncate_slug(trimmed, 64).to_string()
  }
}

fn truncate_slug(slug: &str, max_len: usize) -> &str {
  if slug.len() <= max_len {
    slug
  } else {
    slug[..max_len].trim_end_matches('-')
  }
}

fn map_auth_error(err: AuthError) -> ScimError {
  match err {
    AuthError::NotFound(msg) => ScimError::NotFound(msg),
    AuthError::InvalidEmail => ScimError::InvalidValue("invalid email".to_string()),
    AuthError::InvalidInput(msg) if msg.to_ascii_lowercase().contains("already") => ScimError::Conflict(msg),
    AuthError::InvalidInput(msg) => ScimError::InvalidValue(msg),
    other => ScimError::Internal(other.to_string()),
  }
}

fn map_creation_error(err: AdminUserCreationError) -> ScimError {
  match err {
    AdminUserCreationError::DuplicateEmail => ScimError::Conflict("email already exists".to_string()),
    AdminUserCreationError::Auth(auth_err) => map_auth_error(auth_err),
    AdminUserCreationError::Partial { .. } => ScimError::Internal(err.to_string()),
  }
}

fn map_unit_error(err: OrganizationUnitLifecycleError) -> ScimError {
  match err {
    OrganizationUnitLifecycleError::NotFound => ScimError::NotFound("group not found".to_string()),
    OrganizationUnitLifecycleError::SlugConflict | OrganizationUnitLifecycleError::Conflict => {
      ScimError::Conflict(err.to_string())
    }
    OrganizationUnitLifecycleError::Validation(msg) => ScimError::InvalidValue(msg),
    other => ScimError::Internal(other.to_string()),
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn bearer_token_generation_uses_prefix_and_unique_sha256() {
    let (plain1, prefix1, hash1) = generate_bearer_token();
    let (plain2, prefix2, hash2) = generate_bearer_token();
    assert!(plain1.starts_with(SCIM_TOKEN_PREFIX));
    assert_eq!(prefix1.len(), 12);
    assert_eq!(hash1.len(), 64);
    assert_eq!(hash_bearer_token(&plain1), hash1);
    assert_ne!(plain1, plain2);
    assert_ne!(hash1, hash2);
    assert_ne!(prefix1, prefix2);
    assert!(constant_time_eq(hash1.as_bytes(), hash1.as_bytes()));
    assert!(!constant_time_eq(hash1.as_bytes(), hash2.as_bytes()));
  }

  #[test]
  fn extracts_member_id_from_entra_path_filter() {
    let id = Uuid::new_v4();
    let parsed = extract_member_id_from_path_filter(&format!("members[value eq \"{id}\"]")).unwrap();
    assert_eq!(parsed, id);
  }
}
