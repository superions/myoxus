// SPDX-License-Identifier: AGPL-3.0-or-later
//! User account, password, email, profile, preferences, avatar, and access-token GraphQL mutation handlers.

use std::sync::Arc;

use async_graphql::{Context, Result, Upload};
use bytes::Bytes;
use chrono::Utc;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::{AuthError, UpdateAuthUser};

use crate::graphql::config::append_query_params;
use crate::graphql::utils::{map_gql_error, require_session, require_session_allow_unverified};
use crate::state::ApiState;

use super::super::{
  DeleteAccount, GenerateAccessTokenInput, PasskeyCredentialType, RevealedAccessToken, TotpEnrollmentSetupType,
  TotpRecoveryCodesPayload, UpdateUserInput, UpdateUserPreferencesInput, UserPreferencesType, UserType,
};
use super::helpers::{
  assistance_mode_patch, assistance_scope_id, check_email_rate_limit, optional_bool_patch,
  optional_document_metadata_visibility_patch, optional_hotkey_overrides_patch, optional_i32_patch,
  optional_string_patch, optional_template_catalog_views_patch, optional_workbench_tool_layouts_patch,
  optional_workspace_dashboard_layouts_patch, scoped_assistance_mode, send_password_email, validate_callback_url,
};

#[instrument(skip_all)]
pub(super) async fn change_password(
  ctx: &Context<'_>,
  token: String,
  new_password: String, // API-C-01: user_id parameter is accepted for GraphQL schema compatibility
  // but intentionally ignored — the user_id is extracted from the token's DB
  // record to prevent an attacker from changing another user's password.
  user_id: Option<String>,
) -> Result<bool> {
  let state = ctx.data::<Arc<ApiState>>().map_err(|_| "Internal error")?;
  if user_id.is_some() {
    tracing::warn!(
      supplied_user_id = ?user_id,
      "change_password: ignoring client-supplied user_id, using token-bound user_id"
    );
  }
  state
    .auth()
    .change_password(&token, &new_password)
    .await
    .map_err(map_gql_error)?;
  // NOTE: user_id is not available here — it is bound to the token server-side.
  info!("successfully changed password via graphql");
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn send_change_password_email(
  ctx: &Context<'_>,
  callback_url: Option<String>,
  email: Option<String>,
) -> Result<bool> {
  send_password_email(
    ctx,
    callback_url,
    email,
    myoxus_application::ports::MailTemplate::PasswordReset,
  )
  .await
}

#[instrument(skip_all)]
pub(super) async fn send_set_password_email(
  ctx: &Context<'_>,
  callback_url: Option<String>,
  email: Option<String>,
) -> Result<bool> {
  send_password_email(
    ctx,
    callback_url,
    email,
    myoxus_application::ports::MailTemplate::SetPassword,
  )
  .await
}

#[instrument(skip_all)]
pub(super) async fn send_change_email(ctx: &Context<'_>, callback_url: String, email: Option<String>) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  check_email_rate_limit(state.as_ref(), snapshot.user.id, "send_change_email").await?;
  validate_callback_url(&callback_url, &state.config.server.origin)?;

  if snapshot.user.email_verified_at.is_none() {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }

  let token = Uuid::new_v4().to_string();
  state
    .auth()
    .store
    .create_verification_token(
      Some(snapshot.user.id),
      "ChangeEmail",
      &token,
      None,
      Utc::now() + chrono::Duration::minutes(30),
      None,
    )
    .await
    .map_err(map_gql_error)?;

  let url = append_query_params(&callback_url, &[("token", token)]);
  let target_email = email.unwrap_or(snapshot.user.email);
  let mail = state
    .auth()
    .prepare_mail_for_user(
      Some(snapshot.user.id),
      &target_email,
      myoxus_application::ports::MailTemplate::ChangeEmail,
      serde_json::json!({"url":url}),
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

#[instrument(skip_all)]
pub(super) async fn send_verify_change_email(
  ctx: &Context<'_>,
  token: String,
  email: String,
  callback_url: String,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  check_email_rate_limit(state.as_ref(), snapshot.user.id, "send_verify_change_email").await?;
  validate_callback_url(&callback_url, &state.config.server.origin)?;

  let Some(vt) = state
    .auth()
    .store
    .find_verification_token("ChangeEmail", &token, Some(snapshot.user.id))
    .await
    .map_err(map_gql_error)?
  else {
    return Err(map_gql_error(AuthError::InvalidToken));
  };
  if vt.used_at.is_some() {
    return Err(map_gql_error(AuthError::InvalidToken));
  }
  if vt.expires_at <= Utc::now() {
    return Err(map_gql_error(AuthError::ExpiredToken));
  }

  // SC-L-04: URL-decode email for consistency with change_email endpoint.
  let decoded_email = urlencoding::decode(&email).map(|s| s.to_string()).unwrap_or(email);

  if let Some(existing) = state
    .auth()
    .store
    .get_user_by_email(&decoded_email)
    .await
    .map_err(map_gql_error)?
  {
    if existing.id != snapshot.user.id {
      return Err(map_gql_error(AuthError::ActionForbidden));
    } else {
      return Err(map_gql_error(AuthError::InvalidInput(
        "same email provided".to_string(),
      )));
    }
  }

  let verify_token = Uuid::new_v4().to_string();
  state
    .auth()
    .store
    .create_verification_token(
      Some(snapshot.user.id),
      "VerifyEmail",
      &verify_token,
      None,
      Utc::now() + chrono::Duration::minutes(30),
      None,
    )
    .await
    .map_err(map_gql_error)?;

  let url = append_query_params(
    &callback_url,
    &[("token", verify_token), ("email", decoded_email.clone())],
  );
  // The destination is new; all presentation comes from the requesting account.
  let mail = state
    .auth()
    .prepare_mail_for_user(
      Some(snapshot.user.id),
      &decoded_email,
      myoxus_application::ports::MailTemplate::VerifyEmail,
      serde_json::json!({"url":url}),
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

#[instrument(skip_all)]
pub(super) async fn send_verify_email(ctx: &Context<'_>, callback_url: String) -> Result<bool> {
  // P42-B-02: Use unverified session — unverified users must be able to request verification.
  let (state, snapshot) = require_session_allow_unverified(ctx).await?;
  check_email_rate_limit(state.as_ref(), snapshot.user.id, "send_verify_email").await?;
  validate_callback_url(&callback_url, &state.config.server.origin)?;

  let token = Uuid::new_v4().to_string();
  state
    .auth()
    .store
    .create_verification_token(
      Some(snapshot.user.id),
      "VerifyEmail",
      &token,
      None,
      Utc::now() + chrono::Duration::minutes(30),
      None,
    )
    .await
    .map_err(map_gql_error)?;

  let url = append_query_params(&callback_url, &[("token", token)]);
  let mail = state
    .auth()
    .prepare_mail_for_user(
      Some(snapshot.user.id),
      &snapshot.user.email,
      myoxus_application::ports::MailTemplate::VerifyEmail,
      serde_json::json!({"url":url}),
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

#[instrument(skip_all)]
pub(super) async fn update_profile(ctx: &Context<'_>, input: UpdateUserInput) -> Result<UserType> {
  let (state, snapshot) = require_session(ctx).await?;
  let user = state
    .auth()
    .update_profile(
      snapshot.user.id,
      UpdateAuthUser {
        name: Some(input.name),
        ..Default::default()
      },
    )
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, "successfully updated profile via graphql");
  Ok(user.into())
}

#[instrument(skip_all)]
pub(super) async fn update_preferences(
  ctx: &Context<'_>,
  input: UpdateUserPreferencesInput,
) -> Result<UserPreferencesType> {
  let (state, snapshot) = require_session(ctx).await?;
  let editor_font_size = optional_i32_patch(input.editor_font_size)
    .map(|value| {
      value
        .map(|size| {
          u8::try_from(size).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid editorFontSize".to_string())))
        })
        .transpose()
    })
    .transpose()?;
  let record = state
    .auth()
    .patch_user_preferences(
      snapshot.user.id,
      myoxus_application::auth::UserPreferencesPatch {
        saved_setups: Vec::new(),
        assistance_mode: assistance_mode_patch(input.assistance_mode),
        workspace_assistance_overrides: input
          .workspace_assistance_overrides
          .unwrap_or_default()
          .into_iter()
          .map(|value| {
            Ok(myoxus_application::auth::WorkspaceAssistancePatch {
              workspace_id: assistance_scope_id(&value.workspace_id)?,
              mode: scoped_assistance_mode(value.mode)?,
            })
          })
          .collect::<Result<Vec<_>>>()?,
        project_assistance_overrides: input
          .project_assistance_overrides
          .unwrap_or_default()
          .into_iter()
          .map(|value| {
            Ok(myoxus_application::auth::ProjectAssistancePatch {
              workspace_id: assistance_scope_id(&value.workspace_id)?,
              project_id: assistance_scope_id(&value.project_id)?,
              mode: scoped_assistance_mode(value.mode)?,
            })
          })
          .collect::<Result<Vec<_>>>()?,
        locale: optional_string_patch(input.locale),
        default_document_language: optional_string_patch(input.default_document_language),
        timezone: optional_string_patch(input.timezone),
        date_format: optional_string_patch(input.date_format),
        time_format: optional_string_patch(input.time_format),
        receive_invitation_email: optional_bool_patch(input.receive_invitation_email),
        receive_mention_email: optional_bool_patch(input.receive_mention_email),
        receive_comment_email: optional_bool_patch(input.receive_comment_email),
        notify_created_documents: optional_bool_patch(input.notify_created_documents),
        journal_first_day_of_week: optional_string_patch(input.journal_first_day_of_week),
        journal_show_calendar_weeks: optional_bool_patch(input.journal_show_calendar_weeks),
        color_mode: optional_string_patch(input.color_mode),
        show_linked_documents: optional_bool_patch(input.show_linked_documents),
        image_antialiasing: optional_bool_patch(input.image_antialiasing),
        noisy_background: optional_bool_patch(input.noisy_background),
        editor_font_family: optional_string_patch(input.editor_font_family),
        editor_custom_font_family: optional_string_patch(input.editor_custom_font_family),
        editor_font_size,
        new_document_mode: optional_string_patch(input.new_document_mode),
        full_width_layout: optional_bool_patch(input.full_width_layout),
        open_document_mode: optional_string_patch(input.open_document_mode),
        edgeless_default_theme: optional_string_patch(input.edgeless_default_theme),
        word_doc_show_ruler: optional_bool_patch(input.word_doc_show_ruler),
        word_doc_show_page_guides: optional_bool_patch(input.word_doc_show_page_guides),
        telemetry_enabled: optional_bool_patch(input.telemetry_enabled),
        ai_model_id: optional_string_patch(input.ai_model_id),
        ai_reasoning_enabled: optional_bool_patch(input.ai_reasoning_enabled),
        ai_reasoning_effort: optional_string_patch(input.ai_reasoning_effort),
        document_metadata_header_visibility: optional_document_metadata_visibility_patch(
          input.document_metadata_header_visibility,
        )?,
        workbench_tool_layouts: optional_workbench_tool_layouts_patch(input.workbench_tool_layouts)?,
        workspace_dashboard_layouts: optional_workspace_dashboard_layouts_patch(input.workspace_dashboard_layouts)?,
        template_catalog_views: optional_template_catalog_views_patch(input.template_catalog_views)?,
        keymap_preset: optional_string_patch(input.keymap_preset),
        hotkey_overrides: optional_hotkey_overrides_patch(input.hotkey_overrides)?,
      },
    )
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, "successfully updated user preferences via graphql");
  Ok(super::super::user::map_user_preferences(&state, record).await)
}

#[instrument(skip_all)]
pub(super) async fn upload_avatar(ctx: &Context<'_>, avatar: Upload) -> Result<UserType> {
  let (state, snapshot) = require_session(ctx).await?;
  let upload = avatar.value(ctx)?;
  let upload_content_type = upload.content_type.clone();
  use std::io::Read;
  let mut buffer = Vec::new();
  let mut file = upload.content;
  file.read_to_end(&mut buffer).map_err(|e| {
    tracing::error!(user_id = %snapshot.user.id, error = %e, "failed to read avatar upload content");
    map_gql_error(AuthError::Storage(e.to_string()))
  })?;
  // SC-L-01: Detect actual MIME type from bytes, fall back to upload header, then "image/png".
  let content_type = infer::get(&buffer)
    .map(|kind| kind.mime_type().to_string())
    .or(upload_content_type)
    .unwrap_or_else(|| "image/png".to_string());
  if !content_type.starts_with("image/") {
    warn!(user_id = %snapshot.user.id, content_type = %content_type, "rejected invalid avatar file type");
    return Err(map_gql_error(AuthError::InvalidInput("Invalid file type".into())));
  }
  let user = state
    .auth()
    .upload_avatar(snapshot.user.id, Bytes::from(buffer), &content_type)
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, "successfully uploaded avatar via graphql");
  Ok(user.into())
}

#[instrument(skip_all)]
pub(super) async fn delete_account(ctx: &Context<'_>) -> Result<DeleteAccount> {
  let (state, snapshot) = require_session(ctx).await?;
  state
    .admin_users()
    .delete(
      snapshot.user.id,
      myoxus_domain::audit::AuditActor::user(snapshot.user.id, snapshot.user.email.clone()),
      "graphql-self-service",
    )
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, "successfully DELETED account via graphql");
  Ok(DeleteAccount { success: true })
}

#[instrument(skip_all)]
pub(super) async fn generate_user_access_token(
  ctx: &Context<'_>,
  input: GenerateAccessTokenInput,
) -> Result<RevealedAccessToken> {
  let (state, snapshot) = require_session(ctx).await?;
  let (token, raw) = state
    .auth()
    .create_access_token(snapshot.user.id, input.name, input.expires_at)
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, token_id = %token.id, "successfully generated access token");
  Ok(RevealedAccessToken {
    id: token.id,
    name: token.name,
    created_at: token.created_at,
    expires_at: token.expires_at,
    token: raw,
  })
}

fn map_mfa_gql_error(err: myoxus_application::auth::MfaError) -> async_graphql::Error {
  use myoxus_application::auth::MfaError;
  match err {
    MfaError::InvalidCode => map_gql_error(AuthError::InvalidInput("Invalid verification code".into())),
    MfaError::CodeReplayed => map_gql_error(AuthError::InvalidInput(
      "Verification code has already been used; wait for the next code".into(),
    )),
    MfaError::EnrollmentNotPending => map_gql_error(AuthError::InvalidInput("No pending MFA enrollment found".into())),
    MfaError::NotEnabled => map_gql_error(AuthError::InvalidInput("MFA is not enabled".into())),
    MfaError::AlreadyEnabled => map_gql_error(AuthError::InvalidInput("MFA is already enabled".into())),
    MfaError::ChallengeExpired => map_gql_error(AuthError::AuthenticationRequired),
    MfaError::TooManyAttempts => map_gql_error(AuthError::ActionForbidden),
    MfaError::EnrollmentRequired => map_gql_error(AuthError::ActionForbidden),
    MfaError::Storage(msg) => map_gql_error(AuthError::Storage(msg)),
  }
}

#[instrument(skip_all)]
pub(super) async fn begin_totp_enrollment(ctx: &Context<'_>) -> Result<TotpEnrollmentSetupType> {
  let (state, snapshot) = require_session(ctx).await?;
  let mfa = state
    .mfa_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("MFA service is not configured".into())))?;
  let policy = state.effective_config().await.mfa_policy();
  let setup = mfa
    .begin_totp_enrollment(snapshot.user.id, &snapshot.user.email, &policy.issuer)
    .await
    .map_err(map_mfa_gql_error)?;
  Ok(TotpEnrollmentSetupType {
    secret: setup.secret_base32,
    otpauth_uri: setup.otpauth_uri,
    issuer: setup.issuer,
  })
}

#[instrument(skip_all)]
pub(super) async fn confirm_totp_enrollment(ctx: &Context<'_>, code: String) -> Result<TotpRecoveryCodesPayload> {
  let (state, snapshot) = require_session(ctx).await?;
  let mfa = state
    .mfa_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("MFA service is not configured".into())))?;
  let recovery_codes = mfa
    .confirm_totp_enrollment(snapshot.user.id, &code)
    .await
    .map_err(map_mfa_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.mfa.enrolled",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  );
  state.audit_recorder().record(event).await;
  info!(user_id = %snapshot.user.id, "enabled local TOTP MFA");
  Ok(TotpRecoveryCodesPayload { recovery_codes })
}

#[instrument(skip_all)]
pub(super) async fn regenerate_mfa_recovery_codes(ctx: &Context<'_>, code: String) -> Result<TotpRecoveryCodesPayload> {
  let (state, snapshot) = require_session(ctx).await?;
  let mfa = state
    .mfa_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("MFA service is not configured".into())))?;
  let recovery_codes = mfa
    .regenerate_recovery_codes(snapshot.user.id, &code)
    .await
    .map_err(map_mfa_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.mfa.recovery_codes_regenerated",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  );
  state.audit_recorder().record(event).await;
  Ok(TotpRecoveryCodesPayload { recovery_codes })
}

#[instrument(skip_all)]
pub(super) async fn disable_totp_mfa(ctx: &Context<'_>, code: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let mfa = state
    .mfa_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("MFA service is not configured".into())))?;
  mfa
    .disable_totp(snapshot.user.id, &code)
    .await
    .map_err(map_mfa_gql_error)?;
  state
    .auth()
    .rotate_user_session_epoch_for_mfa(snapshot.user.id)
    .await
    .map_err(map_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.mfa.disabled",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  );
  state.audit_recorder().record(event).await;
  info!(user_id = %snapshot.user.id, "disabled local TOTP MFA and rotated session epoch");
  Ok(true)
}

fn map_webauthn_gql_error(err: myoxus_application::auth::WebAuthnError) -> async_graphql::Error {
  use myoxus_application::auth::WebAuthnError;
  match err {
    WebAuthnError::CredentialNotFound => map_gql_error(AuthError::NotFound("passkey credential not found".into())),
    WebAuthnError::InvalidLabel(msg) => map_gql_error(AuthError::InvalidInput(msg)),
    other => map_gql_error(AuthError::Storage(other.to_string())),
  }
}

#[instrument(skip_all)]
pub(super) async fn rename_passkey(
  ctx: &Context<'_>,
  id: async_graphql::ID,
  label: String,
) -> Result<PasskeyCredentialType> {
  let (state, snapshot) = require_session(ctx).await?;
  let cred_id =
    Uuid::parse_str(id.as_str()).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid passkey id".into())))?;
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("WebAuthn service is not configured".into())))?;
  let updated = webauthn
    .rename_credential(snapshot.user.id, cred_id, &label)
    .await
    .map_err(map_webauthn_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.webauthn.renamed",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  )
  .with_metadata(serde_json::json!({
    "credentialId": updated.id,
    "label": updated.label,
  }));
  state.audit_recorder().record(event).await;
  Ok(updated.into())
}

#[instrument(skip_all)]
pub(super) async fn delete_passkey(ctx: &Context<'_>, id: async_graphql::ID) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let cred_id =
    Uuid::parse_str(id.as_str()).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid passkey id".into())))?;
  let webauthn = state
    .webauthn_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("WebAuthn service is not configured".into())))?;
  webauthn
    .delete_credential(snapshot.user.id, cred_id)
    .await
    .map_err(map_webauthn_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.webauthn.deleted",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  )
  .with_metadata(serde_json::json!({
    "credentialId": cred_id,
  }));
  state.audit_recorder().record(event).await;
  info!(user_id = %snapshot.user.id, credential_id = %cred_id, "deleted passkey credential");
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn revoke_active_session(ctx: &Context<'_>, session_id: async_graphql::ID) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let target_id = Uuid::parse_str(session_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid sessionId".into())))?;
  state
    .auth()
    .revoke_user_session(snapshot.user.id, target_id)
    .await
    .map_err(map_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.session.revoked",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  )
  .with_metadata(serde_json::json!({
    "sessionId": target_id,
    "isCurrent": target_id == snapshot.session.id,
  }));
  state.audit_recorder().record(event).await;
  info!(user_id = %snapshot.user.id, session_id = %target_id, "revoked active session");
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn revoke_other_sessions(ctx: &Context<'_>) -> Result<i32> {
  let (state, snapshot) = require_session(ctx).await?;
  let commit = state
    .auth()
    .revoke_other_user_sessions(snapshot.user.id, snapshot.session.id)
    .await
    .map_err(map_gql_error)?;

  let event = myoxus_domain::audit::AuditEvent::mutation(
    "auth.sessions.revoked_others",
    myoxus_domain::audit::AuditCategory::Auth,
    Some(myoxus_domain::audit::AuditTarget::entity(
      "user",
      snapshot.user.id,
      None,
    )),
    myoxus_domain::audit::AuditActor::user(snapshot.user.id, None),
    None,
    None,
  )
  .with_metadata(serde_json::json!({
    "keepSessionId": snapshot.session.id,
    "revokedCount": commit.revoked_count,
  }));
  state.audit_recorder().record(event).await;
  info!(
    user_id = %snapshot.user.id,
    keep_session_id = %snapshot.session.id,
    revoked_count = commit.revoked_count,
    "revoked other active sessions"
  );
  Ok(commit.revoked_count as i32)
}
