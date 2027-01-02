// SPDX-License-Identifier: AGPL-3.0-or-later
//! Comment, reply, mention, thread-read, and notification GraphQL mutation handlers.

use async_graphql::{Context, ID, Result};
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_application::comment::SelectionAnchor as SelectionAnchorModel;
use myoxus_application::permission::{AccessController, DocResource, WorkspaceResource};
use myoxus_application::text_doc::TextDocPackageSelection;
use myoxus_application::text_doc::comments::{
  TextDocCommentAnchorError, TextDocCommentAnchorSpec, generate_text_doc_durable_id,
  validate_and_build_comment_anchor_delta, validate_comment_anchor_spec,
};
use myoxus_domain::permission::{DocAction, WorkspaceAction};

use crate::graphql::utils::{map_gql_error, require_session};
use crate::websocket;

use super::super::{
  CommentCreateInput, CommentObjectType, CommentResolveInput, CommentUpdateInput, CreateTextDocCommentInput,
  MentionInput, PublicUserType, ReplyCreateInput, ReplyObjectType, SelectionAnchorInput,
};

#[instrument(skip_all)]
#[allow(clippy::too_many_arguments)]
pub(super) async fn create_comment(
  ctx: &Context<'_>,
  input: Option<CommentCreateInput>,
  workspace_id: Option<String>,
  doc_id: Option<String>,
  parent_comment_id: Option<String>,
  body: Option<serde_json::Value>,
  attachment_keys: Option<Vec<String>>,
  selection_anchor: Option<SelectionAnchorInput>,
  doc_text: Option<String>,
) -> Result<CommentObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = input
    .as_ref()
    .map(|value| value.workspace_id.clone())
    .or(workspace_id)
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("workspace id is required".to_string())))?;
  let doc_id = input
    .as_ref()
    .map(|value| value.doc_id.clone())
    .or(doc_id)
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("doc id is required".to_string())))?;
  let body = input
    .map(|value| value.content)
    .or(body)
    .unwrap_or_else(|| serde_json::json!({}));
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &doc_id).await?;
  let parent_uuid = parent_comment_id
    .as_deref()
    .map(Uuid::parse_str)
    .transpose()
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid parent comment id".to_string())))?;

  let comment = state
    .comment()
    .create_comment_with_context(
      snapshot.user.id,
      myoxus_application::comment::CommentCreationInput {
        workspace_id: workspace_uuid,
        doc_id: doc_uuid,
        parent_comment_id: parent_uuid,
        body,
        attachment_keys: attachment_keys.unwrap_or_default(),
        selection_anchor: selection_anchor.map(|anchor| SelectionAnchorModel {
          quote: anchor.quote,
          start: anchor.start.map(|v| v.max(0) as usize),
          end: anchor.end.map(|v| v.max(0) as usize),
          prefix: anchor.prefix,
          suffix: anchor.suffix,
        }),
        doc_text,
      },
      state.blob(),
    )
    .await
    .map_err(map_gql_error)?
    .comment;

  let user = match comment.author_id {
    Some(author_id) => state
      .auth()
      .get_historical_profile(author_id)
      .await
      .map_err(map_gql_error)?
      .map(|value| PublicUserType {
        id: ID::from(value.id.to_string()),
        email: value.email.clone(),
        name: value.name.unwrap_or(value.email),
        avatar_url: value.avatar_url,
      })
      .unwrap_or(PublicUserType {
        id: ID::from(author_id.to_string()),
        email: String::new(),
        name: "Unknown".to_string(),
        avatar_url: None,
      }),
    None => PublicUserType {
      id: ID::from(comment.compat_author_id().to_string()),
      email: String::new(),
      name: comment.external_author_name().unwrap_or("External Author").to_string(),
      avatar_url: None,
    },
  };
  Ok(CommentObjectType {
    id: ID::from(comment.id.to_string()),
    parent_comment_id: comment.parent_comment_id.map(|value| ID::from(value.to_string())),
    content: comment.body,
    resolved: comment.resolved,
    created_at: comment.created_at,
    updated_at: comment.updated_at,
    user,
    external_author: comment.external_author.map(Into::into),
    text_doc_durable_id: comment.text_doc_durable_id,
    replies: Vec::new(),
  })
}

/// Create a comment anchored to a `TextDocument` Yjs paragraph range (`WD-10a`).
///
/// Validates Yjs anchor coordinates BEFORE inserting the Postgres row so invalid
/// anchors leave zero orphan comments or notification intents. On signed or
/// read-only documents, stores the comment and quote-only anchor without mutating Yjs.
#[instrument(skip_all)]
pub(super) async fn create_text_doc_comment(
  ctx: &Context<'_>,
  input: CreateTextDocCommentInput,
) -> Result<CommentObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &input.doc_id).await?;
  let source = DocResource {
    user_id: snapshot.user.id,
    workspace_id: workspace_uuid,
    doc_id: doc_uuid,
  };
  state
    .permission_service()
    .assert(&source, DocAction::CommentsCreate)
    .await
    .map_err(map_gql_error)?;

  let record = state
    .text_doc_service()
    .read_record(&source, TextDocPackageSelection::Current)
    .await
    .map_err(map_gql_error)?;
  if input.anchor.start_rel_pos < 0 || input.anchor.end_rel_pos < input.anchor.start_rel_pos {
    return Err(map_gql_error(AuthError::InvalidInput(
      "invalid Text document comment anchor offsets".to_string(),
    )));
  }
  let anchor_spec = TextDocCommentAnchorSpec {
    story_id: input.anchor.story_id.trim().to_owned(),
    para_id: input.anchor.para_id.trim().to_owned(),
    start_rel_pos: usize::try_from(input.anchor.start_rel_pos)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid startRelPos".to_string())))?,
    end_rel_pos: usize::try_from(input.anchor.end_rel_pos)
      .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid endRelPos".to_string())))?,
    quote: input.anchor.quote,
  };
  validate_comment_anchor_spec(&anchor_spec).map_err(|err| map_gql_error(AuthError::InvalidInput(err.to_string())))?;

  let attachment_keys = input.attachment_keys.unwrap_or_default();
  if attachment_keys.len() > 100 {
    return Err(map_gql_error(AuthError::InvalidInput(
      "too many comment attachment keys (max 100)".to_string(),
    )));
  }
  for key in &attachment_keys {
    if state
      .blob()
      .comment_attachment_download(workspace_uuid, doc_uuid, key)
      .await
      .map_err(map_gql_error)?
      .is_none()
    {
      return Err(map_gql_error(AuthError::InvalidInput(
        "invalid document attachment reference".to_string(),
      )));
    }
  }

  let allow_yjs_anchor = record.protected_flags.allows_comment_anchor();
  let (durable_id, yjs_delta) = if allow_yjs_anchor {
    let yjs_bytes = state
      .doc()
      .load_full_doc(workspace_uuid, doc_uuid)
      .await
      .map_err(map_gql_error)?;
    let spec_for_task = anchor_spec.clone();
    let (id, delta) =
      tokio::task::spawn_blocking(move || validate_and_build_comment_anchor_delta(&yjs_bytes, &spec_for_task))
        .await
        .map_err(|_| map_gql_error(AuthError::Storage("comment anchor worker failed".to_string())))?
        .map_err(|err| match err {
          TextDocCommentAnchorError::Invalid(msg) | TextDocCommentAnchorError::Snapshot(msg) => {
            map_gql_error(AuthError::InvalidInput(msg))
          }
        })?;
    (id, Some(delta))
  } else {
    (generate_text_doc_durable_id(), None)
  };

  let mut created_comment = None;
  let mut active_durable_id = durable_id.clone();
  for attempt in 0..4 {
    match state
      .comment()
      .create_text_doc_comment(
        snapshot.user.id,
        workspace_uuid,
        doc_uuid,
        input.content.clone(),
        active_durable_id.clone(),
      )
      .await
    {
      Ok(comment) => {
        created_comment = Some(comment);
        break;
      }
      Err(err)
        if !allow_yjs_anchor && attempt < 3 && err.to_string().contains("comments_doc_text_doc_durable_id_uidx") =>
      {
        active_durable_id = generate_text_doc_durable_id();
      }
      Err(err) => return Err(map_gql_error(err)),
    }
  }
  let comment = created_comment.ok_or_else(|| {
    map_gql_error(AuthError::Storage(
      "failed to allocate unique Text document comment identifier".to_string(),
    ))
  })?;

  let anchor_json = serde_json::json!({
    "storyId": anchor_spec.story_id,
    "paraId": anchor_spec.para_id,
    "startRelPos": anchor_spec.start_rel_pos,
    "endRelPos": anchor_spec.end_rel_pos,
    "quote": anchor_spec.quote,
    "textDocDurableId": active_durable_id,
    "quoteOnly": !allow_yjs_anchor,
  });
  if let Err(err) = state
    .comment()
    .set_initial_text_doc_comment_anchor(snapshot.user.id, workspace_uuid, doc_uuid, comment.id, anchor_json)
    .await
  {
    let _ = state.comment().delete_comment(snapshot.user.id, comment.id).await;
    return Err(map_gql_error(err));
  }

  if let Some(delta) = yjs_delta {
    if let Err(err) = state
      .doc()
      .push_text_doc_comment_anchor(snapshot.user.id, workspace_uuid, doc_uuid, delta)
      .await
    {
      let _ = state.comment().delete_comment(snapshot.user.id, comment.id).await;
      return Err(map_gql_error(err));
    }
    crate::document_broadcast_outbox::wake_workspace_doc_broadcast_consumer(state.clone());
  }

  for key in attachment_keys {
    if !state
      .blob()
      .attach_comment_attachment_to_comment(workspace_uuid, doc_uuid, comment.id, &key, snapshot.user.id)
      .await
      .map_err(map_gql_error)?
    {
      tracing::warn!(
        comment_id = %comment.id,
        workspace_id = %workspace_uuid,
        doc_id = %doc_uuid,
        user_id = %snapshot.user.id,
        "attachment key could not be linked to Text document comment"
      );
    }
  }

  let user = state
    .auth()
    .get_historical_profile(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .map(|value| PublicUserType {
      id: ID::from(value.id.to_string()),
      email: value.email.clone(),
      name: value.name.unwrap_or(value.email),
      avatar_url: value.avatar_url,
    })
    .unwrap_or(PublicUserType {
      id: ID::from(snapshot.user.id.to_string()),
      email: String::new(),
      name: "Unknown".to_string(),
      avatar_url: None,
    });
  Ok(CommentObjectType {
    id: ID::from(comment.id.to_string()),
    parent_comment_id: None,
    content: comment.body,
    resolved: comment.resolved,
    created_at: comment.created_at,
    updated_at: comment.updated_at,
    user,
    external_author: comment.external_author.map(Into::into),
    text_doc_durable_id: comment.text_doc_durable_id,
    replies: Vec::new(),
  })
}

#[instrument(skip_all)]
pub(super) async fn update_comment(
  ctx: &Context<'_>,
  input: Option<CommentUpdateInput>,
  comment_id: Option<String>,
  body: Option<serde_json::Value>,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let comment_id = input
    .as_ref()
    .map(|value| value.id.clone())
    .or(comment_id)
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("comment id is required".to_string())))?;
  let body = input
    .map(|value| value.content)
    .or(body)
    .unwrap_or_else(|| serde_json::json!({}));
  let comment_uuid = Uuid::parse_str(&comment_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
  state
    .comment()
    .update_comment(snapshot.user.id, comment_uuid, body)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn resolve_comment(
  ctx: &Context<'_>,
  input: Option<CommentResolveInput>,
  comment_id: Option<String>,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let comment_id = input
    .as_ref()
    .map(|value| value.id.clone())
    .or(comment_id)
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("comment id is required".to_string())))?;
  let resolved = input.map(|value| value.resolved).unwrap_or(true);
  let comment_uuid = Uuid::parse_str(&comment_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
  state
    .comment()
    .set_comment_resolved(snapshot.user.id, comment_uuid, resolved)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn create_reply(ctx: &Context<'_>, input: ReplyCreateInput) -> Result<ReplyObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let parent_id = Uuid::parse_str(&input.comment_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
  let parent = state
    .comment()
    .get_comment(parent_id)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("parent comment not found".to_string())))?;
  let reply = state
    .comment()
    .create_comment(
      snapshot.user.id,
      parent.workspace_id,
      parent.doc_id,
      Some(parent_id),
      input.content,
    )
    .await
    .map_err(map_gql_error)?;
  let user = match reply.author_id {
    Some(author_id) => state
      .auth()
      .get_historical_profile(author_id)
      .await
      .map_err(map_gql_error)?
      .map(|value| PublicUserType {
        id: ID::from(value.id.to_string()),
        email: value.email.clone(),
        name: value.name.unwrap_or(value.email),
        avatar_url: value.avatar_url,
      })
      .unwrap_or(PublicUserType {
        id: ID::from(author_id.to_string()),
        email: String::new(),
        name: "Unknown".to_string(),
        avatar_url: None,
      }),
    None => PublicUserType {
      id: ID::from(reply.compat_author_id().to_string()),
      email: String::new(),
      name: reply.external_author_name().unwrap_or("External Author").to_string(),
      avatar_url: None,
    },
  };
  Ok(ReplyObjectType {
    id: ID::from(reply.id.to_string()),
    comment_id: ID::from(parent_id.to_string()),
    content: reply.body,
    created_at: reply.created_at,
    updated_at: reply.updated_at,
    user,
    external_author: reply.external_author.map(Into::into),
    text_doc_durable_id: reply.text_doc_durable_id,
  })
}

#[instrument(skip_all)]
pub(super) async fn mention_user(ctx: &Context<'_>, input: MentionInput) -> Result<ID> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let target_user_id = Uuid::parse_str(&input.user_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid user id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      WorkspaceAction::Read,
    )
    .await
    .map_err(map_gql_error)?;
  let notification_id = state
    .notification()
    .create_notification(
      target_user_id,
      "mention".to_string(),
      Some("default".to_string()),
      Some(format!(
        "mention:{}:{}:{}",
        target_user_id, input.doc.id, snapshot.user.id
      )),
      serde_json::json!({
      "workspaceId": input.workspace_id,
          "doc": {
              "id": input.doc.id,
              "mode": input.doc.mode,
              "title": input.doc.title,
              "blockId": input.doc.block_id,
              "elementId": input.doc.element_id,
          },
          "mentionedUserId": input.user_id,
          "createdByUserId": snapshot.user.id,
      }),
    )
    .await
    .map_err(map_gql_error)?;
  Ok(ID::from(notification_id.id.to_string()))
}

#[instrument(skip_all)]
pub(super) async fn mark_comment_thread_read(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
  comment_id: String,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &doc_id).await?;
  let comment_uuid = Uuid::parse_str(&comment_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid comment id".to_string())))?;
  state
    .comment()
    .mark_comment_thread_read(snapshot.user.id, workspace_uuid, doc_uuid, comment_uuid)
    .await
    .map_err(map_gql_error)
}

#[instrument(skip_all)]
pub(super) async fn mark_all_comment_threads_read(
  ctx: &Context<'_>,
  workspace_id: String,
  doc_id: String,
) -> Result<i32> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  let doc_uuid = crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &doc_id).await?;
  let count = state
    .comment()
    .mark_all_comment_threads_read(snapshot.user.id, workspace_uuid, doc_uuid)
    .await
    .map_err(map_gql_error)?;
  Ok(count as i32)
}

#[instrument(skip_all)]
pub(super) async fn read_notification(ctx: &Context<'_>, id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let notification_id = Uuid::parse_str(&id)
    .map_err(|e| map_gql_error(AuthError::InvalidInput(format!("invalid notification id: {e}"))))?;
  let changed = state
    .notification()
    .mark_notification_read(snapshot.user.id, notification_id)
    .await
    .map_err(map_gql_error)?;
  if changed {
    websocket::publish_user_notification(
      state.redis_ws_adapter().map(AsRef::as_ref),
      snapshot.user.id,
      "notification_read",
      serde_json::json!({
          "notificationId": notification_id,
          "read": true
      }),
    )
    .await;
  }
  Ok(changed)
}

#[instrument(skip_all)]
pub(super) async fn read_all_notifications(ctx: &Context<'_>) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let affected = state
    .notification()
    .mark_all_notifications_read(snapshot.user.id)
    .await
    .map_err(map_gql_error)?;
  if affected > 0 {
    websocket::publish_user_notification(
      state.redis_ws_adapter().map(AsRef::as_ref),
      snapshot.user.id,
      "notification_read_all",
      serde_json::json!({
          "affected": affected
      }),
    )
    .await;
  }
  Ok(true)
}
