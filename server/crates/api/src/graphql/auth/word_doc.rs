// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! GraphQL types, queries, and explicit mutations for native collaborative Text
//! documents (`WordDocument`).
//!
//! All GraphQL enums use `#[graphql(rename_items = "PascalCase")]` to satisfy
//! `all_graphql_enums_use_canonical_casing`.

use async_graphql::{Context, Enum, Error, ID, InputObject, Result, SimpleObject};
use chrono::{DateTime, Utc};
use myoxus_application::{
  auth::{AuthError, UserPreferenceDefaults},
  permission::{AccessController, DocResource, WorkspaceResource},
  text_doc::{
    BlankTextDocOptions, TextDocImportError, TextDocMaterializeError, TextDocPackageSelection, TextDocServiceError,
    TextDocStoredRecord,
  },
};
use myoxus_domain::{
  entities::DocEditorKind,
  permission::{DocAction, WorkspaceAction},
  text_doc::{TextDocEditProtection, TextDocPackageFlavor, TextDocProtectedFlags},
};
use tracing::instrument;
use uuid::Uuid;

use crate::{
  graphql::utils::{map_gql_error, require_session, resolve_doc_id},
  handlers::docx::resolve_workspace_word_fonts,
  state::ApiState,
  text_doc_mcp::publish_text_doc_lifecycle_commit,
};

/// OOXML package flavor stored for a native `WordDocument`.
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
#[graphql(name = "WordDocPackageFlavor", rename_items = "PascalCase")]
pub enum WordDocPackageFlavorType {
  Docx,
  Docm,
  Dotx,
  Dotm,
}

impl From<TextDocPackageFlavor> for WordDocPackageFlavorType {
  fn from(value: TextDocPackageFlavor) -> Self {
    match value {
      TextDocPackageFlavor::Docx => Self::Docx,
      TextDocPackageFlavor::Docm => Self::Docm,
      TextDocPackageFlavor::Dotx => Self::Dotx,
      TextDocPackageFlavor::Dotm => Self::Dotm,
    }
  }
}

/// Active Word `w:documentProtection` edit restriction mode.
#[derive(Enum, Copy, Clone, Eq, PartialEq, Debug)]
#[graphql(name = "WordDocEditProtection", rename_items = "PascalCase")]
pub enum WordDocEditProtectionType {
  ReadOnly,
  Comments,
  TrackedChanges,
  Forms,
  FormattingOnly,
}

impl From<TextDocEditProtection> for WordDocEditProtectionType {
  fn from(value: TextDocEditProtection) -> Self {
    match value {
      TextDocEditProtection::ReadOnly => Self::ReadOnly,
      TextDocEditProtection::Comments => Self::Comments,
      TextDocEditProtection::TrackedChanges => Self::TrackedChanges,
      TextDocEditProtection::Forms => Self::Forms,
      TextDocEditProtection::FormattingOnly => Self::FormattingOnly,
    }
  }
}

/// Maximum password length accepted by `unlockWordDocProtection`.
const MAX_PROTECTION_PASSWORD_BYTES: usize = 1024;

/// Structured protection, signature, privacy, and mail-merge state of a `WordDocument`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "WordDocProtectedFlagsType")]
pub struct WordDocProtectedFlagsType {
  pub signed: bool,
  pub write_protected: bool,
  pub edit_restriction: Option<WordDocEditProtectionType>,
  pub protect_formatting: bool,
  pub has_password_hash: bool,
  pub is_protected: bool,
  pub can_unlock_in_place: bool,
}

impl From<TextDocProtectedFlags> for WordDocProtectedFlagsType {
  fn from(flags: TextDocProtectedFlags) -> Self {
    let is_protected = !flags.is_empty();
    let can_unlock_in_place = is_protected && !flags.signed && !flags.write_protected;
    Self {
      signed: flags.signed,
      write_protected: flags.write_protected,
      edit_restriction: flags.edit_restriction.map(Into::into),
      protect_formatting: flags.protect_formatting,
      has_password_hash: flags.has_password_hash,
      is_protected,
      can_unlock_in_place,
    }
  }
}

/// Metadata snapshot returned by `wordDocInfo`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "WordDocInfoType")]
pub struct WordDocInfoType {
  pub workspace_id: ID,
  /// Canonical workspace-scoped document key (`docs.external_id`).
  pub doc_id: String,
  pub title: String,
  pub edited: bool,
  pub source_format: String,
  pub package_flavor: WordDocPackageFlavorType,
  pub original_package_bytes: i64,
  pub head_package_bytes: i64,
  pub protected_flags: WordDocProtectedFlagsType,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

impl WordDocInfoType {
  fn from_record(
    record: TextDocStoredRecord,
    external_id: String,
    created_at: DateTime<Utc>,
    original_package_bytes: u64,
  ) -> Self {
    Self {
      workspace_id: ID::from(record.workspace_id.to_string()),
      doc_id: external_id,
      title: record.title,
      edited: record.edited,
      source_format: record.selected_package.source_format,
      package_flavor: record.selected_package.package_flavor.into(),
      original_package_bytes: i64::try_from(original_package_bytes).unwrap_or(i64::MAX),
      head_package_bytes: i64::try_from(record.selected_package.package_bytes).unwrap_or(i64::MAX),
      protected_flags: record.protected_flags.into(),
      created_at,
      updated_at: record.updated_at,
    }
  }
}

/// Result returned by `createWordDoc`, `duplicateWordDoc`, and `instantiateWordDocTemplate`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "WordDocMutationResultType")]
pub struct WordDocMutationResultType {
  /// Canonical workspace-scoped document key (`docs.external_id`).
  pub doc_id: String,
  pub title: String,
  pub package_flavor: WordDocPackageFlavorType,
  pub protected_flags: WordDocProtectedFlagsType,
}

/// Result returned by `renameWordDoc`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "RenameWordDocResultType")]
pub struct RenameWordDocResultType {
  /// Canonical workspace-scoped document key (`docs.external_id`).
  pub doc_id: String,
  pub title: String,
}

/// Result returned by `unlockWordDocProtection`.
#[derive(SimpleObject, Clone, Debug)]
#[graphql(name = "UnlockWordDocProtectionResultType")]
pub struct UnlockWordDocProtectionResultType {
  /// Canonical workspace-scoped document key (`docs.external_id`).
  pub doc_id: String,
  pub protected_flags: WordDocProtectedFlagsType,
}

#[derive(InputObject, Debug)]
#[graphql(name = "CreateWordDocInput")]
pub struct CreateWordDocInput {
  pub workspace_id: ID,
  pub title: Option<String>,
  pub folder_id: Option<String>,
  pub locale: Option<String>,
}

#[derive(InputObject, Debug)]
#[graphql(name = "RenameWordDocInput")]
pub struct RenameWordDocInput {
  pub workspace_id: ID,
  pub doc_id: ID,
  pub title: String,
}

#[derive(InputObject, Debug)]
#[graphql(name = "DuplicateWordDocInput")]
pub struct DuplicateWordDocInput {
  pub workspace_id: ID,
  pub doc_id: ID,
  pub title: Option<String>,
  pub folder_id: Option<String>,
  /// When `true`, strips digital signatures, `w:writeProtection`,
  /// `w:documentProtection`, and comments ("Edit copy").
  #[graphql(default)]
  pub edit_copy: bool,
  /// Explicit consent to drop unusable mail-merge links when materializing a copy.
  #[graphql(default)]
  pub discard_mail_merge: bool,
}

#[derive(InputObject, Debug)]
#[graphql(name = "InstantiateWordDocTemplateInput")]
pub struct InstantiateWordDocTemplateInput {
  pub workspace_id: ID,
  pub template_doc_id: ID,
  pub title: Option<String>,
  pub folder_id: Option<String>,
}

#[derive(InputObject)]
#[graphql(name = "UnlockWordDocProtectionInput")]
pub struct UnlockWordDocProtectionInput {
  pub workspace_id: ID,
  pub doc_id: ID,
  pub password: Option<String>,
}

fn parse_workspace_id(raw: &ID) -> Result<Uuid> {
  Uuid::parse_str(raw.as_str()).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".into())))
}

fn map_word_doc_gql_error(err: TextDocServiceError) -> Error {
  match err {
    TextDocServiceError::Auth(auth_err) => map_gql_error(auth_err),
    TextDocServiceError::Import(import_err) => match import_err {
      TextDocImportError::InvalidPassword => map_gql_error(AuthError::InvalidInput("WORD_DOC_INVALID_PASSWORD".into())),
      TextDocImportError::PasswordRequired => {
        map_gql_error(AuthError::InvalidInput("WORD_DOC_PASSWORD_REQUIRED".into()))
      }
      TextDocImportError::TooLarge => map_gql_error(AuthError::InvalidInput("WORD_DOC_TOO_LARGE".into())),
      TextDocImportError::MacroNotAllowed(_) | TextDocImportError::MimePolicyDenied(_) => {
        map_gql_error(AuthError::InvalidInput("WORD_DOC_MIME_BLOCKED".into()))
      }
      _ => map_gql_error(AuthError::InvalidInput("WORD_DOC_IMPORT_FAILED".into())),
    },
    TextDocServiceError::Materialize(mat_err) => match mat_err {
      TextDocMaterializeError::MailMerge(_) => {
        map_gql_error(AuthError::InvalidInput("WORD_DOC_MAIL_MERGE_CONSENT_REQUIRED".into()))
      }
      _ => map_gql_error(AuthError::Storage("word document materialization failed".into())),
    },
  }
}

async fn resolve_actor_locale(state: &ApiState, user_id: Uuid, override_locale: Option<String>) -> String {
  if let Some(locale) = override_locale.map(|v| v.trim().to_string()).filter(|v| !v.is_empty()) {
    return locale;
  }
  let defaults = UserPreferenceDefaults {
    locale: state.config.i18n.default_locale.clone(),
    ..Default::default()
  };
  if let Ok(prefs) = state.auth().get_user_preferences(user_id).await {
    return prefs.values.resolve(&defaults).locale;
  }
  defaults.locale
}

/// Assert workspace read permission BEFORE resolving a document key so
/// non-members cannot probe document existence across workspaces.
async fn assert_workspace_read(state: &ApiState, user_id: Uuid, workspace_id: Uuid) -> Result<()> {
  state
    .permission_service()
    .assert(&WorkspaceResource { user_id, workspace_id }, WorkspaceAction::Read)
    .await
    .map_err(map_gql_error)
}

/// Query: `wordDocInfo(workspaceId: ID!, docId: ID!): WordDocInfoType!`
#[instrument(skip_all)]
pub async fn word_doc_info(ctx: &Context<'_>, workspace_id: ID, doc_id: ID) -> Result<WordDocInfoType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&workspace_id)?;
  assert_workspace_read(&state, snapshot.user.id, workspace_uuid).await?;
  let doc_uuid = resolve_doc_id(&state, workspace_uuid, doc_id.as_str()).await?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  let service = state.word_doc_service();
  let record = service
    .read_record(&source, TextDocPackageSelection::Current)
    .await
    .map_err(map_gql_error)?;
  let original_package_bytes = if record.original_package_id == record.head_package_id {
    record.selected_package.package_bytes
  } else {
    service
      .read_record(&source, TextDocPackageSelection::Original)
      .await
      .map_err(map_gql_error)?
      .selected_package
      .package_bytes
  };
  let meta = state
    .doc()
    .get_doc_metadata(doc_uuid)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::NotFound("document".into())))?;
  Ok(WordDocInfoType::from_record(
    record,
    meta.external_id,
    meta.created_at,
    original_package_bytes,
  ))
}

/// Mutation: `createWordDoc(input: CreateWordDocInput!): WordDocMutationResultType!`
#[instrument(skip_all)]
pub async fn create_word_doc(ctx: &Context<'_>, input: CreateWordDocInput) -> Result<WordDocMutationResultType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&input.workspace_id)?;
  let locale = resolve_actor_locale(&state, snapshot.user.id, input.locale).await;
  let (body_font, heading_font) = resolve_workspace_word_fonts(&state, workspace_uuid).await;
  let title = input
    .title
    .as_deref()
    .map(str::trim)
    .filter(|t| !t.is_empty())
    .unwrap_or("Untitled")
    .to_string();
  let folder_id = input.folder_id.and_then(|f| {
    let trimmed = f.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });

  let created = state
    .word_doc_service()
    .create_blank(
      workspace_uuid,
      snapshot.user.id,
      BlankTextDocOptions {
        title,
        folder_id,
        locale: Some(locale),
        body_font,
        heading_font,
        doc_kind: None,
      },
    )
    .await
    .map_err(map_gql_error)?;

  publish_text_doc_lifecycle_commit(&state, workspace_uuid, snapshot.user.id, &created.commit).await;

  Ok(WordDocMutationResultType {
    doc_id: created.commit.document.external_id,
    title: created.commit.document.title,
    package_flavor: created.package_flavor.into(),
    protected_flags: created.protected_flags.into(),
  })
}

/// Mutation: `renameWordDoc(input: RenameWordDocInput!): RenameWordDocResultType!`
///
/// Renames the canonical SQL `docs.title` + workspace-root `meta.pages` via
/// `DocService::rename_page` under `DocAction::Update` without mutating the
/// original package bytes when `edited = false` (preserving digital signatures).
#[instrument(skip_all)]
pub async fn rename_word_doc(ctx: &Context<'_>, input: RenameWordDocInput) -> Result<RenameWordDocResultType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&input.workspace_id)?;
  assert_workspace_read(&state, snapshot.user.id, workspace_uuid).await?;
  let doc_uuid = resolve_doc_id(&state, workspace_uuid, input.doc_id.as_str()).await?;
  let resource = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  state
    .permission_service()
    .assert(&resource, DocAction::Update)
    .await
    .map_err(map_gql_error)?;

  let meta = state
    .doc()
    .get_doc_metadata(doc_uuid)
    .await
    .map_err(map_gql_error)?
    .filter(|doc| doc.workspace_id == Some(workspace_uuid))
    .ok_or_else(|| map_gql_error(AuthError::NotFound("document".into())))?;
  if meta.blocked {
    return Err(map_gql_error(AuthError::ActionForbidden));
  }
  if meta.editor_kind != DocEditorKind::TextDocument {
    return Err(map_gql_error(AuthError::InvalidInput(
      "WORD_DOC_NOT_A_WORD_DOCUMENT".into(),
    )));
  }

  let trimmed = input.title.trim();
  if trimmed.is_empty() || trimmed.chars().count() > 256 {
    return Err(map_gql_error(AuthError::InvalidInput("WORD_DOC_INVALID_TITLE".into())));
  }

  let commit = state
    .doc()
    .rename_page(workspace_uuid, doc_uuid, snapshot.user.id, trimmed.to_string(), None)
    .await
    .map_err(map_gql_error)?;

  publish_text_doc_lifecycle_commit(&state, workspace_uuid, snapshot.user.id, &commit).await;

  Ok(RenameWordDocResultType {
    doc_id: commit.document.external_id,
    title: commit.document.title,
  })
}

/// Mutation: `duplicateWordDoc(input: DuplicateWordDocInput!): WordDocMutationResultType!`
#[instrument(skip_all)]
pub async fn duplicate_word_doc(ctx: &Context<'_>, input: DuplicateWordDocInput) -> Result<WordDocMutationResultType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&input.workspace_id)?;
  assert_workspace_read(&state, snapshot.user.id, workspace_uuid).await?;
  let doc_uuid = resolve_doc_id(&state, workspace_uuid, input.doc_id.as_str()).await?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  let title = input.title.as_deref().map(str::trim).unwrap_or("");
  let folder_id = input.folder_id.and_then(|f| {
    let trimmed = f.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });

  let created = if input.edit_copy {
    state
      .word_doc_service()
      .edit_copy(&source, title, folder_id, input.discard_mail_merge)
      .await
  } else {
    state
      .word_doc_service()
      .duplicate(&source, title, folder_id, input.discard_mail_merge)
      .await
  }
  .map_err(map_word_doc_gql_error)?;

  publish_text_doc_lifecycle_commit(&state, workspace_uuid, snapshot.user.id, &created.commit).await;

  Ok(WordDocMutationResultType {
    doc_id: created.commit.document.external_id,
    title: created.commit.document.title,
    package_flavor: created.package_flavor.into(),
    protected_flags: created.protected_flags.into(),
  })
}

/// Mutation: `instantiateWordDocTemplate(input: InstantiateWordDocTemplateInput!): WordDocMutationResultType!`
#[instrument(skip_all)]
pub async fn instantiate_word_doc_template(
  ctx: &Context<'_>,
  input: InstantiateWordDocTemplateInput,
) -> Result<WordDocMutationResultType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&input.workspace_id)?;
  assert_workspace_read(&state, snapshot.user.id, workspace_uuid).await?;
  let doc_uuid = resolve_doc_id(&state, workspace_uuid, input.template_doc_id.as_str()).await?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  let title = input.title.as_deref().map(str::trim).unwrap_or("");
  let folder_id = input.folder_id.and_then(|f| {
    let trimmed = f.trim();
    (!trimmed.is_empty()).then(|| trimmed.to_string())
  });

  let created = state
    .word_doc_service()
    .instantiate_dotx(&source, title, folder_id)
    .await
    .map_err(map_word_doc_gql_error)?;

  publish_text_doc_lifecycle_commit(&state, workspace_uuid, snapshot.user.id, &created.commit).await;

  Ok(WordDocMutationResultType {
    doc_id: created.commit.document.external_id,
    title: created.commit.document.title,
    package_flavor: created.package_flavor.into(),
    protected_flags: created.protected_flags.into(),
  })
}

/// Mutation: `unlockWordDocProtection(input: UnlockWordDocProtectionInput!): UnlockWordDocProtectionResultType!`
#[instrument(skip_all)]
pub async fn unlock_word_doc_protection(
  ctx: &Context<'_>,
  mut input: UnlockWordDocProtectionInput,
) -> Result<UnlockWordDocProtectionResultType> {
  let password = input
    .password
    .take()
    .map(zeroize::Zeroizing::new)
    .unwrap_or_else(|| zeroize::Zeroizing::new(String::new()));
  if password.len() > MAX_PROTECTION_PASSWORD_BYTES {
    return Err(map_gql_error(AuthError::InvalidInput(
      "WORD_DOC_INVALID_PASSWORD".into(),
    )));
  }
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = parse_workspace_id(&input.workspace_id)?;
  assert_workspace_read(&state, snapshot.user.id, workspace_uuid).await?;
  let doc_uuid = resolve_doc_id(&state, workspace_uuid, input.doc_id.as_str()).await?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  state
    .permission_service()
    .assert(&source, DocAction::Update)
    .await
    .map_err(map_gql_error)?;
  let external_id = state
    .doc()
    .get_doc_metadata(doc_uuid)
    .await
    .map_err(map_gql_error)?
    .filter(|doc| doc.workspace_id == Some(workspace_uuid))
    .map(|doc| doc.external_id)
    .ok_or_else(|| map_gql_error(AuthError::NotFound("document".into())))?;

  let _unlocked = state
    .word_doc_service()
    .unlock_protection(&source, password)
    .await
    .map_err(map_word_doc_gql_error)?;

  state.resource_updates.wake(workspace_uuid);
  crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(state.clone());

  Ok(UnlockWordDocProtectionResultType {
    doc_id: external_id,
    protected_flags: TextDocProtectedFlags::default().into(),
  })
}
