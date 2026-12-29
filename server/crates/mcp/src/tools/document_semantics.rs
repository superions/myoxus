// SPDX-License-Identifier: AGPL-3.0-or-later
//! Admission and private readback for newly authored native semantic spans.
//! Native writers and stored historical attributes stay independent of MCP policy.

use super::{
  McpToolState, assert_doc_permission, assert_workspace_permission, folder, load_blob_metadata,
  resolve_doc_in_workspace, resolve_external_document_for_mcp,
};
use crate::auth::McpAuthContext;
use myoxus_application::ports::{
  blob::{BlobKey, BlobStatus},
  blob_service::BlobService,
};
use myoxus_domain::{
  entities::MembershipStatus,
  permission::{DocAction, WorkspaceAction},
};
use serde_json::Value;
use std::collections::{HashMap, HashSet};
use uuid::Uuid;

#[derive(Default)]
pub(super) struct ResolvedSpans {
  references: HashMap<String, String>,
  members: HashSet<Uuid>,
  members_authorized: bool,
  blobs_authorized: bool,
  verified_blobs: HashMap<String, (u64, String)>,
  verified_folders: HashMap<String, String>,
  verified_events: HashSet<Uuid>,
}

async fn active_member(workspace_id: Uuid, member: Uuid, state: &McpToolState) -> Result<bool, (i32, String)> {
  state
    .workspace_service
    .effective_member(workspace_id, member)
    .await
    .map(|value| value.is_some_and(|m| m.status == MembershipStatus::Accepted && !m.user.disabled))
    .map_err(|_| {
      (
        -32002,
        "MIX_MCP_DOCUMENT_MEMBER_LOOKUP_FAILED: workspace member lookup unavailable".into(),
      )
    })
}

/// Rechecked before idempotency admission, including every replay. Only new
/// mention objects need an active member; untouched historical atoms stay native.
pub(super) async fn authorize_spans(
  spans: &mut [yjs::DocumentTextSegment],
  workspace_id: Uuid,
  auth: &McpAuthContext,
  state: &McpToolState,
  resolved: &mut ResolvedSpans,
) -> Result<(), (i32, String)> {
  for span in spans {
    if let Some(reference) = &mut span.reference {
      let key = reference.page_id.trim().to_string();
      let external = if let Some(external) = resolved.references.get(&key) {
        external.clone()
      } else {
        let target = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &key).await?;
        resolve_doc_in_workspace(&state.doc_service, workspace_id, target.internal_id).await?;
        assert_doc_permission(state, auth.user_id, workspace_id, target.internal_id, DocAction::Read).await?;
        resolved.references.insert(key, target.external_id.clone());
        target.external_id
      };
      reference.page_id = external;
    }
    if let Some(mention) = &mut span.mention {
      if !resolved.members_authorized {
        assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::UsersRead).await?;
        resolved.members_authorized = true;
      }
      let member = Uuid::parse_str(&mention.member).map_err(|_| (-32602, "mention.member must be a UUID".into()))?;
      if !resolved.members.contains(&member) {
        if !active_member(workspace_id, member, state).await? {
          return Err((
            -32004,
            "MIX_MCP_DOCUMENT_MEMBER_UNAVAILABLE: mention requires an active accepted workspace member".into(),
          ));
        }
        resolved.members.insert(member);
      }
      mention.member = member.to_string();
    }
  }
  Ok(())
}

/// Rechecked before idempotency admission, including every replay. A newly
/// supplied citation target must be resolvable and readable in its selected
/// workspace; a supplied `workspaceId` selects that workspace, and omission
/// uses the document workspace. Untouched historical references stay native.
pub(super) async fn authorize_citation_reference(
  reference: &mut Value,
  workspace_id: Uuid,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<(), (i32, String)> {
  // Authorize and persist the same identity before replay admission. Only an
  // omitted field falls back; explicit null, empty and invalid values fail.
  let target_workspace = match reference.get("workspaceId") {
    Some(Value::String(value)) => {
      let id = Uuid::parse_str(value).map_err(|_| (-32602, "reference.workspaceId must be a UUID".to_string()))?;
      reference["workspaceId"] = Value::String(id.to_string());
      id
    }
    None => workspace_id,
    Some(_) => return Err((-32602, "reference.workspaceId must be a UUID string".to_string())),
  };
  match reference.get("type").and_then(|kind| kind.as_str()) {
    Some("doc") => {
      let doc_id = reference.get("docId").and_then(|value| value.as_str()).unwrap_or("");
      let target = resolve_external_document_for_mcp(&state.doc_service, target_workspace, doc_id).await?;
      resolve_doc_in_workspace(&state.doc_service, target_workspace, target.internal_id).await?;
      assert_doc_permission(
        state,
        auth.user_id,
        target_workspace,
        target.internal_id,
        DocAction::Read,
      )
      .await?;
    }
    Some("attachment") => {
      assert_workspace_permission(state, auth.user_id, target_workspace, WorkspaceAction::BlobsRead).await?;
      let blob_id = reference.get("blobId").and_then(|value| value.as_str()).unwrap_or("");
      load_blob_metadata(state, target_workspace, blob_id).await?;
    }
    _ => {}
  }
  Ok(())
}

pub(super) async fn authorize_fragment(
  fragment: &mut yjs::DocumentFragment,
  workspace_id: Uuid,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<(), (i32, String)> {
  use yjs::DocumentFragmentBlock as B;
  let mut pending: Vec<_> = fragment.blocks.iter_mut().collect();
  let mut resolved = ResolvedSpans::default();
  while let Some(block) = pending.pop() {
    match block {
      B::Paragraph { text, .. } | B::Heading { text, .. } | B::Quote { text, .. } => {
        authorize_spans(text, workspace_id, auth, state, &mut resolved).await?
      }
      B::Callout { text, children, .. } | B::ListItem { text, children, .. } => {
        authorize_spans(text, workspace_id, auth, state, &mut resolved).await?;
        pending.extend(children.iter_mut());
      }
      B::FootnoteDefinition { children, .. } => pending.extend(children.iter_mut()),
      B::Table { rows, .. } => {
        for cell in rows.iter_mut().flatten() {
          authorize_spans(cell, workspace_id, auth, state, &mut resolved).await?;
        }
      }
      B::Bpmn { xml, .. } => {
        const MAX_BPMN_XML_BYTES: usize = 1_048_576;
        let trimmed = xml.trim();
        if trimmed.is_empty() || xml.len() > MAX_BPMN_XML_BYTES || !trimmed.starts_with('<') || !trimmed.ends_with('>')
        {
          return Err((
            -32602,
            "MIX_MCP_BPMN_XML_INVALID: bpmn.xml must be non-empty well-formed XML within 1 MiB".to_string(),
          ));
        }
      }
      B::Attachment {
        source_id,
        name,
        size,
        mime_type,
        ..
      } => {
        let trimmed_source = source_id.trim();
        if trimmed_source.is_empty() || name.trim().is_empty() {
          return Err((
            -32602,
            "MIX_MCP_ATTACHMENT_INVALID: attachment requires non-empty sourceId and name".to_string(),
          ));
        }
        let parsed_key = BlobKey::parse(trimmed_source).map_err(|_| {
          (
            -32602,
            "MIX_MCP_ATTACHMENT_BLOB_KEY_INVALID: invalid attachment blob key".to_string(),
          )
        })?;
        if BlobService::is_disallowed_attachment_blob_key(&parsed_key) {
          return Err((
            -32602,
            "MIX_MCP_ATTACHMENT_BLOB_KEY_DISALLOWED: reserved blob key cannot be attached".to_string(),
          ));
        }
        if !resolved.blobs_authorized {
          assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::BlobsRead).await?;
          resolved.blobs_authorized = true;
        }
        let (blob_size, blob_mime) = if let Some(cached) = resolved.verified_blobs.get(trimmed_source) {
          cached.clone()
        } else {
          let meta = load_blob_metadata(state, workspace_id, trimmed_source).await?;
          if meta.status != BlobStatus::Completed || meta.deleted_at.is_some() {
            return Err((
              -32004,
              "MIX_MCP_ATTACHMENT_BLOB_UNAVAILABLE: attachment blob is missing or incomplete".to_string(),
            ));
          }
          let entry = (meta.size, meta.mime);
          resolved
            .verified_blobs
            .insert(trimmed_source.to_string(), entry.clone());
          entry
        };
        *source_id = trimmed_source.to_string();
        if size.is_none() {
          *size = Some(blob_size);
        }
        if mime_type.as_deref().is_none_or(|m| m.trim().is_empty()) {
          *mime_type = Some(blob_mime);
        }
      }
      B::EmbedSyncedDoc { page_id, .. } => {
        let key = page_id.trim().to_string();
        if key.is_empty() {
          return Err((
            -32602,
            "MIX_MCP_EMBED_SYNCED_DOC_INVALID: embed_synced_doc.pageId must not be empty".to_string(),
          ));
        }
        let external = if let Some(external) = resolved.references.get(&key) {
          external.clone()
        } else {
          let target = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &key).await?;
          resolve_doc_in_workspace(&state.doc_service, workspace_id, target.internal_id).await?;
          assert_doc_permission(state, auth.user_id, workspace_id, target.internal_id, DocAction::Read).await?;
          resolved.references.insert(key, target.external_id.clone());
          target.external_id
        };
        *page_id = external;
      }
      B::TableOfContents { max_depth } => {
        if let Some(depth) = *max_depth
          && !(1..=6).contains(&depth)
        {
          return Err((
            -32602,
            "MIX_MCP_TOC_DEPTH_INVALID: table_of_contents.maxDepth must be between 1 and 6".to_string(),
          ));
        }
      }
      B::DocumentIndex { folder_id, .. } => {
        if let Some(fid) = folder_id.as_mut() {
          let trimmed = fid.trim().to_string();
          if trimmed.is_empty() {
            return Err((
              -32602,
              "MIX_MCP_DOCUMENT_INDEX_FOLDER_INVALID: folderId must not be empty when supplied".to_string(),
            ));
          }
          let canonical = if let Some(cached) = resolved.verified_folders.get(&trimmed) {
            cached.clone()
          } else {
            let dest = folder::resolve_existing_destination(state, workspace_id, Some(&trimmed), None).await?;
            resolved.verified_folders.insert(trimmed, dest.folder_id.clone());
            dest.folder_id
          };
          *fid = canonical;
        }
      }
      B::Event {
        event_id,
        workspace_id: _,
      } => {
        let event_uuid = Uuid::parse_str(event_id.trim()).map_err(|_| {
          (
            -32602,
            "MIX_MCP_EVENT_ID_INVALID: event.eventId must be a valid UUID".to_string(),
          )
        })?;
        if !resolved.verified_events.contains(&event_uuid) {
          assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
          let calendar = state.calendar.as_ref().ok_or_else(|| {
            (
              -32002,
              "MIX_MCP_CALENDAR_UNAVAILABLE: calendar service is not enabled on this MCP server".to_string(),
            )
          })?;
          let event = calendar
            .calendar
            .get_event(event_uuid)
            .await
            .map_err(|_| {
              (
                -32002,
                "MIX_MCP_EVENT_LOOKUP_FAILED: calendar event lookup failed".to_string(),
              )
            })?
            .filter(|ev| ev.workspace_id == Some(workspace_id))
            .ok_or_else(|| {
              (
                -32004,
                "MIX_MCP_EVENT_NOT_FOUND: calendar event not found in workspace".to_string(),
              )
            })?;
          resolved.verified_events.insert(event.id);
        }
        *event_id = event_uuid.to_string();
      }
      _ => {}
    }
  }
  Ok(())
}

/// Authorize target references inside `doc_patch(operation = "update_block_properties")`
/// before durable idempotency admission so updating `pageId`, `folderId`, `eventId`, or
/// `xml` enforces the exact same same-workspace ACL checks as block creation.
pub(super) async fn authorize_block_properties(
  properties: &mut yjs::DocumentBlockProperties,
  workspace_id: Uuid,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Result<(), (i32, String)> {
  if let Some(xml) = properties.xml.as_deref() {
    const MAX_BPMN_XML_BYTES: usize = 1_048_576;
    let trimmed = xml.trim();
    if trimmed.is_empty() || xml.len() > MAX_BPMN_XML_BYTES || !trimmed.starts_with('<') || !trimmed.ends_with('>') {
      return Err((
        -32602,
        "MIX_MCP_BPMN_XML_INVALID: properties.xml must be non-empty well-formed XML within 1 MiB".to_string(),
      ));
    }
  }
  if let Some(max_depth) = properties.max_depth
    && !(1..=6).contains(&max_depth)
  {
    return Err((
      -32602,
      "MIX_MCP_TOC_DEPTH_INVALID: properties.maxDepth must be between 1 and 6".to_string(),
    ));
  }
  if let Some(page_id) = properties.page_id.as_mut() {
    let key = page_id.trim().to_string();
    if key.is_empty() {
      return Err((
        -32602,
        "MIX_MCP_EMBED_SYNCED_DOC_INVALID: properties.pageId must not be empty".to_string(),
      ));
    }
    let target = resolve_external_document_for_mcp(&state.doc_service, workspace_id, &key).await?;
    resolve_doc_in_workspace(&state.doc_service, workspace_id, target.internal_id).await?;
    assert_doc_permission(state, auth.user_id, workspace_id, target.internal_id, DocAction::Read).await?;
    *page_id = target.external_id;
  }
  if let Some(yjs::document_mutation::DocumentAttributeChange::Set { value }) = properties.folder_id.as_mut() {
    let trimmed = value.trim().to_string();
    if trimmed.is_empty() {
      return Err((
        -32602,
        "MIX_MCP_DOCUMENT_INDEX_FOLDER_INVALID: properties.folderId must not be empty".to_string(),
      ));
    }
    let dest = folder::resolve_existing_destination(state, workspace_id, Some(&trimmed), None).await?;
    *value = dest.folder_id;
  }
  if let Some(event_id) = properties.event_id.as_mut() {
    let event_uuid = Uuid::parse_str(event_id.trim()).map_err(|_| {
      (
        -32602,
        "MIX_MCP_EVENT_ID_INVALID: properties.eventId must be a valid UUID".to_string(),
      )
    })?;
    assert_workspace_permission(state, auth.user_id, workspace_id, WorkspaceAction::Read).await?;
    let calendar = state.calendar.as_ref().ok_or_else(|| {
      (
        -32002,
        "MIX_MCP_CALENDAR_UNAVAILABLE: calendar service is not enabled on this MCP server".to_string(),
      )
    })?;
    let event = calendar
      .calendar
      .get_event(event_uuid)
      .await
      .map_err(|_| {
        (
          -32002,
          "MIX_MCP_EVENT_LOOKUP_FAILED: calendar event lookup failed".to_string(),
        )
      })?
      .filter(|ev| ev.workspace_id == Some(workspace_id))
      .ok_or_else(|| {
        (
          -32004,
          "MIX_MCP_EVENT_NOT_FOUND: calendar event not found in workspace".to_string(),
        )
      })?;
    *event_id = event.id.to_string();
  }
  Ok(())
}

/// Current member visibility also governs cached receipts. Omission affects only
/// private metadata: the native atom, offsets and historical notification remain.
async fn visible_members(
  members: HashSet<Uuid>,
  workspace_id: Uuid,
  user_id: Uuid,
  state: &McpToolState,
) -> HashSet<Uuid> {
  let mut visible = HashSet::new();
  if members.is_empty()
    || assert_workspace_permission(state, user_id, workspace_id, WorkspaceAction::UsersRead)
      .await
      .is_err()
  {
    return visible;
  }
  for member in members {
    match active_member(workspace_id, member, state).await {
      Ok(true) => {
        visible.insert(member);
      }
      Ok(false) => {}
      Err(_) => tracing::warn!("MCP mention readback omitted unavailable member metadata"),
    }
  }
  visible
}

/// Serialize only returned blocks before filtering, so an affected-block receipt
/// never performs member lookups for unreturned content elsewhere in the page.
pub(super) async fn private_blocks(
  readback: &myoxus_application::doc::DocumentMutationReadback,
  workspace_id: Uuid,
  auth: &McpAuthContext,
  state: &McpToolState,
) -> Value {
  let mut blocks = serde_json::json!(readback.serialized_blocks());
  redact_mentions(&mut blocks, workspace_id, auth.user_id, state).await;
  blocks
}

// Walk only the declared block/native/field/span shape; literal authored text and
// other semantic payloads must never be interpreted as a member envelope.
fn visit_spans(value: &mut Value, visit: &mut impl FnMut(&mut serde_json::Map<String, Value>)) {
  match value {
    Value::Array(values) => {
      for value in values {
        visit_spans(value, visit);
      }
    }
    Value::Object(object) => {
      if object.get("blockId").is_some_and(Value::is_string)
        && let Some(fields) = object
          .get_mut("native")
          .and_then(|v| v.get_mut("fields"))
          .and_then(Value::as_array_mut)
      {
        for field in fields {
          if let Some(spans) = field.get_mut("spans").and_then(Value::as_array_mut) {
            for span in spans {
              if let Some(span) = span.as_object_mut() {
                visit(span);
              }
            }
          }
        }
      }
      for (key, value) in object {
        if key != "native" {
          visit_spans(value, visit);
        }
      }
    }
    _ => {}
  }
}

pub(super) async fn redact_mentions(
  value: &mut Value,
  workspace_id: Uuid,
  user_id: Uuid,
  state: &McpToolState,
) -> bool {
  let mut members = HashSet::new();
  let mut has_mentions = false;
  visit_spans(value, &mut |span| {
    if let Some(mention) = span.get("mention") {
      has_mentions = true;
      if let Some(id) = mention["member"].as_str().and_then(|id| Uuid::parse_str(id).ok()) {
        members.insert(id);
      }
    }
  });
  if !has_mentions {
    return false;
  }
  let visible = visible_members(members, workspace_id, user_id, state).await;
  let mut changed = false;
  visit_spans(value, &mut |span| {
    if span.get("mention").is_some_and(|m| {
      m["member"]
        .as_str()
        .and_then(|id| Uuid::parse_str(id).ok())
        .is_none_or(|id| !visible.contains(&id))
    }) {
      span.remove("mention");
      changed = true;
    }
  });
  changed
}
