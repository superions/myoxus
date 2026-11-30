// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL-backed transactional persistence for instance-local MCP OAuth 2.0
//! authorization requests, grant bindings to `api_keys`, and single-use
//! rotating refresh-token families.

pub mod cimd;
pub use cimd::ReqwestCimdClientResolver;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use myoxus_application::api_key::{NewApiKey, generate_key_material};
use myoxus_application::mcp_oauth::{
  ActiveOAuthAccessKey, AuthorizationRequestRecord, BindAuthorizationCodeInput, DirectAuthorizationCodeInput,
  IssuedGrantTokens, MCP_OAUTH_ACCESS_TOKEN_PREFIX, MCP_OAUTH_ACCESS_TOKEN_TTL_SECONDS,
  MCP_OAUTH_GRANT_FAMILY_TTL_SECONDS, MCP_OAUTH_REFRESH_TOKEN_PREFIX, McpOAuthError, McpOAuthGrantRecord,
  McpOAuthStore, NewAuthorizationRequest, RecoveredRefreshGrant, RefreshedGrantTokens, filter_mcp_operation_scopes,
};
use myoxus_domain::entities::ApiKey;
use myoxus_domain::ids::UserId;
use sqlx::{PgPool, Row};
use tracing::{debug, instrument, warn};
use uuid::Uuid;

use crate::api_key::insert_api_key_in_tx;

/// PostgreSQL implementation of [`McpOAuthStore`].
#[derive(Debug, Clone)]
pub struct SqlxMcpOAuthStore {
  pool: PgPool,
}

impl SqlxMcpOAuthStore {
  pub fn new(pool: PgPool) -> Self {
    Self { pool }
  }

  fn map_db_err(err: sqlx::Error) -> McpOAuthError {
    McpOAuthError::Backend(err.to_string())
  }

  fn row_to_auth_request(r: &sqlx::postgres::PgRow) -> AuthorizationRequestRecord {
    AuthorizationRequestRecord {
      id: r.get("id"),
      csrf_token_hash: r.get("csrf_token_hash"),
      client_id: r.get("client_id"),
      client_name: r.get("client_name"),
      client_origin: r.get("client_origin"),
      redirect_uri: r.get("redirect_uri"),
      resource: r.get("resource"),
      state: r.get("state"),
      code_challenge: r.get("code_challenge"),
      scope_omitted: r.get("scope_omitted"),
      requested_scopes: r.get("requested_scopes"),
      granted_scopes: r.get("granted_scopes"),
      refresh_allowed: r.get("refresh_allowed"),
      user_id: r.get("user_id"),
      session_id: r.get("session_id"),
      code_issued_at: r.get("code_issued_at"),
      consumed_at: r.get("consumed_at"),
      expires_at: r.get("expires_at"),
      created_at: r.get("created_at"),
    }
  }

  fn row_to_grant(r: &sqlx::postgres::PgRow, access_expires_at: Option<DateTime<Utc>>) -> McpOAuthGrantRecord {
    McpOAuthGrantRecord {
      id: r.get("id"),
      api_key_id: r.get("api_key_id"),
      user_id: r.get("user_id"),
      client_id: r.get("client_id"),
      client_name: r.get("client_name"),
      client_origin: r.get("client_origin"),
      redirect_uri: r.get("redirect_uri"),
      resource: r.get("resource"),
      requested_scopes: r.get("requested_scopes"),
      granted_scopes: r.get("granted_scopes"),
      refresh_allowed: r.get("refresh_allowed"),
      family_expires_at: r.get("family_expires_at"),
      access_expires_at,
      last_refreshed_at: r.get("last_refreshed_at"),
      created_at: r.get("created_at"),
    }
  }
}

#[async_trait]
impl McpOAuthStore for SqlxMcpOAuthStore {
  #[instrument(skip(self, input), fields(client_id = %input.client_id))]
  async fn create_authorization_request(
    &self,
    input: NewAuthorizationRequest,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError> {
    let row = sqlx::query(
      r#"
      INSERT INTO mcp_oauth_authorization_requests (
        csrf_token_hash, client_id, client_name, client_origin, redirect_uri, resource,
        state, code_challenge, code_challenge_method, scope_omitted, requested_scopes,
        granted_scopes, refresh_allowed, user_id, session_id, expires_at
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'S256', $9, $10, '{}'::text[], $11, $12, $13, $14)
      RETURNING id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
                resource, state, code_challenge, scope_omitted, requested_scopes,
                granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
                consumed_at, expires_at, created_at
      "#,
    )
    .bind(&input.csrf_token_hash)
    .bind(&input.client_id)
    .bind(&input.client_name)
    .bind(&input.client_origin)
    .bind(&input.redirect_uri)
    .bind(&input.resource)
    .bind(&input.state)
    .bind(&input.code_challenge)
    .bind(input.scope_omitted)
    .bind(&input.requested_scopes)
    .bind(input.refresh_allowed)
    .bind(input.user_id)
    .bind(input.session_id)
    .bind(input.expires_at)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(Self::row_to_auth_request(&row))
  }

  #[instrument(skip(self))]
  async fn find_authorization_request(&self, id: Uuid) -> Result<Option<AuthorizationRequestRecord>, McpOAuthError> {
    let row = sqlx::query(
      r#"
      SELECT id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
             resource, state, code_challenge, scope_omitted, requested_scopes,
             granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
             consumed_at, expires_at, created_at
      FROM mcp_oauth_authorization_requests
      WHERE id = $1
      "#,
    )
    .bind(id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.as_ref().map(Self::row_to_auth_request))
  }

  #[instrument(skip(self), fields(request_id = %request_id, user_id = %user_id))]
  async fn bind_authorization_request_session(
    &self,
    request_id: Uuid,
    user_id: UserId,
    session_id: Uuid,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let active_user =
      sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1 AND status = 'active' FOR SHARE")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if active_user.is_none() {
      return Err(McpOAuthError::InvalidGrant("account is not active".into()));
    }

    let row = sqlx::query(
      r#"
      UPDATE mcp_oauth_authorization_requests
      SET user_id = $2, session_id = $3
      WHERE id = $1
        AND code_hash IS NULL
        AND consumed_at IS NULL
        AND expires_at > now()
        AND (user_id IS NULL OR (user_id = $2 AND session_id = $3))
      RETURNING id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
                resource, state, code_challenge, scope_omitted, requested_scopes,
                granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
                consumed_at, expires_at, created_at
      "#,
    )
    .bind(request_id)
    .bind(user_id)
    .bind(session_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| {
      McpOAuthError::InvalidGrant("authorization request expired, consumed, or bound to another session".into())
    })?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Self::row_to_auth_request(&row))
  }

  #[instrument(skip(self, input), fields(request_id = %input.request_id, user_id = %input.user_id))]
  async fn issue_authorization_code_for_request(
    &self,
    input: BindAuthorizationCodeInput,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let active_user =
      sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1 AND status = 'active' FOR SHARE")
        .bind(input.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if active_user.is_none() {
      return Err(McpOAuthError::InvalidGrant("account is not active".into()));
    }

    let row = sqlx::query(
      r#"
      UPDATE mcp_oauth_authorization_requests
      SET user_id = $2,
          session_id = COALESCE($3, session_id),
          granted_scopes = $4,
          refresh_allowed = $5,
          code_hash = $6,
          code_issued_at = now()
      WHERE id = $1
        AND code_hash IS NULL
        AND consumed_at IS NULL
        AND expires_at > now()
        AND (user_id IS NULL OR (user_id = $2 AND ($3::uuid IS NULL OR session_id IS NULL OR session_id = $3)))
      RETURNING id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
                resource, state, code_challenge, scope_omitted, requested_scopes,
                granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
                consumed_at, expires_at, created_at
      "#,
    )
    .bind(input.request_id)
    .bind(input.user_id)
    .bind(input.session_id)
    .bind(&input.granted_scopes)
    .bind(input.refresh_allowed)
    .bind(&input.code_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| {
      McpOAuthError::InvalidGrant("authorization request expired, already issued, or bound to another session".into())
    })?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Self::row_to_auth_request(&row))
  }

  #[instrument(skip(self, input), fields(client_id = %input.client_id, user_id = %input.user_id))]
  async fn issue_direct_authorization_code(
    &self,
    input: DirectAuthorizationCodeInput,
  ) -> Result<AuthorizationRequestRecord, McpOAuthError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let active_user =
      sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1 AND status = 'active' FOR SHARE")
        .bind(input.user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if active_user.is_none() {
      return Err(McpOAuthError::InvalidGrant("account is not active".into()));
    }

    let row = sqlx::query(
      r#"
      INSERT INTO mcp_oauth_authorization_requests (
        csrf_token_hash, client_id, client_name, client_origin, redirect_uri, resource,
        state, code_challenge, code_challenge_method, scope_omitted, requested_scopes,
        granted_scopes, refresh_allowed, user_id, session_id, code_hash, code_issued_at, expires_at
      )
      VALUES ('', $1, $2, $3, $4, $5, NULL, $6, 'S256', FALSE, $7, $8, $9, $10, $11, $12, now(), $13)
      RETURNING id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
                resource, state, code_challenge, scope_omitted, requested_scopes,
                granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
                consumed_at, expires_at, created_at
      "#,
    )
    .bind(&input.client_id)
    .bind(&input.client_name)
    .bind(&input.client_origin)
    .bind(&input.redirect_uri)
    .bind(&input.resource)
    .bind(&input.code_challenge)
    .bind(&input.requested_scopes)
    .bind(&input.granted_scopes)
    .bind(input.refresh_allowed)
    .bind(input.user_id)
    .bind(input.session_id)
    .bind(&input.code_hash)
    .bind(input.expires_at)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Self::row_to_auth_request(&row))
  }

  #[instrument(skip_all)]
  async fn find_unconsumed_authorization_code(
    &self,
    code_hash: &str,
  ) -> Result<Option<AuthorizationRequestRecord>, McpOAuthError> {
    let row = sqlx::query(
      r#"
      SELECT id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
             resource, state, code_challenge, scope_omitted, requested_scopes,
             granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
             consumed_at, expires_at, created_at
      FROM mcp_oauth_authorization_requests
      WHERE code_hash = $1
        AND consumed_at IS NULL
        AND expires_at > now()
      "#,
    )
    .bind(code_hash)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.as_ref().map(Self::row_to_auth_request))
  }

  #[instrument(skip_all)]
  async fn burn_authorization_code(&self, code_hash: &str) -> Result<bool, McpOAuthError> {
    let result = sqlx::query(
      r#"
      UPDATE mcp_oauth_authorization_requests
      SET consumed_at = now()
      WHERE code_hash = $1 AND consumed_at IS NULL
      "#,
    )
    .bind(code_hash)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() > 0)
  }

  #[instrument(skip(self))]
  async fn cancel_authorization_request(&self, request_id: Uuid) -> Result<bool, McpOAuthError> {
    let result = sqlx::query(
      r#"
      UPDATE mcp_oauth_authorization_requests
      SET consumed_at = now()
      WHERE id = $1 AND consumed_at IS NULL
      "#,
    )
    .bind(request_id)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() > 0)
  }

  #[instrument(skip_all, fields(request_id = %request_id))]
  async fn exchange_code_for_grant(
    &self,
    request_id: Uuid,
    code_hash: &str,
    api_key_name: String,
    mcp_scopes: Vec<String>,
    granted_scopes: Vec<String>,
    now: DateTime<Utc>,
  ) -> Result<IssuedGrantTokens, McpOAuthError> {
    if mcp_scopes.is_empty() || granted_scopes.is_empty() {
      return Err(McpOAuthError::InvalidScope(
        "granted OAuth scopes cannot be empty".into(),
      ));
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Step 1: Atomically consume the single-use authorization code inside this
    // transaction so concurrent replays block and fail closed.
    let req_row = sqlx::query(
      r#"
      UPDATE mcp_oauth_authorization_requests
      SET consumed_at = $3
      WHERE id = $1
        AND code_hash = $2
        AND consumed_at IS NULL
        AND expires_at > $3
      RETURNING id, csrf_token_hash, client_id, client_name, client_origin, redirect_uri,
                resource, state, code_challenge, scope_omitted, requested_scopes,
                granted_scopes, refresh_allowed, user_id, session_id, code_issued_at,
                consumed_at, expires_at, created_at
      "#,
    )
    .bind(request_id)
    .bind(code_hash)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| McpOAuthError::InvalidGrant("authorization code invalid, expired, or already consumed".into()))?;

    let auth_req = Self::row_to_auth_request(&req_row);
    let user_id = auth_req
      .user_id
      .ok_or_else(|| McpOAuthError::InvalidGrant("authorization code is not bound to a user".into()))?;

    // Guard against scope widening relative to what the user actually consented to.
    if granted_scopes
      .iter()
      .any(|scope| !auth_req.granted_scopes.iter().any(|allowed| allowed == scope))
    {
      return Err(McpOAuthError::InvalidScope(
        "token exchange scopes exceed consented grant".into(),
      ));
    }

    let access_expires_at = now + Duration::seconds(MCP_OAUTH_ACCESS_TOKEN_TTL_SECONDS);
    let family_expires_at = now + Duration::seconds(MCP_OAUTH_GRANT_FAMILY_TTL_SECONDS);
    let access_material = generate_key_material(MCP_OAUTH_ACCESS_TOKEN_PREFIX);

    // Step 2: Lock the active user row (`FOR SHARE`) and insert `api_keys` plus
    // ONE `mcp_api_key_created` security outbox event inside the same transaction.
    let api_key = insert_api_key_in_tx(
      &mut tx,
      &NewApiKey {
        user_id,
        name: api_key_name,
        key_hash: access_material.key_hash,
        scopes: mcp_scopes,
        expires_at: Some(access_expires_at),
      },
    )
    .await
    .map_err(|err| match err {
      myoxus_application::auth::AuthError::InvalidToken => McpOAuthError::InvalidGrant("account is not active".into()),
      other => McpOAuthError::Backend(other.to_string()),
    })?;

    // Step 3: Insert the 1:1 `mcp_oauth_grants` row linked to `api_key.id`.
    let grant_row = sqlx::query(
      r#"
      INSERT INTO mcp_oauth_grants (
        api_key_id, user_id, client_id, client_name, client_origin, redirect_uri,
        resource, requested_scopes, granted_scopes, refresh_allowed, family_expires_at,
        created_at, updated_at
      )
      VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $12)
      RETURNING id, api_key_id, user_id, client_id, client_name, client_origin,
                redirect_uri, resource, requested_scopes, granted_scopes,
                refresh_allowed, family_expires_at, last_refreshed_at, created_at
      "#,
    )
    .bind(api_key.id)
    .bind(user_id)
    .bind(&auth_req.client_id)
    .bind(&auth_req.client_name)
    .bind(&auth_req.client_origin)
    .bind(&auth_req.redirect_uri)
    .bind(&auth_req.resource)
    .bind(&auth_req.requested_scopes)
    .bind(&granted_scopes)
    .bind(auth_req.refresh_allowed)
    .bind(family_expires_at)
    .bind(now)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let grant = Self::row_to_grant(&grant_row, api_key.expires_at);

    // Step 4: Optionally mint generation-1 refresh token in the same transaction.
    let refresh_token = if auth_req.refresh_allowed {
      let refresh_material = generate_key_material(MCP_OAUTH_REFRESH_TOKEN_PREFIX);
      sqlx::query(
        r#"
        INSERT INTO mcp_oauth_refresh_tokens (grant_id, token_hash, generation, expires_at, created_at)
        VALUES ($1, $2, 1, $3, $4)
        "#,
      )
      .bind(grant.id)
      .bind(&refresh_material.key_hash)
      .bind(family_expires_at)
      .bind(now)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      Some(refresh_material.plaintext)
    } else {
      None
    };

    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(
      grant_id = %grant.id,
      api_key_id = %api_key.id,
      user_id = %user_id,
      client_id = %grant.client_id,
      refresh_issued = refresh_token.is_some(),
      "issued MCP OAuth grant"
    );

    Ok(IssuedGrantTokens {
      grant,
      api_key,
      access_token: access_material.plaintext,
      refresh_token,
      access_expires_at,
    })
  }

  #[instrument(skip_all)]
  async fn recover_refresh_token(
    &self,
    refresh_token_hash: &str,
    now: DateTime<Utc>,
  ) -> Result<Option<RecoveredRefreshGrant>, McpOAuthError> {
    let row = sqlx::query(
      r#"
      SELECT rt.id AS rt_id,
             rt.generation,
             rt.consumed_at,
             rt.expires_at AS rt_expires_at,
             g.id,
             g.api_key_id,
             g.user_id,
             g.client_id,
             g.client_name,
             g.client_origin,
             g.redirect_uri,
             g.resource,
             g.requested_scopes,
             g.granted_scopes,
             g.refresh_allowed,
             g.family_expires_at,
             g.last_refreshed_at,
             g.revoked_at,
             g.created_at,
             k.expires_at AS access_expires_at,
             u.status AS user_status
      FROM mcp_oauth_refresh_tokens rt
      JOIN mcp_oauth_grants g ON g.id = rt.grant_id
      JOIN api_keys k ON k.id = g.api_key_id
      JOIN users u ON u.id = g.user_id
      WHERE rt.token_hash = $1
      "#,
    )
    .bind(refresh_token_hash)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let Some(row) = row else {
      return Ok(None);
    };

    let grant_id: Uuid = row.get("id");
    let api_key_id: Uuid = row.get("api_key_id");
    let user_id: Uuid = row.get("user_id");
    let client_id: String = row.get("client_id");
    let consumed_at: Option<DateTime<Utc>> = row.get("consumed_at");
    let rt_expires_at: DateTime<Utc> = row.get("rt_expires_at");
    let family_expires_at: DateTime<Utc> = row.get("family_expires_at");
    let revoked_at: Option<DateTime<Utc>> = row.get("revoked_at");
    let refresh_allowed: bool = row.get("refresh_allowed");
    let user_status: String = row.get("user_status");

    // Consumed refresh hashes stay retained until family expiry for reuse
    // detection; replay of any consumed generation revokes the entire family.
    if consumed_at.is_some() {
      let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
      sqlx::query("DELETE FROM api_keys WHERE id = $1")
        .bind(api_key_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      warn!(
        grant_id = %grant_id,
        user_id = %user_id,
        client_id = %client_id,
        "revoked MCP OAuth grant family after consumed refresh token replay"
      );
      return Ok(None);
    }

    if !refresh_allowed
      || revoked_at.is_some()
      || family_expires_at <= now
      || rt_expires_at <= now
      || user_status != "active"
    {
      return Ok(None);
    }

    let access_expires_at: Option<DateTime<Utc>> = row.get("access_expires_at");
    Ok(Some(RecoveredRefreshGrant {
      grant: Self::row_to_grant(&row, access_expires_at),
      refresh_token_id: row.get("rt_id"),
      generation: row.get("generation"),
    }))
  }

  #[instrument(skip_all)]
  async fn rotate_refresh_token(
    &self,
    refresh_token_hash: &str,
    narrowed_mcp_scopes: Option<Vec<String>>,
    narrowed_granted_scopes: Option<Vec<String>>,
    now: DateTime<Utc>,
  ) -> Result<RefreshedGrantTokens, McpOAuthError> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    // Lock the refresh token row first to serialize concurrent refresh attempts.
    let rt_row = sqlx::query(
      r#"
      SELECT id, grant_id, generation, consumed_at, expires_at
      FROM mcp_oauth_refresh_tokens
      WHERE token_hash = $1
      FOR UPDATE
      "#,
    )
    .bind(refresh_token_hash)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| McpOAuthError::InvalidGrant("unknown refresh token".into()))?;

    let rt_id: Uuid = rt_row.get("id");
    let grant_id: Uuid = rt_row.get("grant_id");
    let generation: i32 = rt_row.get("generation");
    let consumed_at: Option<DateTime<Utc>> = rt_row.get("consumed_at");
    let rt_expires_at: DateTime<Utc> = rt_row.get("expires_at");

    let grant_row = sqlx::query(
      r#"
      SELECT id, api_key_id, user_id, client_id, granted_scopes, refresh_allowed,
             family_expires_at, revoked_at
      FROM mcp_oauth_grants
      WHERE id = $1
      FOR UPDATE
      "#,
    )
    .bind(grant_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or_else(|| McpOAuthError::InvalidGrant("grant no longer exists".into()))?;

    let api_key_id: Uuid = grant_row.get("api_key_id");
    let user_id: Uuid = grant_row.get("user_id");
    let client_id: String = grant_row.get("client_id");
    let current_granted_scopes: Vec<String> = grant_row.get("granted_scopes");
    let refresh_allowed: bool = grant_row.get("refresh_allowed");
    let family_expires_at: DateTime<Utc> = grant_row.get("family_expires_at");
    let revoked_at: Option<DateTime<Utc>> = grant_row.get("revoked_at");

    // Reuse detection: commit family revocation before returning the error.
    if consumed_at.is_some() {
      sqlx::query("DELETE FROM api_keys WHERE id = $1")
        .bind(api_key_id)
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      warn!(
        grant_id = %grant_id,
        user_id = %user_id,
        client_id = %client_id,
        "revoked MCP OAuth grant family on refresh token reuse"
      );
      return Err(McpOAuthError::InvalidGrant("refresh token reuse detected".into()));
    }

    if !refresh_allowed || revoked_at.is_some() || family_expires_at <= now || rt_expires_at <= now {
      return Err(McpOAuthError::InvalidGrant("refresh grant expired or revoked".into()));
    }

    // Lock the active user row so suspended/deleted accounts can never refresh.
    let active_user =
      sqlx::query_scalar::<_, Uuid>("SELECT id FROM users WHERE id = $1 AND status = 'active' FOR SHARE")
        .bind(user_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if active_user.is_none() {
      return Err(McpOAuthError::InvalidGrant("account is not active".into()));
    }

    let next_granted_scopes = match narrowed_granted_scopes {
      Some(scopes) if !scopes.is_empty() => {
        if scopes
          .iter()
          .any(|scope| !current_granted_scopes.iter().any(|allowed| allowed == scope))
        {
          return Err(McpOAuthError::InvalidScope("refresh cannot widen grant scopes".into()));
        }
        scopes
      }
      _ => current_granted_scopes,
    };
    let next_mcp_scopes = match narrowed_mcp_scopes {
      Some(scopes) if !scopes.is_empty() => {
        let allowed_mcp = filter_mcp_operation_scopes(&next_granted_scopes);
        if scopes
          .iter()
          .any(|scope| !allowed_mcp.iter().any(|allowed| allowed == scope))
        {
          return Err(McpOAuthError::InvalidScope("refresh cannot widen MCP scopes".into()));
        }
        scopes
      }
      _ => filter_mcp_operation_scopes(&next_granted_scopes),
    };
    if next_mcp_scopes.is_empty() {
      return Err(McpOAuthError::InvalidScope(
        "refresh requires at least one MCP scope".into(),
      ));
    }

    // Refresh never extends `family_expires_at`.
    let access_expires_at = (now + Duration::seconds(MCP_OAUTH_ACCESS_TOKEN_TTL_SECONDS)).min(family_expires_at);
    let access_material = generate_key_material(MCP_OAUTH_ACCESS_TOKEN_PREFIX);
    let next_refresh_material = generate_key_material(MCP_OAUTH_REFRESH_TOKEN_PREFIX);

    // In-place rotation on the existing `ApiKey.id`: bypasses `SqlxApiKeyStore::create`
    // and emits ZERO duplicate `mcp_api_key_created` outbox notifications.
    let updated_key = sqlx::query(
      r#"
      UPDATE api_keys
      SET key_hash = $2,
          expires_at = $3,
          scopes = $4
      WHERE id = $1 AND user_id = $5
      "#,
    )
    .bind(api_key_id)
    .bind(&access_material.key_hash)
    .bind(access_expires_at)
    .bind(&next_mcp_scopes)
    .bind(user_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if updated_key.rows_affected() != 1 {
      return Err(McpOAuthError::InvalidGrant("bound API key no longer exists".into()));
    }

    let next_generation = generation
      .checked_add(1)
      .ok_or_else(|| McpOAuthError::InvalidGrant("refresh generation overflow".into()))?;
    let next_rt_id = sqlx::query_scalar::<_, Uuid>(
      r#"
      INSERT INTO mcp_oauth_refresh_tokens (grant_id, token_hash, generation, expires_at, created_at)
      VALUES ($1, $2, $3, $4, $5)
      RETURNING id
      "#,
    )
    .bind(grant_id)
    .bind(&next_refresh_material.key_hash)
    .bind(next_generation)
    .bind(family_expires_at)
    .bind(now)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let consumed_rt = sqlx::query(
      r#"
      UPDATE mcp_oauth_refresh_tokens
      SET consumed_at = $2,
          replaced_by_id = $3
      WHERE id = $1 AND consumed_at IS NULL
      "#,
    )
    .bind(rt_id)
    .bind(now)
    .bind(next_rt_id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if consumed_rt.rows_affected() != 1 {
      return Err(McpOAuthError::InvalidGrant("refresh token already consumed".into()));
    }

    sqlx::query(
      r#"
      UPDATE mcp_oauth_grants
      SET granted_scopes = $2,
          last_refreshed_at = $3,
          updated_at = $3
      WHERE id = $1
      "#,
    )
    .bind(grant_id)
    .bind(&next_granted_scopes)
    .bind(now)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(
      grant_id = %grant_id,
      api_key_id = %api_key_id,
      user_id = %user_id,
      generation = next_generation,
      "rotated MCP OAuth token in place"
    );

    Ok(RefreshedGrantTokens {
      grant_id,
      api_key_id,
      access_token: access_material.plaintext,
      refresh_token: next_refresh_material.plaintext,
      access_expires_at,
      granted_scopes: next_granted_scopes,
    })
  }

  #[instrument(skip_all)]
  async fn find_active_grant_by_access_key_hash(
    &self,
    key_hash: &str,
    expected_resource: &str,
    now: DateTime<Utc>,
  ) -> Result<Option<ActiveOAuthAccessKey>, McpOAuthError> {
    let row = sqlx::query(
      r#"
      SELECT k.id AS k_id,
             k.user_id AS k_user_id,
             k.name AS k_name,
             k.key_hash AS k_key_hash,
             k.scopes AS k_scopes,
             k.created_at AS k_created_at,
             k.last_used_at AS k_last_used_at,
             k.expires_at AS k_expires_at,
             g.id,
             g.api_key_id,
             g.user_id,
             g.client_id,
             g.client_name,
             g.client_origin,
             g.redirect_uri,
             g.resource,
             g.requested_scopes,
             g.granted_scopes,
             g.refresh_allowed,
             g.family_expires_at,
             g.last_refreshed_at,
             g.created_at
      FROM api_keys k
      JOIN mcp_oauth_grants g ON g.api_key_id = k.id
      JOIN users u ON u.id = k.user_id
      WHERE k.key_hash = $1
        AND g.resource = $2
        AND g.revoked_at IS NULL
        AND g.family_expires_at > $3
        AND u.status = 'active'
        AND (k.expires_at IS NULL OR k.expires_at > $3)
      LIMIT 1
      "#,
    )
    .bind(key_hash)
    .bind(expected_resource)
    .bind(now)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(row.map(|r| {
      let access_expires_at: Option<DateTime<Utc>> = r.get("k_expires_at");
      let api_key = ApiKey {
        id: r.get("k_id"),
        user_id: r.get("k_user_id"),
        name: r.get("k_name"),
        key_hash: r.get("k_key_hash"),
        scopes: r.get("k_scopes"),
        created_at: r.get("k_created_at"),
        last_used_at: r.get("k_last_used_at"),
        expires_at: access_expires_at,
      };
      let grant = Self::row_to_grant(&r, access_expires_at);
      ActiveOAuthAccessKey { api_key, grant }
    }))
  }

  #[instrument(skip(self), fields(user_id = %user_id))]
  async fn list_active_grants_for_user(
    &self,
    user_id: UserId,
    now: DateTime<Utc>,
  ) -> Result<Vec<McpOAuthGrantRecord>, McpOAuthError> {
    let rows = sqlx::query(
      r#"
      SELECT g.id,
             g.api_key_id,
             g.user_id,
             g.client_id,
             g.client_name,
             g.client_origin,
             g.redirect_uri,
             g.resource,
             g.requested_scopes,
             g.granted_scopes,
             g.refresh_allowed,
             g.family_expires_at,
             g.last_refreshed_at,
             g.created_at,
             k.expires_at AS access_expires_at
      FROM mcp_oauth_grants g
      JOIN api_keys k ON k.id = g.api_key_id
      WHERE g.user_id = $1
        AND g.revoked_at IS NULL
        AND g.family_expires_at > $2
      ORDER BY g.created_at DESC
      "#,
    )
    .bind(user_id)
    .bind(now)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(
      rows
        .iter()
        .map(|r| {
          let access_expires_at: Option<DateTime<Utc>> = r.get("access_expires_at");
          Self::row_to_grant(r, access_expires_at)
        })
        .collect(),
    )
  }

  #[instrument(skip(self), fields(grant_id = %grant_id, user_id = %user_id))]
  async fn revoke_grant_for_user(&self, grant_id: Uuid, user_id: UserId) -> Result<bool, McpOAuthError> {
    let result = sqlx::query(
      r#"
      DELETE FROM api_keys
      WHERE id IN (
        SELECT api_key_id
        FROM mcp_oauth_grants
        WHERE id = $1 AND user_id = $2
      )
      "#,
    )
    .bind(grant_id)
    .bind(user_id)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(result.rows_affected() > 0)
  }

  #[instrument(skip_all)]
  async fn revoke_by_token_hash(
    &self,
    token_hash: &str,
    expected_client_id: Option<&str>,
  ) -> Result<bool, McpOAuthError> {
    let result = sqlx::query(
      r#"
      DELETE FROM api_keys
      WHERE id IN (
        SELECT g.api_key_id
        FROM mcp_oauth_grants g
        JOIN api_keys k ON k.id = g.api_key_id
        WHERE k.key_hash = $1
          AND ($2::text IS NULL OR g.client_id = $2)
        UNION
        SELECT g.api_key_id
        FROM mcp_oauth_grants g
        JOIN mcp_oauth_refresh_tokens rt ON rt.grant_id = g.id
        WHERE rt.token_hash = $1
          AND ($2::text IS NULL OR g.client_id = $2)
      )
      "#,
    )
    .bind(token_hash)
    .bind(expected_client_id)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    Ok(result.rows_affected() > 0)
  }
}
