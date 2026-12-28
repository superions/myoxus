// SPDX-License-Identifier: AGPL-3.0-or-later
//! Transactional outbox processor, workspace-content queue reconciler, and moved-blob cleanup.

use std::sync::Arc;

use myoxus_application::ports::{BlobStoragePort, PortError, PortResult};
use myoxus_application::workspace_content_operation::coordination::{
  WorkspaceContentClusterCoordinator, WorkspaceContentRealtimeSignal,
};
use myoxus_application::workspace_content_operation::notification::WorkspaceContentNotificationDispatcher;
use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentOperationStatus, WorkspaceContentResourceKind, WorkspaceContentResourceRef,
};
use myoxus_infrastructure::workspace_content_operation::PgWorkspaceContentOperationRepository;

use crate::state::ApiState;

// ─── Outbox Processor ────────────────────────────────────────────────────────

/// Drain SQL document-change windows and existing outbox events. Only the
/// existing queued categories use Redis; change windows complete in PostgreSQL.
///
/// Runs a polling loop with ~1 second sleep between iterations.
/// Events are marked processed only after successful enqueue.
pub async fn run_outbox_processor(
  pool: sqlx::PgPool,
  redis_queue: myoxus_worker::RedisQueue,
  state: ApiState,
  workspace_content_repo: Arc<PgWorkspaceContentOperationRepository>,
  scheduling: Arc<myoxus_infrastructure::scheduling::PgSchedulingRepository>,
  mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
  tracing::info!("outbox processor started");
  let document_changes = myoxus_application::notification::document_change::DocumentChangeDispatcher::new(
    Arc::new(myoxus_infrastructure::notification::document_change::SqlxDocumentChangeStore::new(pool.clone())),
    state.auth().clone(),
    state.doc().clone(),
    state.permission_service(),
  );

  let mut interval = tokio::time::interval(std::time::Duration::from_secs(1));
  interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  let scheduling_interval = std::time::Duration::from_secs(state.config.worker.cron_tick_interval_seconds);
  let mut next_scheduling = tokio::time::Instant::now();

  loop {
    tokio::select! {
      changed = shutdown.changed() => {
        if changed.is_err() || *shutdown.borrow() { break; }
      }
      _ = interval.tick() => {
        // SQL completion precedes any Redis-dependent work. Fanout is only
        // an acceleration after commit and never contains document content.
        match document_changes.dispatch_due(chrono::Utc::now(), 50, &state.user_preference_defaults().await).await {
          Ok(notifications) => {
            for notification in notifications {
              crate::websocket::publish_user_notification(
                state.redis_ws_adapter().map(AsRef::as_ref), notification.user_id,
                "notification_new", serde_json::json!({"notificationId":notification.id}),
              ).await;
            }
          }
          Err(error) => tracing::warn!(error = %error, "document change batch drain failed"),
        }
        let publisher = crate::document_broadcast_outbox::SocketWorkspaceDocumentBroadcastPublisher::new(&state);
        if let Err(e) = crate::document_broadcast_outbox::process_workspace_doc_broadcast_batch(&pool, &publisher).await {
          tracing::warn!(error = %e, "workspace document broadcast outbox batch failed");
        }
        if let Err(e) = process_outbox_batch(&pool, &redis_queue, &state, &workspace_content_repo, &scheduling).await {
          tracing::warn!(error = %e, "outbox processor batch failed");
        }
        if let Err(e) = crate::runtime::workers::audit_siem::drain_pending_siem_batch(&pool, &redis_queue, &state).await
        {
          tracing::warn!(error = %e, "audit SIEM watermark batch enqueue failed");
        }
        if tokio::time::Instant::now() >= next_scheduling {
          next_scheduling = tokio::time::Instant::now() + scheduling_interval;
          match tokio::time::timeout(std::time::Duration::from_millis(750), scheduling.dispatch_due(chrono::Utc::now(), 50)).await {
            Ok(Ok(report)) => tracing::debug!(admitted=report.admitted, blocked=report.blocked,
              raced=report.raced, budget_exhausted=report.budget_exhausted, "scheduled admission batch completed"),
            _ => tracing::warn!("scheduled admission batch unavailable; pending SQL slots retained"),
          }
        }
      }
    }
  }

  tracing::info!("outbox processor stopped");
}

/// Re-emit content-free wake-ups from authoritative nonterminal SQL state.
///
/// Wake-up loss or Redis downtime never changes operation semantics. A fresh
/// API process reconstructs the queue from PostgreSQL and duplicate deliveries
/// are absorbed by the worker's compare-and-transition contract.
pub async fn run_workspace_content_queue_reconciler(
  coordinator: Arc<WorkspaceContentClusterCoordinator>,
  mut shutdown: tokio::sync::watch::Receiver<bool>,
) {
  const RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(15);
  let mut interval = tokio::time::interval(RECONCILE_INTERVAL);
  interval.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
  loop {
    tokio::select! {
      changed = shutdown.changed() => {
        if changed.is_err() || *shutdown.borrow() {
          break;
        }
      }
      _ = interval.tick() => {
        if let Err(error) = coordinator.reconcile(1_000).await {
          tracing::warn!(
            dependency = error.dependency(),
            "XWS queue reconciliation failed; durable operations remain recoverable"
          );
        }
      }
    }
  }
}

pub async fn process_outbox_batch(
  pool: &sqlx::PgPool,
  redis_queue: &myoxus_worker::RedisQueue,
  state: &ApiState,
  workspace_content_repo: &Arc<PgWorkspaceContentOperationRepository>,
  scheduling: &myoxus_infrastructure::scheduling::PgSchedulingRepository,
) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
  use myoxus_application::workspace_content_operation::WorkspaceContentOperationRepository;
  use myoxus_domain::repositories::{OutboxRepository, PageRequest};

  if let Some(fanout) = state.redis_ws_adapter() {
    let dispatcher = WorkspaceContentNotificationDispatcher::new(
      workspace_content_repo.clone(),
      Arc::new(state.notification().clone()),
      fanout.clone(),
    );
    dispatcher.dispatch(50).await?;
  }

  let outbox = myoxus_infrastructure::outbox::SqlxOutboxRepository::new(pool.clone());
  let rows = outbox
    .list_unprocessed_non_document_broadcast_events(PageRequest { limit: 50, offset: 0 })
    .await?;

  if rows.is_empty() {
    return Ok(());
  }

  tracing::debug!(count = rows.len(), "outbox processor: processing batch");
  let recurrence_deadline = tokio::time::Instant::now() + std::time::Duration::from_millis(500);

  for row in rows {
    let event_id = row.id;
    let event_type = match row.event_type {
      myoxus_domain::entities::OutboxEventType::Mention => "mention",
      myoxus_domain::entities::OutboxEventType::Invite => "invite",
      myoxus_domain::entities::OutboxEventType::CommentReply => "comment_reply",
      myoxus_domain::entities::OutboxEventType::AccessChange => "access_change",
      myoxus_domain::entities::OutboxEventType::DocUpdated => "doc_updated",
      myoxus_domain::entities::OutboxEventType::WorkspaceDocBroadcast => "workspace_doc_broadcast",
      myoxus_domain::entities::OutboxEventType::WorkspaceContentPublished => "workspace_content_published",
      myoxus_domain::entities::OutboxEventType::HistoryCaptured => "history_captured",
      myoxus_domain::entities::OutboxEventType::CalendarMail => "calendar_mail",
      myoxus_domain::entities::OutboxEventType::DatabaseTaskNotification => "database_task_notification",
      myoxus_domain::entities::OutboxEventType::WorkspaceAutomationTrigger => "workspace_automation_trigger",
      myoxus_domain::entities::OutboxEventType::WorkspaceAutomationSignal => "workspace_automation_signal",
      myoxus_domain::entities::OutboxEventType::TaskRecurrenceDue => "task_recurrence_due",
      myoxus_domain::entities::OutboxEventType::CalendarReminderDue => "calendar_reminder_due",
      myoxus_domain::entities::OutboxEventType::DatabaseReminderDue => "database_reminder_due",
      myoxus_domain::entities::OutboxEventType::GitCronDue => "git_cron_due",
      myoxus_domain::entities::OutboxEventType::GitPollingDue => "git_polling_due",
      myoxus_domain::entities::OutboxEventType::GitRotationDue => "git_rotation_due",
      myoxus_domain::entities::OutboxEventType::RegisteredJobDue => "registered_job_due",
      myoxus_domain::entities::OutboxEventType::McpApiKeyCreated => "mcp_api_key_created",
      myoxus_domain::entities::OutboxEventType::DocumentReviewNotification => "document_review_notification",
      myoxus_domain::entities::OutboxEventType::DocumentReviewReminderDue => "document_review_reminder_due",
    };
    let payload = row.payload;

    let (job_name, job_data) = match event_type {
      "registered_job_due" => {
        let delivery: myoxus_domain::scheduling::registered::RegisteredDispatch = serde_json::from_value(payload)?;
        if !myoxus_infrastructure::scheduling::registered::delivery_is_current(pool, &delivery).await? {
          outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        } else {
          match redis_queue.enqueue_registered(&delivery).await {
            Ok(()) => outbox.mark_event_processed(event_id, chrono::Utc::now()).await?,
            Err(_) => tracing::warn!(%event_id,"registered worker queue handoff unavailable"),
          }
        }
        continue;
      }
      "git_rotation_due" => {
        let envelope: myoxus_domain::scheduling::GitRotationDispatch = serde_json::from_value(payload)?;
        match crate::git_sync_engine::scheduler::dispatch_rotation_intent(pool, redis_queue, &envelope).await {
          Ok(()) => outbox.mark_event_processed(event_id, chrono::Utc::now()).await?,
          Err(_) => tracing::warn!(%event_id,"native Git rotation handoff unavailable"),
        }
        continue;
      }
      "git_cron_due" | "git_polling_due" => {
        let envelope: myoxus_domain::scheduling::GitScheduleDispatch = serde_json::from_value(payload)?;
        let source = if event_type == "git_cron_due" {
          myoxus_domain::git_sync::GitSyncRunSource::Cron
        } else {
          myoxus_domain::git_sync::GitSyncRunSource::Polling
        };
        match crate::git_sync_engine::scheduler::dispatch_scheduled_intent(pool, redis_queue, &envelope, source).await {
          Ok(()) => {
            outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
          }
          Err(_) => tracing::warn!(%event_id,"Scheduled Git queue handoff unavailable"),
        }
        continue;
      }
      "database_reminder_due" => {
        match crate::database_reminder_notification::enqueue_database_row_reminder_intent(
          pool,
          redis_queue,
          event_id,
          payload,
        )
        .await
        {
          Ok(()) => {
            outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
          }
          Err(_) => tracing::warn!(%event_id,"Database reminder queue handoff unavailable"),
        }
        continue;
      }
      "calendar_reminder_due" => {
        let admitted: myoxus_application::calendar::ReminderDispatchPayload = serde_json::from_value(payload)?;
        let fence = admitted
          .admission
          .as_ref()
          .ok_or("Calendar reminder outbox admission missing")?;
        match myoxus_infrastructure::scheduling::reminders::delivery_is_current(pool, admitted.reminder_id, fence).await
        {
          Ok(current) => {
            let result = if current {
              redis_queue
                .enqueue_idempotent(
                  "calendar-reminder",
                  &event_id.to_string(),
                  "calendar.processReminder",
                  serde_json::to_value(&admitted)?,
                  myoxus_worker::JobOptions {
                    max_attempts: 8,
                    ..Default::default()
                  },
                )
                .await
                .map(|_| ())
            } else {
              Ok(())
            };
            if result.is_ok() {
              outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
            } else {
              tracing::warn!(%event_id,"Calendar reminder queue handoff unavailable");
            }
          }
          Err(_) => tracing::warn!(%event_id,"Calendar reminder receipt read unavailable"),
        }
        continue;
      }
      "task_recurrence_due" => {
        // Leave excess wake-ups pending, but keep visiting ordinary categories.
        let remaining = recurrence_deadline.saturating_duration_since(tokio::time::Instant::now());
        if remaining.is_zero() {
          continue;
        }
        if !matches!(
          tokio::time::timeout(
            remaining,
            crate::workspace_automation_worker::dispatch_recurring_task_completion(pool, scheduling, event_id)
          )
          .await,
          Ok(Ok(()))
        ) {
          tracing::warn!(%event_id, "native Task recurrence handoff unavailable");
        }
        continue;
      }
      "workspace_automation_signal" => {
        if let Some(service) = state.workspace_automation_service()
          && crate::workspace_automation_worker::dispatch_committed_signal(pool, &service, event_id)
            .await
            .is_err()
        {
          tracing::warn!(%event_id, "workspace automation signal handoff failed");
        }
        continue;
      }
      "workspace_automation_trigger" => {
        if let Some(service) = state.workspace_automation_service()
          && crate::workspace_automation_worker::dispatch_committed_trigger(pool, &service, event_id)
            .await
            .is_err()
        {
          tracing::warn!(%event_id, "workspace automation trigger handoff failed");
        }
        continue;
      }
      "database_task_notification" => {
        match crate::database_task_notification::enqueue(pool, redis_queue, event_id, &payload).await {
          Ok(()) => {
            if outbox.mark_event_processed(event_id, chrono::Utc::now()).await.is_err() {
              tracing::warn!(%event_id, "Task notification SQL handoff acknowledgement failed");
            }
          }
          Err(_) => tracing::warn!(%event_id, "Task notification queue handoff failed"),
        }
        continue;
      }
      "calendar_mail" => {
        let mut data = payload.clone();
        data["intentId"] = serde_json::json!(event_id);
        redis_queue
          .enqueue_idempotent(
            "notification",
            &format!("calendar-mail:{event_id}"),
            "notification.sendCalendarMail",
            data,
            myoxus_worker::JobOptions::default(),
          )
          .await?;
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      "mcp_api_key_created" => {
        crate::mcp_api_key_notification::enqueue_mcp_api_key_created_notification(redis_queue, event_id, &payload)
          .await?;
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      "document_review_notification" | "document_review_reminder_due" => {
        match crate::document_review_notification::enqueue(pool, redis_queue, event_id, &payload).await {
          Ok(()) => {
            if outbox.mark_event_processed(event_id, chrono::Utc::now()).await.is_err() {
              tracing::warn!(%event_id, "document review notification SQL handoff acknowledgement failed");
            }
          }
          Err(_) => tracing::warn!(%event_id, "document review notification queue handoff failed"),
        }
        continue;
      }
      "invite" => {
        // Creating a shareable link has no recipient. Member invitations use
        // invitedUserId in the persisted outbox, whereas the worker uses userId.
        if payload.get("inviteLinkId").is_some() {
          outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
          continue;
        }
        let user_id = payload
          .get("invitedUserId")
          .or_else(|| payload.get("userId"))
          .and_then(serde_json::Value::as_str)
          .ok_or("invitation outbox recipient is missing")?
          .parse::<uuid::Uuid>()?;
        let workspace_id = payload
          .get("workspaceId")
          .and_then(serde_json::Value::as_str)
          .ok_or("invitation outbox workspace is missing")?
          .parse::<uuid::Uuid>()?;
        let Some(member) = state.workspace().get_member(workspace_id, user_id).await? else {
          // A revoked invitation must not become an actionable notification.
          outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
          continue;
        };
        if matches!(
          member.status,
          myoxus_domain::entities::MembershipStatus::Accepted | myoxus_domain::entities::MembershipStatus::Revoked
        ) {
          outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
          continue;
        }
        let workspace = state.workspace().get_workspace(workspace_id).await?;
        let inviter_id = payload
          .get("inviterId")
          .and_then(serde_json::Value::as_str)
          .ok_or("invitation outbox inviter is missing")?
          .parse::<uuid::Uuid>()?;
        let inviter = state.auth().get_user_by_id(inviter_id).await?;
        // The existing Inbox consumes these projections and the membership ID,
        // not only flat routing IDs. Resolve them for already-persisted events too.
        let job_data = serde_json::json!({
          "userId": user_id,
          "inviteId": member.invite_id,
          "inviterId": inviter_id,
          "workspaceId": workspace_id,
          "workspace": workspace.filter(|value| value.deleted_at.is_none()).map(|value| serde_json::json!({
            "id": value.id, "name": value.name,
          })),
          "createdByUser": inviter.map(|value| serde_json::json!({
            "name": value.name, "avatarUrl": value.avatar_url,
          })),
          "notificationType": "invitation",
        });
        ("notification.sendInvitation", job_data)
      }
      "mention" | "comment_reply" => {
        crate::comment_notification::enqueue_comment_notification(pool, redis_queue, state, &payload).await?;
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      "access_change" => {
        let action = payload["action"].as_str().unwrap_or_default();
        let workspace_id = payload["workspaceId"]
          .as_str()
          .ok_or("access change workspace missing")?
          .parse::<uuid::Uuid>()?;
        let mut deliveries = Vec::new();
        let user_id = payload["userId"]
          .as_str()
          .and_then(|value| value.parse::<uuid::Uuid>().ok());
        match action {
          "invite_accepted" | "invite_link_pending_accepted" => {
            if let Some(accepted_by) = user_id {
              let member = state.workspace().get_member(workspace_id, accepted_by).await?;
              let inviter = payload["inviterId"]
                .as_str()
                .and_then(|value| value.parse().ok())
                .or_else(|| member.as_ref().and_then(|member| member.invited_by_user_id));
              if let Some(inviter) = inviter {
                deliveries.push((inviter, "invitation_accepted", Some(accepted_by)));
              }
            }
          }
          "invite_link_joined_under_review" => {
            let mut offset = 0;
            loop {
              let members = state.workspace().list_members(workspace_id, offset, 100, None).await?;
              let count = members.len();
              for member in members {
                if member.status == myoxus_domain::entities::MembershipStatus::Accepted
                  && member.role >= myoxus_domain::entities::WorkspaceRole::Admin
                {
                  deliveries.push((member.user.id, "invitation_review_request", user_id));
                }
              }
              if count < 100 {
                break;
              }
              offset += 100;
            }
          }
          "admin_added" | "member_approved" | "member_revoked" | "member_role_updated" | "document_shared" => {
            if let Some(recipient) = user_id {
              let kind = match action {
                "admin_added" => "member_added",
                "member_approved" => "invitation_review_approved",
                "member_revoked" if payload["underReview"].as_bool() == Some(true) => "invitation_review_declined",
                "member_revoked" => "member_removed",
                "member_role_updated" => "role_changed",
                _ => "doc_shared",
              };
              let actor = payload["actorUserId"]
                .as_str()
                .or_else(|| payload["addedBy"].as_str())
                .and_then(|value| value.parse().ok());
              deliveries.push((recipient, kind, actor));
            }
          }
          "ownership_transferred" => {
            for key in ["previousOwnerId", "newOwnerId"] {
              if let Some(recipient) = payload[key].as_str().and_then(|value| value.parse().ok()) {
                deliveries.push((recipient, "role_changed", None));
              }
            }
          }
          _ => {}
        }
        for (recipient, kind, actor) in deliveries {
          let workspace = state.workspace().get_workspace(workspace_id).await?;
          let created_by = if let Some(actor) = actor {
            state.auth().get_user_by_id(actor).await?
          } else {
            None
          };
          let mut data = payload.clone();
          data["userId"] = serde_json::json!(recipient);
          data["reviewUserId"] = serde_json::json!(user_id);
          data["actorUserId"] = serde_json::json!(actor);
          data["notificationType"] = serde_json::json!(kind);
          data["idempotencyKey"] = serde_json::json!(format!("access-change:{event_id}:{recipient}"));
          data["workspace"] =
            serde_json::json!(workspace.map(|workspace| serde_json::json!({"id":workspace.id,"name":workspace.name})));
          data["createdByUser"] =
            serde_json::json!(created_by.map(|user| serde_json::json!({"name":user.name,"avatarUrl":user.avatar_url})));
          let key = data["idempotencyKey"].as_str().ok_or("access change key missing")?;
          redis_queue
            .enqueue_idempotent(
              "notification",
              key,
              "notification.sendAccessChange",
              data.clone(),
              myoxus_worker::JobOptions::default(),
            )
            .await?;
        }
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      "doc_updated" => {
        // Native lifecycle publication, including unopened template copies,
        // owns a durable search request independently of client sync pushes.
        let indexer = state.search_indexer().ok_or("document search indexer is unavailable")?;
        outbox
          .process_document_search_update(event_id, indexer.as_ref())
          .await?;
        continue;
      }
      "history_captured" => {
        let profile_id = payload
          .get("profileId")
          .and_then(serde_json::Value::as_str)
          .ok_or("history capture outbox profile id is missing")?
          .parse::<uuid::Uuid>()?;
        let history_id = payload
          .get("historyId")
          .and_then(serde_json::Value::as_i64)
          .ok_or("history capture outbox history id is missing")?;
        let generation = payload
          .get("activationGeneration")
          .and_then(serde_json::Value::as_i64)
          .ok_or("history capture outbox activation generation is missing")?;
        let policy = state.effective_git_sync_policy().await?.lifecycle_policy();
        let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
        store
          .admit_history_capture(profile_id, history_id, generation, &policy)
          .await?;
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      "workspace_content_published" => {
        let operation_id = payload
          .get("operationId")
          .and_then(serde_json::Value::as_str)
          .ok_or("workspace content outbox operation id is missing")?
          .parse::<uuid::Uuid>()?;
        let workspace_id = payload
          .get("targetWorkspaceId")
          .and_then(serde_json::Value::as_str)
          .ok_or("workspace content outbox workspace id is missing")?
          .parse::<uuid::Uuid>()?;
        let resources: Vec<WorkspaceContentResourceRef> = serde_json::from_value(
          payload
            .get("resources")
            .cloned()
            .ok_or("workspace content outbox resources are missing")?,
        )?;
        let tag_ids = resources
          .iter()
          .filter(|resource| {
            resource.kind() == WorkspaceContentResourceKind::Tag && resource.workspace_id() == workspace_id
          })
          .map(|resource| resource.resource_id().parse::<uuid::Uuid>())
          .collect::<Result<Vec<_>, _>>()?;
        if !tag_ids.is_empty() {
          let tags = state
            .workspace_tag_service()
            .ok_or("workspace tag service is unavailable")?;
          if let Err(error) = tags.refresh_workspace_content_tags(workspace_id, &tag_ids).await {
            tracing::error!(%operation_id, phase = "post_commit", dependency_code = error.code,
              "workspace_content.tag_projection_pending");
            continue;
          }
        }
        let resource_count = i64::try_from(resources.len()).unwrap_or(i64::MAX);
        let coordinator = state
          .workspace_content_cluster_coordinator()
          .ok_or("workspace content cluster coordinator is unavailable")?;
        // Publication updates storage statistics outside the ordinary
        // DocStore/BlobStore write paths. The usage key is shared by all
        // instances, so deleting it once before the durable fanout prevents a
        // stale quota projection on every node.
        myoxus_infrastructure::quota_cache::QuotaCache::new(state.redis_port(), &state.config.redis.namespace)
          .invalidate_usage(workspace_id)
          .await;
        if let Some(source_workspace_id) = payload
          .get("sourceWorkspaceId")
          .and_then(serde_json::Value::as_str)
          .map(str::parse::<uuid::Uuid>)
          .transpose()?
        {
          // A move invalidates asset manifests in both workspaces. Link has no source-publication effect. Keep
          // this committed side effect retryable through the existing outbox.
          let mut public_projection_ready = true;
          for changed_workspace_id in [source_workspace_id, workspace_id] {
            if let Err(error) = state
              .public_repository()
              .invalidate_workspace(changed_workspace_id)
              .await
            {
              let (cause, error_kind) = match error {
                myoxus_application::public::PublicError::Repository(_) => {
                  (WorkspaceContentErrorCode::DatabaseUnavailable, "public_repository")
                }
                myoxus_application::public::PublicError::Render(_) => {
                  (WorkspaceContentErrorCode::EncodingFailed, "public_render")
                }
              };
              tracing::error!(%operation_id, phase = "post_commit", cause = cause.as_str(), error_kind,
                "workspace_content.public_projection_pending");
              public_projection_ready = false;
              break;
            }
          }
          if !public_projection_ready {
            continue;
          }
          let source_resources: Vec<WorkspaceContentResourceRef> = serde_json::from_value(
            payload
              .get("sourceResources")
              .cloned()
              .ok_or("workspace content source resources are missing")?,
          )?;
          let tag_ids = source_resources
            .iter()
            .filter(|resource| {
              resource.kind() == WorkspaceContentResourceKind::Tag && resource.workspace_id() == source_workspace_id
            })
            .map(|resource| resource.resource_id().parse::<uuid::Uuid>())
            .collect::<Result<Vec<_>, _>>()?;
          if !tag_ids.is_empty() {
            let tags = state
              .workspace_tag_service()
              .ok_or("workspace tag service is unavailable")?;
            if let Err(error) = tags.refresh_workspace_content_tags(source_workspace_id, &tag_ids).await {
              tracing::error!(%operation_id, phase = "post_commit", dependency_code = error.code,
                "workspace_content.tag_projection_pending");
              continue;
            }
          }
          if let Err(error) =
            cleanup_moved_source_blobs(pool, state.storage().as_ref(), source_workspace_id, &source_resources).await
          {
            tracing::warn!(
              event_id = %event_id,
              error = %error,
              "workspace content source Blob cleanup failed; event remains pending"
            );
            continue;
          }
          myoxus_infrastructure::quota_cache::QuotaCache::new(state.redis_port(), &state.config.redis.namespace)
            .invalidate_usage(source_workspace_id)
            .await;
          if let Err(error) = coordinator
            .publish_committed_change(
              WorkspaceContentRealtimeSignal {
                workspace_id: source_workspace_id,
                operation_id,
                status: WorkspaceContentOperationStatus::Succeeded,
              },
              source_resources,
            )
            .await
          {
            tracing::warn!(
              event_id = %event_id,
              error = %error,
              "workspace content source publication fanout failed; event remains pending"
            );
            continue;
          }
        }
        if let Err(error) = coordinator
          .publish_committed_change(
            WorkspaceContentRealtimeSignal {
              workspace_id,
              operation_id,
              status: WorkspaceContentOperationStatus::Succeeded,
            },
            resources,
          )
          .await
        {
          tracing::warn!(event_id = %event_id, error = %error, "workspace content publication fanout failed; event remains pending");
          continue;
        }
        if let Some(operation) = workspace_content_repo.get(operation_id).await?
          && operation.status == WorkspaceContentOperationStatus::Succeeded
        {
          state
            .audit_recorder()
            .record(
              myoxus_application::audit::AuditEvent::mutation(
                "workspace_content.succeeded",
                myoxus_application::audit::AuditCategory::Workspace,
                Some(myoxus_application::audit::AuditTarget::entity(
                  "workspace_content_operation",
                  operation_id,
                  None,
                )),
                myoxus_application::audit::AuditActor::user(operation.actor_id, None),
                None,
                Some(serde_json::json!({
                  "operationId": operation_id,
                  "operationKind": operation.kind.as_str(),
                  "sourceWorkspaceId": operation.source_workspace_id,
                  "targetWorkspaceId": operation.target_workspace_id,
                  "resourceCount": resource_count,
                  "status": "succeeded",
                })),
              )
              .with_metadata(serde_json::json!({
                "diagnosticInstanceId": operation.diagnostic_instance_id,
              })),
            )
            .await;
        }
        outbox.mark_event_processed(event_id, chrono::Utc::now()).await?;
        continue;
      }
      other => {
        tracing::debug!(event_id = %event_id, event_type = other, "outbox: unknown event type, skipping");
        if let Err(e) = outbox.mark_event_processed(event_id, chrono::Utc::now()).await {
          tracing::error!(event_id = %event_id, error = %e, "outbox: failed to mark event as processed — may be reprocessed");
        }
        continue;
      }
    };

    let opts = myoxus_worker::JobOptions::default();
    match redis_queue.enqueue("notification", job_name, job_data, opts).await {
      Ok(job_id) => {
        tracing::debug!(event_id = %event_id, %job_id, job_name, "outbox: enqueued notification job");
        if let Err(e) = outbox.mark_event_processed(event_id, chrono::Utc::now()).await {
          tracing::warn!(event_id = %event_id, error = %e, "outbox: failed to mark event processed");
        }
      }
      Err(e) => {
        tracing::warn!(event_id = %event_id, job_name, error = %e, "outbox: failed to enqueue job, will retry");
      }
    }
  }

  Ok(())
}

/// Drain historical source-delete events without deleting a live canonical Blob.
/// New transfers retain source catalogs/bytes and emit no such deletion intent.
pub async fn cleanup_moved_source_blobs(
  pool: &sqlx::PgPool,
  storage: &dyn BlobStoragePort,
  source_workspace_id: uuid::Uuid,
  source_resources: &[WorkspaceContentResourceRef],
) -> PortResult<()> {
  for resource in source_resources
    .iter()
    .filter(|resource| resource.kind() == WorkspaceContentResourceKind::Blob)
  {
    if resource.workspace_id() != source_workspace_id {
      return Err(PortError::InvalidInput(
        "workspace content source Blob belongs to a different workspace".to_string(),
      ));
    }
    let mut tx = pool
      .begin()
      .await
      .map_err(|_| PortError::Transport("canonical source Blob cleanup transaction failed".into()))?;
    let key = format!("{source_workspace_id}/{}", resource.resource_id());
    let unreferenced =
      myoxus_infrastructure::blob::SqlxBlobStore::lock_unreferenced_import_object_cleanup_in_tx(&mut tx, &key, None)
        .await
        .map_err(|_| PortError::Transport("canonical source Blob cleanup fence failed".into()))?;
    if unreferenced {
      storage.delete_blob(&key).await?;
    }
    tx.commit()
      .await
      .map_err(|_| PortError::Transport("canonical source Blob cleanup acknowledgement failed".into()))?;
  }
  Ok(())
}

#[cfg(test)]
mod tests {
  use bytes::Bytes;
  use myoxus_application::ports::{BlobStoragePort, BlobWriteRequest, PortError};
  use myoxus_domain::workspace_content_operation::{WorkspaceContentResourceKind, WorkspaceContentResourceRef};
  use myoxus_infrastructure::storage::StorageAdapter;
  use uuid::Uuid;

  use super::cleanup_moved_source_blobs;

  #[tokio::test]
  async fn legacy_move_source_cleanup_rejects_foreign_workspace() {
    let root = tempfile::tempdir().expect("temporary Blob storage");
    let storage = StorageAdapter::new_fs(root.path().to_str().expect("UTF-8 storage root")).expect("Blob storage");
    let source_workspace_id = Uuid::new_v4();
    let other_workspace_id = Uuid::new_v4();
    let blob_id = "move-source-blob";
    let source_key = format!("{source_workspace_id}/{blob_id}");
    let other_key = format!("{other_workspace_id}/{blob_id}");
    for key in [&source_key, &other_key] {
      storage
        .write_blob(BlobWriteRequest {
          key: key.clone(),
          content_type: Some("application/octet-stream".to_string()),
          body: Bytes::from_static(b"payload"),
        })
        .await
        .expect("seed Blob");
    }
    let pool = sqlx::postgres::PgPoolOptions::new()
      .connect_lazy("postgres://unused:unused@127.0.0.1:1/unused")
      .expect("lazy pool");
    let wrong_workspace_resource =
      WorkspaceContentResourceRef::new(other_workspace_id, WorkspaceContentResourceKind::Blob, blob_id)
        .expect("wrong-workspace Blob resource");
    assert!(matches!(
      cleanup_moved_source_blobs(&pool, &storage, source_workspace_id, &[wrong_workspace_resource]).await,
      Err(PortError::InvalidInput(_))
    ));
    assert!(
      storage.read_blob(&other_key).await.is_ok(),
      "a malformed outbox resource must not delete another workspace's object"
    );
  }
}
