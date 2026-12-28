// SPDX-License-Identifier: AGPL-3.0-or-later
//! Notification queue `JobHandler` and calendar mail error mapping.

use std::sync::Arc;

use myoxus_application::ports::MailPort;

use crate::state::ApiState;
use crate::websocket::redis_adapter::RedisWsAdapter;

// ─── Queue Handlers ──────────────────────────────────────────────────────────

pub fn calendar_mail_job_error(error: myoxus_application::auth::AuthError) -> myoxus_worker::JobError {
  match error {
    myoxus_application::auth::AuthError::InvalidInput(message) => myoxus_worker::JobError::Permanent(message),
    myoxus_application::auth::AuthError::Storage(message) => myoxus_worker::JobError::Retryable(message),
    _ => myoxus_worker::JobError::Retryable("Calendar mail unavailable".into()),
  }
}

/// Notification queue handler.
///
/// Job names use BullMQ format: `"notification.sendInvitation"`, etc.
/// Each job payload must include `userId` (the recipient) and may include
/// `notificationType`, `level`, `idempotencyKey`, and `payload` fields.
///
/// For backward compatibility, if `notificationType` is absent, it is inferred
/// from the job name.
pub struct NotificationQueueHandler {
  pub state: ApiState,
  pub calendar_mail_dispatcher: myoxus_application::calendar::mail::CalendarSchedulingMailDispatcher,
  pub notification_adapter: Option<Arc<RedisWsAdapter>>,
  pub notification_service: Arc<myoxus_application::notification::NotificationService>,
  pub mail: Arc<dyn MailPort>,
  pub auth_store: Arc<dyn myoxus_application::auth::AuthStore>,
  pub database_reminders: Option<Arc<myoxus_application::database::DatabaseReminderService>>,
  pub database_pool: sqlx::PgPool,
  pub database_repository: Arc<myoxus_infrastructure::workspace_database::PgDatabaseRepository>,
}

#[async_trait::async_trait]
impl myoxus_worker::JobHandler for NotificationQueueHandler {
  fn queue_name(&self) -> &str {
    "notification"
  }

  async fn process(&self, job: &myoxus_worker::Job) -> Result<Option<serde_json::Value>, myoxus_worker::JobError> {
    use myoxus_worker::JobError;
    let data = &job.data;
    let job_name = job.name.as_str();

    if job_name == "notification.sendDatabaseTaskNotification" {
      return crate::database_task_notification::dispatch(
        &self.database_pool,
        &self.state,
        data,
        self.database_repository.clone(),
      )
      .await
      .map(Some);
    }

    if job_name == crate::document_review_notification::DOCUMENT_REVIEW_NOTIFICATION_JOB_NAME {
      return crate::document_review_notification::dispatch(&self.database_pool, &self.state, data)
        .await
        .map(Some);
    }

    if job_name == "notification.sendCalendarMail" {
      let intent = myoxus_application::calendar::mail::CalendarSchedulingMailIntent::from_payload(data)
        .map_err(calendar_mail_job_error)?;
      self
        .calendar_mail_dispatcher
        .dispatch(&intent)
        .await
        .map_err(calendar_mail_job_error)?;
      return Ok(Some(serde_json::json!({"delivered":true})));
    }

    if job_name == crate::mcp_api_key_notification::MCP_API_KEY_CREATED_JOB_NAME {
      let delivered = crate::mcp_api_key_notification::dispatch_mcp_api_key_created_notification(
        &self.state,
        self.mail.as_ref(),
        data,
      )
      .await?;
      return Ok(Some(serde_json::json!({"delivered": delivered})));
    }

    if job_name == "notification.sendDatabaseRowReminder" {
      crate::database_reminder_notification::dispatch_database_row_reminder_notification(
        &self.notification_service,
        self.notification_adapter.as_deref(),
        self.database_reminders.as_deref(),
        data,
      )
      .await?;
      return Ok(None);
    }

    if job_name == "notification.sendComment" {
      let notification = crate::comment_notification::dispatch_comment_notification(&self.state, data).await?;
      return Ok(Some(match notification {
        Some(notification) => serde_json::json!({"notificationId": notification.id}),
        None => serde_json::json!({"suppressed": true}),
      }));
    }

    // Handle sendMail: dispatch to MailPort based on template name.
    if job_name == "notification.sendMail" {
      let to = data["to"].as_str().unwrap_or("").to_string();
      let template = data["template"].as_str().unwrap_or("").to_string();
      let params = &data["params"];

      if to.is_empty() {
        tracing::warn!(job_id = %job.id, "notification.sendMail missing 'to' field, skipping");
        return Ok(None);
      }
      if template.is_empty() {
        tracing::warn!(job_id = %job.id, %to, "notification.sendMail missing 'template' field, skipping");
        return Ok(None);
      }

      tracing::info!(job_id = %job.id, %to, %template, "dispatching notification.sendMail");

      let result = match template.as_str() {
        "magic-link" | "email-verification" | "password-reset" | "change-email" => {
          // Deployed jobs carry an address, so resolve its account once in the
          // Auth producer; the transport receives only prepared presentation.
          let recipient = self
            .auth_store
            .get_user_by_email(&to)
            .await
            .map_err(|error| JobError::Retryable(error.to_string()))?;
          let mail_template = match template.as_str() {
            "magic-link" if params["isSignup"].as_bool().unwrap_or(false) => {
              myoxus_application::ports::MailTemplate::Welcome
            }
            "magic-link" => myoxus_application::ports::MailTemplate::SignIn,
            "email-verification" => myoxus_application::ports::MailTemplate::VerifyEmail,
            "password-reset" => myoxus_application::ports::MailTemplate::PasswordReset,
            _ => myoxus_application::ports::MailTemplate::ChangeEmail,
          };
          let mut context = serde_json::json!({"url": params["link"].as_str().unwrap_or("")});
          if template == "magic-link" {
            context["otp"] = serde_json::json!(params["otp"].as_str().unwrap_or(""));
          }
          let mail = self
            .state
            .auth()
            .prepare_mail_for_user(recipient.map(|user| user.id), &to, mail_template, context)
            .await
            .map_err(|error| JobError::Retryable(error.to_string()))?;
          self.mail.send_template(mail).await
        }
        "comment-mention" => {
          // Deployed pending mail jobs lack a user ID. Resolve the account now;
          // queued addresses and flags must not bypass its current opt-out.
          let recipient = self
            .auth_store
            .get_user_by_email(&to)
            .await
            .map_err(|error| JobError::Retryable(error.to_string()))?;
          if let Some(recipient) = recipient {
            self
              .notification_service
              .dispatch_notification_email(recipient.id, "comment_mention", params)
              .await;
          }
          return Ok(None);
        }
        "doc-shared" => {
          if let Some(recipient) = self
            .auth_store
            .get_user_by_email(&to)
            .await
            .map_err(|error| JobError::Retryable(error.to_string()))?
          {
            self
              .notification_service
              .dispatch_notification_email(recipient.id, "doc_shared", params)
              .await;
          }
          return Ok(None);
        }
        "workspace-invitation" => {
          // The notification job path owns invitation preferences and live projection.
          tracing::debug!(job_id = %job.id, %to, "workspace-invitation template handled by notification path, skipping sendMail");
          return Ok(None);
        }
        unknown => {
          tracing::warn!(job_id = %job.id, %to, template = %unknown, "notification.sendMail: unknown template, skipping");
          return Ok(None);
        }
      };

      if let Err(e) = result {
        tracing::error!(job_id = %job.id, %to, %template, error = %e, "notification.sendMail delivery failed");
        // Return OK to avoid poisoning the queue — mail delivery failures are best-effort.
      } else {
        tracing::info!(job_id = %job.id, %to, %template, "notification.sendMail delivered successfully");
      }
      return Ok(None);
    }

    let user_id: uuid::Uuid = data["userId"]
      .as_str()
      .ok_or_else(|| JobError::Permanent(format!("notification job '{}' missing userId", job_name)))
      .and_then(|s| {
        s.parse()
          .map_err(|_| JobError::Permanent(format!("invalid userId in notification job: {s}")))
      })?;

    // Infer notification type from job name if not explicitly set.
    let notification_type = data["notificationType"]
      .as_str()
      .map(str::to_string)
      .unwrap_or_else(|| match job_name {
        "notification.sendInvitation" => "invitation".to_string(),
        "notification.sendInvitationAccepted" => "invitation_accepted".to_string(),
        "notification.sendInvitationReviewRequest" => "invitation_review_request".to_string(),
        "notification.sendInvitationReviewApproved" => "invitation_review_approved".to_string(),
        "notification.sendInvitationReviewDeclined" => "invitation_review_declined".to_string(),
        // P100-SRV-F-03/F-05/F-08: access_change-derived jobs.
        "notification.sendInviteAccepted" => "invitation_accepted".to_string(),
        "notification.sendAdminAdded" => "member_added".to_string(),
        _ => "general".to_string(),
      });

    let level = data["level"].as_str().map(str::to_string);
    let idempotency_key = data["idempotencyKey"]
      .as_str()
      .or_else(|| data["inviteId"].as_str())
      .map(str::to_string);
    let payload = data.clone();

    tracing::info!(
      job_id = %job.id,
      job_name,
      %user_id,
      notification_type = %notification_type,
      queue = "notification",
      "processing notification job"
    );

    let notification = self
      .notification_service
      .create_notification(user_id, notification_type, level, idempotency_key, payload)
      .await
      .map_err(|e| {
        tracing::error!(job_id = %job.id, error = %e, "failed to create notification");
        JobError::Retryable(e.to_string())
      })?;

    // P100-SRV-F-04/F-05: Push notification_new event to open WebSocket sessions.
    crate::websocket::publish_user_notification(
      self.notification_adapter.as_deref(),
      user_id,
      "notification_new",
      serde_json::json!({
        "notificationId": notification.id,
        "notificationType": notification.notification_type,
        "payload": notification.payload,
      }),
    )
    .await;
    tracing::debug!(
      job_id = %job.id,
      %user_id,
      notification_id = %notification.id,
      "notification_new pushed to WebSocket fanout"
    );

    Ok(None)
  }
}
