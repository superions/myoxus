// SPDX-License-Identifier: AGPL-3.0-or-later
//! Recoverable formal document review lifecycle notification handoff on the
//! existing notification queue. Mirrors `database_task_notification` with
//! idempotent SQL receipts, live authorization re-checks, Inbox insertion,
//! WebSocket broadcast, and best-effort localized email via `NotificationService`.

use crate::state::ApiState;
use myoxus_application::auth::AuthError;
use myoxus_domain::entities::MembershipStatus;
use myoxus_domain::permission::DocAction;
use myoxus_domain::workspace_automation::{DocumentReviewNotificationIntent, DocumentReviewNotificationKind};
use myoxus_worker::{JobError, JobOptions, RedisQueue};
use serde_json::{Value, json};
use sqlx::{PgPool, Row};
use uuid::Uuid;

pub const DOCUMENT_REVIEW_NOTIFICATION_JOB_NAME: &str = "notification.sendDocumentReviewNotification";

#[derive(Clone, Copy)]
enum ReviewNotificationDropReason {
  RecipientUnavailable,
  DocumentAccessUnavailable,
  ReviewNoLongerPending,
}

impl ReviewNotificationDropReason {
  fn as_str(self) -> &'static str {
    match self {
      Self::RecipientUnavailable => "recipient_unavailable",
      Self::DocumentAccessUnavailable => "document_access_unavailable",
      Self::ReviewNoLongerPending => "review_no_longer_pending",
    }
  }
}

fn retry(message: &str) -> JobError {
  JobError::Retryable(message.to_owned())
}

fn decode_intent(payload: &Value) -> Result<DocumentReviewNotificationIntent, JobError> {
  let value: DocumentReviewNotificationIntent = serde_json::from_value(payload.clone())
    .map_err(|_| JobError::Permanent("invalid document review notification intent".into()))?;
  if value.idempotency_key.trim().is_empty() || value.source_external_id.trim().is_empty() {
    return Err(JobError::Permanent(
      "invalid document review notification identities".into(),
    ));
  }
  Ok(value)
}

fn storage_type_and_level(kind: DocumentReviewNotificationKind) -> (&'static str, &'static str) {
  match kind {
    DocumentReviewNotificationKind::Requested => ("document_review.requested", "info"),
    DocumentReviewNotificationKind::Reminder => ("document_review.reminder", "warning"),
    DocumentReviewNotificationKind::Approved => ("document_review.approved", "info"),
    DocumentReviewNotificationKind::ChangesRequested => ("document_review.changes_requested", "warning"),
    DocumentReviewNotificationKind::Expired | DocumentReviewNotificationKind::Invalidated => {
      ("document_review.attention_required", "warning")
    }
  }
}

/// Enqueue one recoverable notification job for a committed
/// `document_review_notification` outbox row. Completed receipts acknowledge
/// cleanly on replay after enqueue-success / SQL-ack failure.
#[tracing::instrument(skip_all)]
pub async fn enqueue(pool: &PgPool, queue: &RedisQueue, event_id: Uuid, payload: &Value) -> Result<(), AuthError> {
  decode_intent(&payload["intent"])
    .map_err(|_| AuthError::InvalidInput("invalid document review notification intent".into()))?;
  if payload["deliveryComplete"] == true {
    return Ok(());
  }
  let key = format!("document-review-notification:{event_id}");
  let data = json!({ "eventId": event_id, "intent": payload["intent"] });
  if let Some(job) = queue
    .get_job("notification", &key)
    .await
    .map_err(|_| AuthError::Storage("document review notification queue lookup failed".into()))?
  {
    if job.name != DOCUMENT_REVIEW_NOTIFICATION_JOB_NAME || job.data != data {
      return Err(AuthError::Storage(
        "document review notification queue identity conflict".into(),
      ));
    }
    return Ok(());
  }
  let completed: bool = sqlx::query_scalar(
    "SELECT COALESCE(payload->'deliveryComplete' = 'true'::jsonb, false)
     FROM outbox_events
     WHERE id=$1 AND event_type IN ('document_review_notification','document_review_reminder_due')",
  )
  .bind(event_id)
  .fetch_optional(pool)
  .await
  .map_err(|_| AuthError::Storage("document review notification receipt lookup failed".into()))?
  .unwrap_or(true);
  if !completed {
    queue
      .enqueue_idempotent(
        "notification",
        &key,
        DOCUMENT_REVIEW_NOTIFICATION_JOB_NAME,
        data,
        JobOptions::default(),
      )
      .await
      .map_err(|_| AuthError::Storage("document review notification queue admission failed".into()))?;
  }
  Ok(())
}

/// Deliver one committed document review lifecycle notification.
///
/// The outbox row serializes replay/drop decisions; Inbox insertion is
/// independently idempotent via `(user_id, idempotency_key)` and triggers
/// best-effort localized email via `NotificationService`. Live eligibility
/// checks suppress delivery when the recipient is disabled, lost workspace
/// access, lost document access (for `Requested`/`Reminder`), or when a
/// `Reminder` arrives after the review already concluded.
#[tracing::instrument(skip_all)]
pub async fn dispatch(pool: &PgPool, state: &ApiState, data: &Value) -> Result<Value, JobError> {
  let event_id = data["eventId"]
    .as_str()
    .and_then(|id| id.parse::<Uuid>().ok())
    .ok_or_else(|| JobError::Permanent("invalid document review notification event ID".into()))?;
  let intent = decode_intent(&data["intent"])?;

  let mut tx = pool
    .begin()
    .await
    .map_err(|_| retry("document review notification receipt transaction failed"))?;
  let row = sqlx::query(
    "SELECT payload FROM outbox_events
     WHERE id=$1 AND event_type IN ('document_review_notification','document_review_reminder_due')
     FOR UPDATE",
  )
  .bind(event_id)
  .fetch_optional(&mut *tx)
  .await
  .map_err(|_| retry("document review notification receipt lock failed"))?;
  let Some(row) = row else {
    return Ok(json!({"delivered": false, "reason": "intent_missing"}));
  };
  let mut payload: Value = row
    .try_get("payload")
    .map_err(|_| retry("document review notification receipt decode failed"))?;
  if payload["intent"] != data["intent"] {
    return Err(JobError::Permanent(
      "document review notification intent identity mismatch".into(),
    ));
  }
  if payload["deliveryComplete"] == true {
    return Ok(json!({"replayed": true}));
  }

  let persisted: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM notifications WHERE user_id=$1 AND idempotency_key=$2)")
      .bind(intent.recipient_id)
      .bind(&intent.idempotency_key)
      .fetch_one(pool)
      .await
      .map_err(|_| retry("document review notification Inbox lookup failed"))?;
  if persisted {
    payload["delivery"] = json!({"outcome": "delivered"});
    payload["deliveryComplete"] = json!(true);
    sqlx::query("UPDATE outbox_events SET payload=$2 WHERE id=$1")
      .bind(event_id)
      .bind(payload)
      .execute(&mut *tx)
      .await
      .map_err(|_| retry("document review notification outcome write failed"))?;
    tx.commit()
      .await
      .map_err(|_| retry("document review notification outcome commit failed"))?;
    return Ok(json!({"delivered": true, "replayed": true}));
  }

  let drop_reason = check_recipient_eligibility(pool, state, &intent).await?;
  if let Some(reason) = drop_reason {
    payload["delivery"] = json!({"outcome": "dropped", "reason": reason.as_str()});
    payload["deliveryComplete"] = json!(true);
    sqlx::query("UPDATE outbox_events SET payload=$2 WHERE id=$1")
      .bind(event_id)
      .bind(payload)
      .execute(&mut *tx)
      .await
      .map_err(|_| retry("document review notification drop write failed"))?;
    tx.commit()
      .await
      .map_err(|_| retry("document review notification drop commit failed"))?;
    tracing::info!(
      %event_id,
      run_id = %intent.run_id,
      recipient_id = %intent.recipient_id,
      reason = reason.as_str(),
      outcome = "dropped",
      "document_review_notification"
    );
    return Ok(json!({"delivered": false, "droppedReason": reason.as_str()}));
  }

  let (storage_type, level) = storage_type_and_level(intent.kind);
  let body = json!({
    "workspaceId": intent.workspace_id,
    "docId": intent.doc_id,
    "sourceExternalId": intent.source_external_id,
    "runId": intent.run_id,
    "actorUserId": intent.actor_id,
    "deadlineAt": intent.deadline_at,
    "reminderSlot": intent.reminder_slot,
    "reasonCode": intent.reason_code,
    "note": intent.note,
    "reviewEventKind": intent.kind,
    "reviewNotificationEventId": event_id,
  });

  let notification = state
    .notification()
    .create_notification(
      intent.recipient_id,
      storage_type.into(),
      Some(level.into()),
      Some(intent.idempotency_key.clone()),
      body,
    )
    .await
    .map_err(|_| retry("document review notification Inbox persistence failed"))?;

  crate::websocket::publish_user_notification(
    state.redis_ws_adapter().map(AsRef::as_ref),
    intent.recipient_id,
    "notification_new",
    json!({"notificationId": notification.id}),
  )
  .await;

  payload["delivery"] = json!({"outcome": "delivered", "notificationId": notification.id});
  payload["deliveryComplete"] = json!(true);
  sqlx::query("UPDATE outbox_events SET payload=$2 WHERE id=$1")
    .bind(event_id)
    .bind(payload)
    .execute(&mut *tx)
    .await
    .map_err(|_| retry("document review notification outcome write failed"))?;
  tx.commit()
    .await
    .map_err(|_| retry("document review notification outcome commit failed"))?;

  tracing::info!(
    %event_id,
    run_id = %intent.run_id,
    recipient_id = %intent.recipient_id,
    notification_type = storage_type,
    outcome = "delivered",
    "document_review_notification"
  );
  Ok(json!({"delivered": true, "notificationId": notification.id}))
}

async fn check_recipient_eligibility(
  pool: &PgPool,
  state: &ApiState,
  intent: &DocumentReviewNotificationIntent,
) -> Result<Option<ReviewNotificationDropReason>, JobError> {
  let active_user = state
    .auth()
    .get_user_by_id(intent.recipient_id)
    .await
    .map_err(|_| retry("document review notification recipient lookup failed"))?
    .is_some_and(|user| !user.disabled);
  if !active_user {
    return Ok(Some(ReviewNotificationDropReason::RecipientUnavailable));
  }

  let active_workspace = state
    .workspace()
    .get_workspace(intent.workspace_id)
    .await
    .map_err(|_| retry("document review notification workspace lookup failed"))?
    .is_some_and(|ws| ws.deleted_at.is_none());
  if !active_workspace {
    return Ok(Some(ReviewNotificationDropReason::RecipientUnavailable));
  }

  let active_member = state
    .workspace()
    .effective_member(intent.workspace_id, intent.recipient_id)
    .await
    .map_err(|_| retry("document review notification membership lookup failed"))?
    .is_some_and(|member| member.status == MembershipStatus::Accepted);
  if !active_member {
    return Ok(Some(ReviewNotificationDropReason::RecipientUnavailable));
  }

  if matches!(
    intent.kind,
    DocumentReviewNotificationKind::Requested | DocumentReviewNotificationKind::Reminder
  ) {
    let readable_doc = state
      .doc()
      .get_metadata(intent.doc_id)
      .await
      .map_err(|_| retry("document review notification document lookup failed"))?
      .is_some_and(|doc| doc.workspace_id == Some(intent.workspace_id) && !doc.blocked && doc.deleted_at.is_none());
    if !readable_doc {
      return Ok(Some(ReviewNotificationDropReason::DocumentAccessUnavailable));
    }
    let can_read = state
      .permission_service()
      .get_effective_doc_role(intent.recipient_id, intent.workspace_id, intent.doc_id)
      .await
      .map_err(|_| retry("document review notification document ACL lookup failed"))?
      .can(DocAction::Read);
    if !can_read {
      return Ok(Some(ReviewNotificationDropReason::DocumentAccessUnavailable));
    }
  }

  if intent.kind == DocumentReviewNotificationKind::Reminder {
    let expected_revision: Option<Option<String>> = sqlx::query_scalar(
      "SELECT accepted_json #>> '{documentReview,plan,sourceRevision}'
       FROM workspace_automation_runs
       WHERE id = $1
         AND origin_kind = 'document_review'
         AND status IN ('queued', 'running')
         AND review_outcome_json IS NULL
         AND review_invalid_reason IS NULL
         AND review_expired_at IS NULL
         AND (review_deadline_at IS NULL OR review_deadline_at > clock_timestamp())",
    )
    .bind(intent.run_id)
    .fetch_optional(pool)
    .await
    .map_err(|_| retry("document review reminder run lookup failed"))?;
    let Some(Some(expected_revision)) = expected_revision else {
      return Ok(Some(ReviewNotificationDropReason::ReviewNoLongerPending));
    };
    let full_doc = match state.doc().load_full_doc(intent.workspace_id, intent.doc_id).await {
      Ok(bytes) => bytes,
      Err(AuthError::Storage(_)) => {
        return Err(retry("document review reminder document revision lookup failed"));
      }
      Err(_) => {
        return Ok(Some(ReviewNotificationDropReason::DocumentAccessUnavailable));
      }
    };
    let live_revision = myoxus_application::doc::canonical_yjs_revision(&full_doc)
      .map_err(|_| retry("document review reminder document revision decode failed"))?;
    if live_revision != expected_revision {
      return Ok(Some(ReviewNotificationDropReason::ReviewNoLongerPending));
    }
  }

  Ok(None)
}
