// SPDX-License-Identifier: AGPL-3.0-or-later
//! Concrete [`McpPhase6CalendarAutomationServices`] adapter backed by [`ApiState`].
//!
//! Bridges infrastructure-backed Calendar ICS export/import (`myoxus-infrastructure::caldav`),
//! metadata-only calendar account projection, and Workspace Automation lookup /
//! pre-replay manager ACL verification into `myoxus-mcp` without introducing
//! SQLx or infrastructure dependencies into `myoxus-mcp`.

use std::sync::Arc;

use async_trait::async_trait;
use chrono::{DateTime, Duration, Utc};
use myoxus_application::auth::AuthError;
use myoxus_application::calendar::NativeCreateInput;
use myoxus_application::mcp::phase6_calendar_automation::{
  CalendarAccountMetadata, CalendarIcsExportOutput, CalendarIcsImportOutput, MAX_CALENDAR_ICS_IMPORT_BYTES,
  MAX_CALENDAR_ICS_IMPORT_EVENTS, McpPhase6CalAutoError, McpPhase6CalAutoResult, McpPhase6CalendarAutomationServices,
  WorkspaceAutomationDetailOutput, project_calendar_account_metadata, redact_automation_detail,
};
use myoxus_application::permission::{AccessController, WorkspaceResource};
use myoxus_domain::entities::{CalendarEvent, WorkspaceRole};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::repositories::{PageRequest, RepositoryError, WorkspaceAutomationRepository};
use myoxus_domain::scheduling::calendar::ImportedCalendarSource;
use myoxus_domain::workspace_automation::WorkspaceAutomation;
use myoxus_infrastructure::workspace_automation::PgWorkspaceAutomationRepository;
use tracing::{debug, info, instrument};
use uuid::Uuid;

use crate::state::ApiState;

const MAX_ICS_EXPORT_WINDOW_DAYS: i64 = 366;

/// `ApiState`-backed implementation of [`McpPhase6CalendarAutomationServices`].
#[derive(Clone)]
pub(crate) struct ApiMcpPhase6CalendarAutomationServices {
  state: ApiState,
}

impl ApiMcpPhase6CalendarAutomationServices {
  pub(crate) fn new(state: ApiState) -> Self {
    Self { state }
  }

  async fn assert_workspace_action(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    action: WorkspaceAction,
    forbidden_message: &'static str,
  ) -> McpPhase6CalAutoResult<()> {
    self
      .state
      .permission_service()
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        action,
      )
      .await
      .map_err(|err| match err {
        AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
          McpPhase6CalAutoError::Forbidden(forbidden_message.to_string())
        }
        other => map_auth_err(other),
      })
  }

  async fn assert_workspace_manager(&self, actor_id: Uuid, workspace_id: Uuid) -> McpPhase6CalAutoResult<()> {
    let role = self
      .state
      .permission_service()
      .get_effective_workspace_role(actor_id, workspace_id)
      .await
      .map_err(|err| match err {
        AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
          McpPhase6CalAutoError::Forbidden(
            "MIX_AUTOMATION_FORBIDDEN: workspace automation mutation requires workspace manager permissions"
              .to_string(),
          )
        }
        other => map_auth_err(other),
      })?
      .unwrap_or(WorkspaceRole::External);

    if role >= WorkspaceRole::Manager {
      Ok(())
    } else {
      Err(McpPhase6CalAutoError::Forbidden(
        "MIX_AUTOMATION_FORBIDDEN: workspace automation mutation requires workspace manager permissions".to_string(),
      ))
    }
  }

  async fn load_automation(
    &self,
    actor_id: Uuid,
    workspace_id: Option<Uuid>,
    automation_id: Uuid,
  ) -> McpPhase6CalAutoResult<Option<WorkspaceAutomation>> {
    if let Some(pool) = self.state.metrics_pool() {
      let repo = PgWorkspaceAutomationRepository::new(pool);
      return repo.get_automation(automation_id).await.map_err(map_repo_err);
    }

    // Fallback for reduced in-memory runtimes without a direct PgPool when
    // workspace_id is supplied.
    let Some(ws_id) = workspace_id else {
      return Err(McpPhase6CalAutoError::Unavailable(
        "Workspace Automation repository is not configured".to_string(),
      ));
    };
    let service = self.state.workspace_automation_service().ok_or_else(|| {
      McpPhase6CalAutoError::Unavailable("Workspace Automation capability is unavailable".to_string())
    })?;
    let mut offset = 0i64;
    const PAGE_SIZE: i64 = 200;
    loop {
      let page = service
        .list_automations(
          actor_id,
          ws_id,
          PageRequest {
            limit: PAGE_SIZE,
            offset,
          },
        )
        .await
        .map_err(|err| match err.code {
          myoxus_application::workspace_automation::ERR_AUTOMATION_FORBIDDEN => {
            McpPhase6CalAutoError::Forbidden(format!("{}: {}", err.code, err.message))
          }
          myoxus_application::workspace_automation::ERR_AUTOMATION_NOT_FOUND => {
            McpPhase6CalAutoError::NotFound(format!("{}: {}", err.code, err.message))
          }
          _ => McpPhase6CalAutoError::Unavailable(format!("{}: {}", err.code, err.message)),
        })?;
      let page_len = page.len() as i64;
      if let Some(found) = page.into_iter().find(|item| item.id == automation_id) {
        return Ok(Some(found));
      }
      if page_len < PAGE_SIZE {
        return Ok(None);
      }
      offset = offset.saturating_add(PAGE_SIZE);
      if offset >= 10_000 {
        return Ok(None);
      }
    }
  }
}

/// Construct the authoritative [`McpPhase6CalendarAutomationServices`] adapter
/// for `McpToolState`.
pub(crate) fn build_phase6_calendar_automation_services(
  state: &ApiState,
) -> Arc<dyn McpPhase6CalendarAutomationServices> {
  Arc::new(ApiMcpPhase6CalendarAutomationServices::new(state.clone()))
}

fn map_auth_err(err: AuthError) -> McpPhase6CalAutoError {
  match err {
    AuthError::ActionForbidden | AuthError::AuthenticationRequired | AuthError::SignUpForbidden => {
      McpPhase6CalAutoError::Forbidden("CALENDAR_PERMISSION_DENIED: permission denied".to_string())
    }
    AuthError::NotFound(what) => McpPhase6CalAutoError::NotFound(format!("{what} not found")),
    AuthError::InvalidInput(msg) if msg.starts_with("RESULT_TOO_LARGE:") => McpPhase6CalAutoError::TooLarge(msg),
    AuthError::InvalidInput(msg) => McpPhase6CalAutoError::InvalidInput(msg),
    AuthError::Storage(msg) if msg.contains("result budget exceeded") => McpPhase6CalAutoError::TooLarge(msg),
    other => McpPhase6CalAutoError::Internal(other.to_string()),
  }
}

fn map_repo_err(err: RepositoryError) -> McpPhase6CalAutoError {
  match err {
    RepositoryError::NotFound(what) => McpPhase6CalAutoError::NotFound(format!("{what} not found")),
    RepositoryError::Conflict(msg) => McpPhase6CalAutoError::Conflict(msg.to_string()),
    RepositoryError::Validation(msg) => McpPhase6CalAutoError::InvalidInput(msg),
    RepositoryError::Storage(msg) => McpPhase6CalAutoError::Internal(msg),
  }
}

#[async_trait]
impl McpPhase6CalendarAutomationServices for ApiMcpPhase6CalendarAutomationServices {
  #[instrument(skip_all, fields(workspace_id = %workspace_id))]
  async fn calendar_ics_export(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    from: DateTime<Utc>,
    to: DateTime<Utc>,
  ) -> McpPhase6CalAutoResult<CalendarIcsExportOutput> {
    if to <= from {
      return Err(McpPhase6CalAutoError::InvalidInput(
        "calendar ICS export `to` timestamp must be strictly after `from`".to_string(),
      ));
    }
    if to - from > Duration::days(MAX_ICS_EXPORT_WINDOW_DAYS) {
      return Err(McpPhase6CalAutoError::InvalidInput(format!(
        "calendar ICS export window must not exceed {MAX_ICS_EXPORT_WINDOW_DAYS} days"
      )));
    }
    self
      .assert_workspace_action(
        actor_id,
        workspace_id,
        WorkspaceAction::SettingsRead,
        "CALENDAR_PERMISSION_DENIED: SettingsRead permission required for ICS export",
      )
      .await?;

    let calendar = self.state.calendar().ok_or_else(|| {
      McpPhase6CalAutoError::Unavailable(
        "MIX_MCP_CALENDAR_SERVICE_UNAVAILABLE: calendar services are not configured".to_string(),
      )
    })?;
    let events = calendar
      .workspace_event_sources(workspace_id, from, to)
      .await
      .map_err(map_auth_err)?;
    let refs: Vec<&CalendarEvent> = events.iter().collect();
    let ics = myoxus_infrastructure::caldav::events_to_vcalendar(&refs);
    let byte_size = ics.len();
    debug!(
      workspace_id = %workspace_id,
      user_id = %actor_id,
      event_count = events.len(),
      byte_size,
      "MCP exported workspace calendar as ICS"
    );
    Ok(CalendarIcsExportOutput {
      workspace_id,
      from,
      to,
      event_count: events.len(),
      byte_size,
      ics,
    })
  }

  #[instrument(skip_all, fields(workspace_id = %workspace_id))]
  async fn calendar_ics_import(
    &self,
    actor_id: Uuid,
    workspace_id: Uuid,
    ics_body: &str,
  ) -> McpPhase6CalAutoResult<CalendarIcsImportOutput> {
    if ics_body.trim().is_empty() {
      return Err(McpPhase6CalAutoError::InvalidInput(
        "ics_body must not be empty".to_string(),
      ));
    }
    if ics_body.len() > MAX_CALENDAR_ICS_IMPORT_BYTES {
      return Err(McpPhase6CalAutoError::TooLarge(format!(
        "ics_body exceeds maximum allowed size ({MAX_CALENDAR_ICS_IMPORT_BYTES} bytes)"
      )));
    }
    self
      .assert_workspace_action(
        actor_id,
        workspace_id,
        WorkspaceAction::SettingsUpdate,
        "CALENDAR_PERMISSION_DENIED: SettingsUpdate permission required for ICS import",
      )
      .await?;

    let native = self.state.native_event_service().ok_or_else(|| {
      McpPhase6CalAutoError::Unavailable(
        "MIX_MCP_CALENDAR_SERVICE_UNAVAILABLE: native calendar event service is not configured".to_string(),
      )
    })?;

    let parsed = myoxus_infrastructure::caldav::parse_ical_events(ics_body);
    if parsed.len() > MAX_CALENDAR_ICS_IMPORT_EVENTS {
      return Err(McpPhase6CalAutoError::TooLarge(format!(
        "ics_body contains {} VEVENT entries; maximum per import is {MAX_CALENDAR_ICS_IMPORT_EVENTS}",
        parsed.len()
      )));
    }

    let mut imported_count = 0usize;
    let mut skipped_count = 0usize;
    let mut imported_event_ids = Vec::new();
    let mut errors = Vec::new();
    let mut inputs = Vec::with_capacity(parsed.len());

    for vevent in parsed {
      if vevent.ends_at <= vevent.starts_at {
        skipped_count += 1;
        errors.push(format!("UID {}: ends_at <= starts_at, skipped", vevent.uid));
        continue;
      }
      inputs.push(NativeCreateInput {
        id: None,
        imported_recurrence: Some(ImportedCalendarSource {
          uid: vevent.uid,
          rrule: vevent.rrule,
          original_timezone: vevent.original_timezone,
          recurrence_id: vevent.recurrence_id,
          lines: vevent.recurrence_source,
          status: vevent.status,
        }),
        recurrence: None,
        title: vevent.summary,
        description_delta: None,
        location: None,
        starts_at: vevent.starts_at,
        ends_at: vevent.ends_at,
        all_day: vevent.all_day,
        all_members: false,
        tag_id: None,
        source_doc_id: None,
        source_anchor: None,
        source_relation: None,
        source_occurrence_start: None,
        participants: None,
        reminders: Some(vec![]),
      });
    }

    for (uid, result) in native
      .import_sources(workspace_id, actor_id, inputs)
      .await
      .map_err(map_auth_err)?
    {
      match result {
        Ok(event) => {
          imported_count += 1;
          imported_event_ids.push(event.id);
        }
        Err(err) => {
          skipped_count += 1;
          errors.push(format!("UID {uid}: {err}"));
        }
      }
    }

    info!(
      workspace_id = %workspace_id,
      user_id = %actor_id,
      imported_count,
      skipped_count,
      "MCP imported ICS calendar"
    );
    Ok(CalendarIcsImportOutput {
      workspace_id,
      imported_count,
      skipped_count,
      imported_event_ids,
      errors,
    })
  }

  #[instrument(skip_all)]
  async fn calendar_accounts_list(&self, actor_id: Uuid) -> McpPhase6CalAutoResult<Vec<CalendarAccountMetadata>> {
    let calendar = self.state.calendar().ok_or_else(|| {
      McpPhase6CalAutoError::Unavailable(
        "MIX_MCP_CALENDAR_SERVICE_UNAVAILABLE: calendar services are not configured".to_string(),
      )
    })?;
    let accounts = calendar.list_accounts(actor_id).await.map_err(map_auth_err)?;
    let mut projected = Vec::with_capacity(accounts.len());
    for account in accounts {
      let subscriptions = calendar
        .list_account_calendars(account.id)
        .await
        .map_err(map_auth_err)?;
      projected.push(project_calendar_account_metadata(account, subscriptions));
    }
    Ok(projected)
  }

  #[instrument(skip_all, fields(automation_id = %automation_id))]
  async fn automation_get(
    &self,
    actor_id: Uuid,
    workspace_id: Option<Uuid>,
    automation_id: Uuid,
  ) -> McpPhase6CalAutoResult<WorkspaceAutomationDetailOutput> {
    if self.state.workspace_automation_service().is_none() {
      return Err(McpPhase6CalAutoError::Unavailable(
        "Workspace Automation capability is unavailable".to_string(),
      ));
    }
    if let Some(expected_workspace_id) = workspace_id {
      self
        .assert_workspace_action(
          actor_id,
          expected_workspace_id,
          WorkspaceAction::Read,
          "MIX_AUTOMATION_FORBIDDEN: Workspace Automation read is forbidden",
        )
        .await?;
    }

    let automation = self
      .load_automation(actor_id, workspace_id, automation_id)
      .await?
      .ok_or_else(|| McpPhase6CalAutoError::NotFound("MIX_AUTOMATION_NOT_FOUND: Automation not found".to_string()))?;

    if let Some(expected_workspace_id) = workspace_id
      && automation.workspace_id != expected_workspace_id
    {
      return Err(McpPhase6CalAutoError::NotFound(
        "MIX_AUTOMATION_NOT_FOUND: Automation not found".to_string(),
      ));
    }

    if workspace_id.is_none() {
      self
        .assert_workspace_action(
          actor_id,
          automation.workspace_id,
          WorkspaceAction::Read,
          "MIX_AUTOMATION_FORBIDDEN: Workspace Automation read is forbidden",
        )
        .await?;
    }

    Ok(redact_automation_detail(automation))
  }

  #[instrument(skip_all, fields(automation_id = %automation_id))]
  async fn automation_authorize_manage(
    &self,
    actor_id: Uuid,
    workspace_id: Option<Uuid>,
    automation_id: Uuid,
  ) -> McpPhase6CalAutoResult<Uuid> {
    if self.state.workspace_automation_service().is_none() {
      return Err(McpPhase6CalAutoError::Unavailable(
        "Workspace Automation capability is unavailable".to_string(),
      ));
    }
    if let Some(expected_workspace_id) = workspace_id {
      self.assert_workspace_manager(actor_id, expected_workspace_id).await?;
    }

    let automation = self
      .load_automation(actor_id, workspace_id, automation_id)
      .await?
      .ok_or_else(|| McpPhase6CalAutoError::NotFound("MIX_AUTOMATION_NOT_FOUND: Automation not found".to_string()))?;

    if let Some(expected_workspace_id) = workspace_id
      && automation.workspace_id != expected_workspace_id
    {
      return Err(McpPhase6CalAutoError::NotFound(
        "MIX_AUTOMATION_NOT_FOUND: Automation not found".to_string(),
      ));
    }

    if workspace_id.is_none() {
      self.assert_workspace_manager(actor_id, automation.workspace_id).await?;
    }

    if automation.personal_config.is_some() {
      return Err(McpPhase6CalAutoError::Forbidden(
        "MIX_AUTOMATION_FORBIDDEN: personal configuration requires its owner's revisioned command".to_string(),
      ));
    }

    Ok(automation.workspace_id)
  }
}
