// SPDX-License-Identifier: AGPL-3.0-or-later
//! External calendar, workspace calendar, event tag, and ICS import GraphQL mutation handlers.

use std::collections::HashSet;

use async_graphql::{Context, ErrorExtensions, MaybeUndefined, Result};
use chrono::Utc;
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_application::auth::AuthError;
use myoxus_application::calendar::{
  CalendarEventUpsert, DeleteScope, NativeCreateInput, ReminderInput as NativeSvcReminderInput, UpdateScope,
};
use myoxus_application::permission::{AccessController, WorkspaceResource};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::repositories::{NativeEventReminderInput, NativeEventUpdate};

use crate::graphql::utils::{map_gql_error, require_session};

use super::super::calendar::{
  CalendarAccountObjectType, CalendarEventInput, CalendarEventInstanceType, CalendarEventTagType, CalendarEventType,
  CalendarIcsImportResult, CalendarProtocolTemplateSourceKindGql, CalendarProviderType, CalendarReminderStatusResult,
  CalendarRsvpStatus, ConfigureEventProtocolScheduleInput, ConflictResolution, CreateEventProtocolInput,
  CreateEventProtocolResult, CreateEventTagInput, CreateWorkspaceEventInput, InstanceEditScope, LinkCalDAVAccountInput,
  LinkCalendarAccountInput, NativeEventScope, ProtocolTemplateVariableInput, ScheduleMeetingInput,
  ScheduleMeetingProtocolScheduleInputGql, ScheduleMeetingResult, UpdateCalendarAccountInput,
  UpdateCalendarEventInstanceInput, UpdateCalendarEventInstanceResult, UpdateEventTagInput,
  UpdateWorkspaceCalendarSettingsInput, UpdateWorkspaceCalendarsInput, UpdateWorkspaceEventInput,
  WorkspaceCalendarObjectType, WorkspaceCalendarSettingsType, map_calendar_account_object,
  map_calendar_event_for_workspace, map_calendar_event_from_owner, map_calendar_event_tag,
  map_workspace_calendar_object, map_workspace_calendar_settings, parse_subscription_id,
};
use super::helpers::{
  optional_i32_patch, optional_string_patch, optional_uuid_patch, source_anchor_from_input, source_external_id_input,
};

#[instrument(skip_all)]
pub(super) async fn link_calendar_account(ctx: &Context<'_>, input: LinkCalendarAccountInput) -> Result<String> {
  let (state, snapshot) = require_session(ctx).await?;
  let provider = match input.provider {
    CalendarProviderType::Google => "google",
    CalendarProviderType::CalDav => "caldav",
  };
  let callback = format!(
    "{}/api/oauth/callback",
    state.config.server.origin.trim_end_matches('/')
  );
  let redirect = input.redirect_uri.unwrap_or_else(|| state.config.server.origin.clone());
  let state_token = Uuid::new_v4();
  let url = format!(
    "{}/oauth/{provider}/authorize?state={state_token}&redirect_uri={}&callback={}",
    state.config.server.origin.trim_end_matches('/'),
    urlencoding::encode(&redirect),
    urlencoding::encode(&callback)
  );
  info!(user_id = %snapshot.user.id, provider, "generated calendar oauth link");
  Ok(url)
}

#[instrument(skip_all)]
pub(super) async fn link_caldav_account(
  ctx: &Context<'_>,
  input: LinkCalDAVAccountInput,
) -> Result<CalendarAccountObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;

  let now = Utc::now();
  let account = calendar
    .upsert_account(myoxus_domain::entities::CalendarAccount {
      id: Uuid::new_v4(),
      user_id: snapshot.user.id,
      provider: "caldav".to_string(),
      remote_account_id: input.username.clone(),
      access_token_ciphertext: None,
      refresh_token_ciphertext: None,
      expires_at: None,
      config: serde_json::json!({
          "displayName": input.display_name,
          "status": "connected",
          "providerPresetId": input.provider_preset_id,
      }),
      share_free_busy: false,
      created_at: now,
      updated_at: now,
    })
    .await
    .map_err(map_gql_error)?;
  info!(user_id = %snapshot.user.id, account_id = %account.id, "linked caldav account");
  let subscriptions = calendar
    .list_account_calendars(account.id)
    .await
    .map_err(map_gql_error)?;
  Ok(map_calendar_account_object(account, subscriptions))
}

#[instrument(skip_all)]
pub(super) async fn upsert_calendar_event(ctx: &Context<'_>, input: CalendarEventInput) -> Result<CalendarEventType> {
  if input.ends_at < input.starts_at {
    return Err(map_gql_error(AuthError::InvalidInput(
      "invalid event time range: `endsAt` must be greater than or equal to `startsAt`".to_string(),
    )));
  }
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;

  let participants = input
    .participants
    .into_iter()
    .map(|p| {
      Ok(myoxus_domain::entities::CalendarEventParticipant {
        id: Uuid::new_v4(),
        event_id: Uuid::nil(),
        user_id: p
          .user_id
          .as_deref()
          .map(Uuid::parse_str)
          .transpose()
          .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid participant user id".to_string())))?,
        email: p.email,
        display_name: p.display_name,
        response_status: p.response_status.unwrap_or_else(|| "needsAction".to_string()),
        is_organizer: p.is_organizer.unwrap_or(false),
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
    })
    .collect::<Result<Vec<_>>>()?;
  let reminders = input
    .reminders
    .into_iter()
    .map(|r| myoxus_domain::entities::CalendarReminder {
      id: Uuid::new_v4(),
      event_id: Uuid::nil(),
      channel: r.channel.unwrap_or_else(|| "in_app".to_string()),
      minutes_before: r.minutes_before,
      scheduled_for: r.scheduled_for,
      delivered_at: None,
      created_at: Utc::now(),
      updated_at: Utc::now(),
    })
    .collect::<Vec<_>>();

  let event_id = input
    .id
    .as_deref()
    .map(Uuid::parse_str)
    .transpose()
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?
    .unwrap_or_else(Uuid::new_v4);
  let account_id = Uuid::parse_str(&input.account_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid account id".to_string())))?;
  let owns_account = calendar
    .list_accounts(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .into_iter()
    .any(|account| account.id == account_id);
  if !owns_account {
    warn!(user_id = %snapshot.user.id, account_id = %account_id, "calendar account ownership check failed");
    return Err(map_gql_error(AuthError::InvalidInput(
      "calendar account not found for user".to_string(),
    )));
  }
  let source_external_id = source_external_id_input(input.source_external_id, input.source_doc_id)?;
  let source_doc_id = match source_external_id {
    MaybeUndefined::Value(Some(source_external_id)) => {
      Some(crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &source_external_id).await?)
    }
    MaybeUndefined::Undefined | MaybeUndefined::Null | MaybeUndefined::Value(None) => None,
  };

  let mut participants = participants;
  for p in &mut participants {
    p.event_id = event_id;
  }
  let mut reminders = reminders;
  for r in &mut reminders {
    r.event_id = event_id;
  }

  let event = calendar
    .upsert_authored_event(CalendarEventUpsert {
      id: event_id,
      account_id,
      workspace_id: Some(workspace_uuid),
      remote_event_id: input.remote_event_id,
      starts_at: input.starts_at,
      ends_at: input.ends_at,
      title: input.title,
      source_doc_id,
      payload: serde_json::json!({}),
      participants,
      reminders,
    })
    .await
    .map_err(map_gql_error)?;
  info!(workspace_id = %workspace_uuid, event_id = %event.id, user_id = %snapshot.user.id, "upserted calendar event");
  map_calendar_event_for_workspace(&state, workspace_uuid, event).await
}

#[instrument(skip_all)]
pub(super) async fn delete_calendar_event(ctx: &Context<'_>, event_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let event_uuid =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  // Verify the event exists and the caller owns the account.
  let event = calendar.get_event(event_uuid).await.map_err(map_gql_error)?;
  let Some(event) = event else {
    return Ok(false);
  };
  let owns_account = calendar
    .list_accounts(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .into_iter()
    .any(|acc| Some(acc.id) == event.account_id);
  if !owns_account {
    warn!(user_id = %snapshot.user.id, event_id = %event_uuid, "delete_calendar_event: account ownership check failed");
    return Err(map_gql_error(AuthError::InvalidInput(
      "calendar account not found for user".to_string(),
    )));
  }
  calendar.delete_remote_event(event_uuid).await.map_err(map_gql_error)?;
  info!(event_id = %event_uuid, user_id = %snapshot.user.id, "deleted calendar event");
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn update_calendar_reminder_status(
  ctx: &Context<'_>,
  workspace_id: String,
  reminder_id: String,
  delivered: bool,
) -> Result<CalendarReminderStatusResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let reminder_uuid = Uuid::parse_str(&reminder_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid reminder id".to_string())))?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  calendar
    .mark_reminder_status(reminder_uuid, delivered, Some(Utc::now()))
    .await
    .map_err(map_gql_error)?;
  info!(workspace_id = %workspace_uuid, reminder_id = %reminder_uuid, delivered, user_id = %snapshot.user.id, "updated calendar reminder status");
  Ok(CalendarReminderStatusResult { ok: true })
}

#[instrument(skip_all)]
pub(super) async fn resolve_calendar_conflict(
  ctx: &Context<'_>,
  event_id: String,
  resolution: ConflictResolution,
  base_version: Option<serde_json::Value>,
) -> async_graphql::Result<CalendarEventType> {
  use myoxus_application::calendar::{MergeResult, merge_calendar_events};

  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;

  let event_uuid =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?;

  // Fetch the current local event from DB.
  let local_event = calendar
    .get_event(event_uuid)
    .await
    .map_err(map_gql_error)?
    .ok_or_else(|| map_gql_error(AuthError::NotFound("calendar event not found".to_string())))?;

  match resolution {
    ConflictResolution::KeepLocal => {
      // The local version wins. Return it as-is.
      // (Force-push to remote is handled by the write-through layer.)
      info!(event_id = %event_uuid, user_id = %snapshot.user.id, "conflict resolved: KEEP_LOCAL");
      map_calendar_event_from_owner(&state, snapshot.user.id, local_event).await
    }
    ConflictResolution::KeepRemote => {
      // We don't have a "remote_version" here because F-02 (conflict
      // detection during write) would have stored the remote in the
      // pending-conflict table. For now, return the local event unchanged
      // and log the intent. Full implementation requires F-02 first.
      warn!(
        event_id = %event_uuid,
        user_id = %snapshot.user.id,
        "resolve_calendar_conflict: KEEP_REMOTE requires write-through (F-02); returning local"
      );
      map_calendar_event_from_owner(&state, snapshot.user.id, local_event).await
    }
    ConflictResolution::MergeAuto => {
      // Attempt a three-way merge.  The `base_version` JSON payload must
      // contain the common ancestor version.  `base_version.remote` must
      // provide the remote (theirs) version; without it we cannot merge.
      let (base, remote_event) = if let Some(ref base_json) = base_version {
        // Expect: { "base": { CalendarEvent fields }, "remote": { CalendarEvent fields } }
        let base_ev: Option<myoxus_domain::entities::CalendarEvent> = base_json
          .get("base")
          .and_then(|v| serde_json::from_value(v.clone()).ok());
        let remote_ev: Option<myoxus_domain::entities::CalendarEvent> = base_json
          .get("remote")
          .and_then(|v| serde_json::from_value(v.clone()).ok());
        match (base_ev, remote_ev) {
          (Some(b), Some(r)) => (b, r),
          _ => {
            return Err(map_gql_error(AuthError::InvalidInput(
              "no conflict data available, cannot merge: base_version must contain 'base' and 'remote' fields"
                .to_string(),
            )));
          }
        }
      } else {
        return Err(map_gql_error(AuthError::InvalidInput(
          "no conflict data available, cannot merge: base_version is required for MERGE_AUTO".to_string(),
        )));
      };

      let merge_result = merge_calendar_events(&base, &local_event, &remote_event);
      let merged = match merge_result {
        MergeResult::Merged(m) => *m,
        MergeResult::Conflicts(cs) => {
          let fields: Vec<String> = cs.iter().map(|c| c.field.clone()).collect();
          return Err(map_gql_error(AuthError::InvalidInput(format!(
            "auto-merge conflicts on fields [{}]: provide explicit resolution",
            fields.join(", ")
          ))));
        }
      };

      info!(
        event_id = %event_uuid,
        user_id = %snapshot.user.id,
        "conflict resolved: MERGE_AUTO"
      );
      map_calendar_event_from_owner(&state, snapshot.user.id, merged).await
    }
  }
}

#[instrument(skip_all)]
pub(super) async fn update_calendar_event_instance(
  ctx: &Context<'_>,
  input: UpdateCalendarEventInstanceInput,
) -> Result<UpdateCalendarEventInstanceResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;

  let event_uuid = uuid::Uuid::parse_str(input.event_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?;

  // Ownership check: caller must own the calendar account the event belongs to.
  let event_workspace_id = {
    let event = calendar
      .get_event(event_uuid)
      .await
      .map_err(map_gql_error)?
      .ok_or_else(|| map_gql_error(AuthError::NotFound("calendar event not found".to_string())))?;
    let owns_account = calendar
      .list_accounts(snapshot.user.id)
      .await
      .map_err(map_gql_error)?
      .into_iter()
      .any(|acc| Some(acc.id) == event.account_id);
    if !owns_account {
      warn!(user_id = %snapshot.user.id, event_id = %event_uuid, "update_calendar_event_instance: ownership check failed");
      return Err(map_gql_error(AuthError::ActionForbidden));
    }
    event.workspace_id
  };

  match input.scope {
    InstanceEditScope::ThisOnly => {
      let instance = calendar
        .update_event_instance(event_uuid, input.instance_start, input.changes)
        .await
        .map_err(map_gql_error)?;
      let protocol_external_id = if let Some(workspace_id) = event_workspace_id
        && state
          .permission_service()
          .can(
            &WorkspaceResource {
              user_id: snapshot.user.id,
              workspace_id,
            },
            WorkspaceAction::SettingsRead,
          )
          .await
      {
        calendar
          .resolve_protocol_external_ids(workspace_id, &[(event_uuid, None, Some(instance.instance_start))])
          .await
          .map_err(map_gql_error)?
          .remove(&(event_uuid, Some(instance.instance_start)))
          .map(async_graphql::ID::from)
      } else {
        None
      };
      let result_instance = CalendarEventInstanceType {
        id: async_graphql::ID::from(instance.id.to_string()),
        event_id: async_graphql::ID::from(instance.event_id.to_string()),
        instance_start: instance.instance_start,
        instance_end: instance.instance_end,
        is_override: instance.is_override,
        is_cancelled: instance.is_cancelled,
        title: instance
          .override_payload
          .as_ref()
          .and_then(|p| p.get("title"))
          .and_then(|v| v.as_str())
          .map(ToString::to_string),
        description: instance
          .override_payload
          .as_ref()
          .and_then(|p| p.get("description"))
          .and_then(|v| v.as_str())
          .map(ToString::to_string),
        location: instance
          .override_payload
          .as_ref()
          .and_then(|p| p.get("location"))
          .and_then(|v| v.as_str())
          .map(str::trim)
          .filter(|v| !v.is_empty())
          .map(ToString::to_string),
        protocol_external_id,
      };
      info!(event_id = %event_uuid, "recurring instance updated (THIS_ONLY)");
      Ok(UpdateCalendarEventInstanceResult {
        ok: true,
        instance: Some(result_instance),
      })
    }
    InstanceEditScope::ThisAndFuture => {
      calendar
        .split_recurring_event(event_uuid, input.instance_start, input.changes)
        .await
        .map_err(map_gql_error)?;
      info!(event_id = %event_uuid, "recurring series split (THIS_AND_FUTURE)");
      Ok(UpdateCalendarEventInstanceResult {
        ok: true,
        instance: None,
      })
    }
    InstanceEditScope::All => {
      calendar
        .update_recurring_series(event_uuid, input.changes)
        .await
        .map_err(map_gql_error)?;
      info!(event_id = %event_uuid, "ALL scope: recurring series updated");
      Ok(UpdateCalendarEventInstanceResult {
        ok: true,
        instance: None,
      })
    }
  }
}

#[instrument(skip_all)]
pub(super) async fn delete_calendar_event_instance(
  ctx: &Context<'_>,
  event_id: String,
  instance_start: chrono::DateTime<Utc>,
  scope: InstanceEditScope,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;

  let event_uuid = uuid::Uuid::parse_str(&event_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?;

  // Ownership check: caller must own the calendar account the event belongs to.
  {
    let event = calendar
      .get_event(event_uuid)
      .await
      .map_err(map_gql_error)?
      .ok_or_else(|| map_gql_error(AuthError::NotFound("calendar event not found".to_string())))?;
    let owns_account = calendar
      .list_accounts(snapshot.user.id)
      .await
      .map_err(map_gql_error)?
      .into_iter()
      .any(|acc| Some(acc.id) == event.account_id);
    if !owns_account {
      warn!(user_id = %snapshot.user.id, event_id = %event_uuid, "delete_calendar_event_instance: ownership check failed");
      return Err(map_gql_error(AuthError::ActionForbidden));
    }
  }

  match scope {
    InstanceEditScope::ThisOnly => {
      calendar
        .cancel_event_instance(event_uuid, instance_start)
        .await
        .map_err(map_gql_error)?;
      info!(event_id = %event_uuid, "instance cancelled (EXDATE)");
      Ok(true)
    }
    InstanceEditScope::ThisAndFuture => {
      calendar
        .truncate_recurring_series(event_uuid, instance_start)
        .await
        .map_err(map_gql_error)?;
      info!(event_id = %event_uuid, "series truncated (THIS_AND_FUTURE delete)");
      Ok(true)
    }
    InstanceEditScope::All => {
      calendar
        .delete_recurring_series(event_uuid)
        .await
        .map_err(map_gql_error)?;
      info!(event_id = %event_uuid, "series deleted (ALL)");
      Ok(true)
    }
  }
}

#[instrument(skip_all)]
pub(super) async fn update_calendar_account(
  ctx: &Context<'_>,
  account_id: Option<String>,
  refresh_interval_minutes: Option<i32>,
  input: Option<UpdateCalendarAccountInput>,
) -> Result<Option<CalendarAccountObjectType>> {
  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  let account_id = account_id
    .or_else(|| input.as_ref().map(|value| value.account_id.clone()))
    .ok_or_else(|| map_gql_error(AuthError::InvalidInput("account id is required".to_string())))?;
  let account_id = Uuid::parse_str(&account_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid account id".to_string())))?;
  let mut accounts = calendar.list_accounts(snapshot.user.id).await.map_err(map_gql_error)?;
  let Some(mut account) = accounts.drain(..).find(|value| value.id == account_id) else {
    return Ok(None);
  };
  let refresh_interval_minutes = refresh_interval_minutes
    .or_else(|| {
      input
        .as_ref()
        .and_then(|value| value.config.as_ref())
        .and_then(|config| config.get("refreshIntervalMinutes"))
        .and_then(|value| value.as_i64())
        .map(|value| value as i32)
    })
    .unwrap_or(15)
    .clamp(1, 24 * 60);
  account.expires_at = input.as_ref().and_then(|value| value.expires_at);
  let mut config = account.config.clone();
  if let Some(payload) = input.and_then(|value| value.config) {
    config = payload;
  }
  config["refreshIntervalMinutes"] = serde_json::json!(refresh_interval_minutes);
  account.config = config;
  account.updated_at = Utc::now();
  let updated = calendar.update_account(account).await.map_err(map_gql_error)?;
  let subscriptions = calendar
    .list_account_calendars(updated.id)
    .await
    .map_err(map_gql_error)?;
  Ok(Some(map_calendar_account_object(updated, subscriptions)))
}

/// Toggle anonymized external calendar free/busy sharing for one self-owned
/// calendar account (`LRN-20261212-CALENDAR-ACCOUNT-OWNERSHIP`).
#[instrument(skip_all)]
pub(super) async fn update_calendar_account_free_busy(
  ctx: &Context<'_>,
  account_id: async_graphql::ID,
  share_free_busy: bool,
) -> Result<CalendarAccountObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  let account_uuid = Uuid::parse_str(account_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid account id".to_string())))?;
  let updated = calendar
    .set_account_share_free_busy(account_uuid, snapshot.user.id, share_free_busy)
    .await
    .map_err(map_gql_error)?;
  let subscriptions = calendar
    .list_account_calendars(updated.id)
    .await
    .map_err(map_gql_error)?;
  Ok(map_calendar_account_object(updated, subscriptions))
}

fn parse_native_participant_inputs(
  inputs: Vec<super::super::calendar::NativeParticipantInputGql>,
) -> Result<Vec<myoxus_domain::repositories::NativeParticipantInput>> {
  inputs
    .into_iter()
    .map(|entry| {
      let user_id = entry
        .user_id
        .as_deref()
        .map(str::trim)
        .filter(|value| !value.is_empty())
        .map(Uuid::parse_str)
        .transpose()
        .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid participant userId".to_string())))?;
      Ok(myoxus_domain::repositories::NativeParticipantInput {
        user_id,
        email: entry.email,
        display_name: entry.display_name,
      })
    })
    .collect()
}

#[instrument(skip_all)]
pub(super) async fn update_calendar_event_rsvp(
  ctx: &Context<'_>,
  event_id: String,
  status: CalendarRsvpStatus,
) -> Result<CalendarEventType> {
  let (state, snapshot) = require_session(ctx).await?;
  let event_uuid =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event id".to_string())))?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  // Ownership check: caller must own the calendar account or be a participant.
  {
    let event = calendar
      .get_event(event_uuid)
      .await
      .map_err(map_gql_error)?
      .ok_or_else(|| map_gql_error(AuthError::NotFound("calendar event not found".to_string())))?;
    let owns_account = calendar
      .list_accounts(snapshot.user.id)
      .await
      .map_err(map_gql_error)?
      .into_iter()
      .any(|acc| Some(acc.id) == event.account_id);
    let is_participant = event.participants.iter().any(|p| p.user_id == Some(snapshot.user.id));
    if !owns_account && !is_participant {
      warn!(user_id = %snapshot.user.id, event_id = %event_uuid, "update_calendar_event_rsvp: ownership check failed");
      return Err(map_gql_error(AuthError::ActionForbidden));
    }
  }

  let rsvp_status: myoxus_application::calendar::RsvpStatus = status.into();
  let updated = calendar
    .update_rsvp(event_uuid, snapshot.user.id, rsvp_status)
    .await
    .map_err(map_gql_error)?;
  info!(
    event_id = %event_uuid,
    user_id = %snapshot.user.id,
    "RSVP updated via GraphQL mutation"
  );
  map_calendar_event_from_owner(&state, snapshot.user.id, updated).await
}

#[instrument(skip_all)]
pub(super) async fn update_workspace_calendars(
  ctx: &Context<'_>,
  input: UpdateWorkspaceCalendarsInput,
) -> Result<WorkspaceCalendarObjectType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let calendar_service = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service is not configured".to_string())))?;
  let owned_accounts: HashSet<Uuid> = calendar_service
    .list_accounts(snapshot.user.id)
    .await
    .map_err(map_gql_error)?
    .into_iter()
    .map(|value| value.id)
    .collect();
  let mut saved = Vec::new();
  for item in input.items {
    let Some((account_id, remote_calendar_id)) = parse_subscription_id(&item.subscription_id) else {
      return Err(map_gql_error(AuthError::InvalidInput(
        "invalid subscription id".to_string(),
      )));
    };
    if !owned_accounts.contains(&account_id) {
      warn!(user_id = %snapshot.user.id, workspace_id = %workspace_uuid, account_id = %account_id, "calendar account ownership check failed");
      return Err(map_gql_error(AuthError::InvalidInput(
        "calendar account not found for user".to_string(),
      )));
    }
    let value = calendar_service
      .upsert_workspace_calendar(myoxus_domain::entities::WorkspaceCalendar {
        workspace_id: workspace_uuid,
        account_id,
        remote_calendar_id,
        enabled: true,
        updated_at: Utc::now(),
      })
      .await
      .map_err(map_gql_error)?;
    saved.push(value);
  }
  let primary = saved
    .first()
    .ok_or_else(|| {
      map_gql_error(AuthError::InvalidInput(
        "workspace calendar items must not be empty".to_string(),
      ))
    })?
    .clone();
  Ok(map_workspace_calendar_object(primary, snapshot.user.id))
}

#[instrument(skip_all)]
pub(super) async fn control_workspace_event_recurrence(
  ctx: &Context<'_>,
  workspace_id: String,
  event_id: String,
  expected_revision: i64,
  action: super::super::calendar::CalendarTimingAction,
) -> Result<CalendarEventType> {
  let (state, session) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace ID".into())))?;
  let event_id =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event ID".into())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: session.user.id,
        workspace_id,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  let native = state
    .native_event_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("native Calendar service unavailable".into())))?;
  let event = native
    .control_recurrence(
      event_id,
      workspace_id,
      session.user.id,
      expected_revision,
      action.into(),
    )
    .await
    .map_err(|error| match error {
      myoxus_application::calendar::native::CalendarTimingControlError::Auth(error) => map_gql_error(error),
      myoxus_application::calendar::native::CalendarTimingControlError::Conflict => {
        async_graphql::Error::new("Calendar recurrence changed; reload before retrying").extend_with(|_, extensions| {
          extensions.set("code", "MIX_RECURRENCE_CONFLICT");
        })
      }
    })?;
  map_calendar_event_from_owner(&state, session.user.id, event).await
}

#[instrument(skip_all)]
pub(super) async fn create_workspace_event(
  ctx: &Context<'_>,
  input: CreateWorkspaceEventInput,
) -> Result<CalendarEventType> {
  if input.ends_at < input.starts_at {
    return Err(map_gql_error(AuthError::InvalidInput(
      "endsAt must be >= startsAt".to_string(),
    )));
  }
  let (state, snapshot) = require_session(ctx).await?;
  let native = state
    .native_event_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("native event service not configured".to_string())))?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  let tag_id = input
    .tag_id
    .as_deref()
    .map(Uuid::parse_str)
    .transpose()
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid tag_id".to_string())))?;
  let source_external_id = source_external_id_input(input.source_external_id, input.source_doc_id)?;
  let source_doc_id = match source_external_id {
    MaybeUndefined::Value(Some(source_external_id)) => {
      Some(crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &source_external_id).await?)
    }
    MaybeUndefined::Undefined | MaybeUndefined::Null | MaybeUndefined::Value(None) => None,
  };
  let source_anchor = source_anchor_from_input(
    input.source_block_id,
    input.source_start_offset,
    input.source_end_offset,
    input.source_kind,
  )?;
  if source_anchor.is_some() && source_doc_id.is_none() {
    return Err(map_gql_error(AuthError::InvalidInput(
      "sourceExternalId is required when source anchor fields are provided".to_string(),
    )));
  }
  let reminders = input.reminders.map(|values| {
    values
      .into_iter()
      .map(|r| NativeSvcReminderInput {
        minutes_before: r.minutes_before,
        channel: r.channel.unwrap_or_else(|| "in_app".to_string()),
      })
      .collect()
  });
  let participants = input.participants.map(parse_native_participant_inputs).transpose()?;
  let svc_input = NativeCreateInput {
    id: None,
    imported_recurrence: None,
    recurrence: input
      .recurrence
      .map(super::super::recurrence::parse_calendar_rule)
      .transpose()?,
    title: input.title,
    description_delta: input.description_delta.map(|j| j.0),
    location: input.location,
    starts_at: input.starts_at,
    ends_at: input.ends_at,
    all_day: input.all_day.unwrap_or(false),
    all_members: input.all_members.unwrap_or(false),
    tag_id,
    source_doc_id,
    source_anchor,
    source_relation: input.source_relation.map(Into::into),
    source_occurrence_start: None,
    participants,
    reminders,
  };
  let event = native
    .create(workspace_uuid, snapshot.user.id, svc_input)
    .await
    .map_err(map_gql_error)?;
  map_calendar_event_for_workspace(&state, workspace_uuid, event).await
}

#[instrument(skip_all)]
pub(super) async fn update_workspace_event(
  ctx: &Context<'_>,
  event_id: String,
  workspace_id: String,
  scope: NativeEventScope,
  instance_start: Option<chrono::DateTime<chrono::Utc>>,
  input: UpdateWorkspaceEventInput,
) -> Result<CalendarEventType> {
  let (state, snapshot) = require_session(ctx).await?;
  let native = state
    .native_event_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("native event service not configured".to_string())))?;
  let event_uuid =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event_id".to_string())))?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  let update_scope = match scope {
    NativeEventScope::All => UpdateScope::All,
    NativeEventScope::This => {
      let is = instance_start.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "instance_start is required when scope=This".to_string(),
        ))
      })?;
      UpdateScope::This { instance_start: is }
    }
    NativeEventScope::ThisAndFuture => UpdateScope::ThisAndFuture {
      instance_start: instance_start.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "instanceStart is required for scope=ThisAndFuture".into(),
        ))
      })?,
    },
  };
  let tag_id = optional_uuid_patch(input.tag_id, "tagId")?;
  let source_external_id = source_external_id_input(input.source_external_id, input.source_doc_id)?;
  let source_doc_id = match source_external_id {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(source_doc_id)) => Some(Some(
      crate::graphql::utils::resolve_doc_id(&state, workspace_uuid, &source_doc_id).await?,
    )),
  };
  let source_block_id = optional_string_patch(input.source_block_id);
  let source_start_offset = optional_i32_patch(input.source_start_offset);
  let source_end_offset = optional_i32_patch(input.source_end_offset);
  let source_kind = optional_string_patch(input.source_kind);
  let has_source_anchor_fields =
    source_block_id.is_some() || source_start_offset.is_some() || source_end_offset.is_some() || source_kind.is_some();
  let source_anchor = if has_source_anchor_fields {
    let anchor = source_anchor_from_input(
      source_block_id.flatten(),
      source_start_offset.flatten(),
      source_end_offset.flatten(),
      source_kind.flatten(),
    )?
    .unwrap_or_default();
    Some(Some(anchor))
  } else if source_doc_id == Some(None) {
    Some(None)
  } else {
    None
  };
  let reminders = match input.reminders {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(Vec::new()),
    MaybeUndefined::Value(Some(reminders)) => Some(
      reminders
        .into_iter()
        .map(|reminder| NativeEventReminderInput {
          minutes_before: reminder.minutes_before,
          channel: reminder.channel.unwrap_or_else(|| "in_app".to_string()),
        })
        .collect(),
    ),
  };
  let location = match input.location {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(None),
    MaybeUndefined::Value(Some(value)) => Some(Some(value)),
  };
  let participants = match input.participants {
    MaybeUndefined::Undefined => None,
    MaybeUndefined::Null | MaybeUndefined::Value(None) => Some(Vec::new()),
    MaybeUndefined::Value(Some(entries)) => Some(parse_native_participant_inputs(entries)?),
  };
  let repo_update = NativeEventUpdate {
    recurrence: match input.recurrence {
      MaybeUndefined::Undefined => None,
      MaybeUndefined::Null => Some(None),
      MaybeUndefined::Value(rule) => Some(Some(myoxus_domain::scheduling::calendar::ConfirmedCalendarRecurrence {
        rule: super::super::recurrence::parse_calendar_rule(rule)?,
        actor_id: snapshot.user.id,
      })),
    },
    title: input.title.map(Some),
    description_delta: match input.description_delta {
      MaybeUndefined::Undefined => None,
      MaybeUndefined::Null => Some(None),
      MaybeUndefined::Value(value) => Some(Some(value.0)),
    },
    location,
    starts_at: input.starts_at,
    ends_at: input.ends_at,
    all_day: input.all_day,
    all_members: input.all_members,
    tag_id,
    source_doc_id,
    source_anchor,
    source_relation: input.source_relation.map(Into::into),
    actor_id: Some(snapshot.user.id),
    participants,
    reminders,
  };
  let event = native
    .update(event_uuid, workspace_uuid, snapshot.user.id, update_scope, repo_update)
    .await
    .map_err(map_gql_error)?;
  map_calendar_event_for_workspace(&state, workspace_uuid, event).await
}

#[instrument(skip_all)]
pub(super) async fn delete_workspace_event(
  ctx: &Context<'_>,
  event_id: String,
  workspace_id: String,
  scope: NativeEventScope,
  instance_start: Option<chrono::DateTime<chrono::Utc>>,
) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let native = state
    .native_event_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("native event service not configured".to_string())))?;
  let event_uuid =
    Uuid::parse_str(&event_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid event_id".to_string())))?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  let delete_scope = match scope {
    NativeEventScope::All => DeleteScope::All,
    NativeEventScope::This => {
      let is = instance_start.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "instance_start is required when scope=This".to_string(),
        ))
      })?;
      DeleteScope::This { instance_start: is }
    }
    NativeEventScope::ThisAndFuture => DeleteScope::ThisAndFuture {
      instance_start: instance_start.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "instanceStart is required for scope=ThisAndFuture".into(),
        ))
      })?,
    },
  };
  native
    .delete(event_uuid, workspace_uuid, snapshot.user.id, delete_scope)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn create_event_tag(ctx: &Context<'_>, input: CreateEventTagInput) -> Result<CalendarEventTagType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service not configured".to_string())))?;
  let tag = calendar
    .insert_event_tag(workspace_uuid, &input.name, &input.color)
    .await
    .map_err(map_gql_error)?;
  Ok(map_calendar_event_tag(tag))
}

#[instrument(skip_all)]
pub(super) async fn update_event_tag(
  ctx: &Context<'_>,
  tag_id: String,
  input: UpdateEventTagInput,
) -> Result<CalendarEventTagType> {
  let (state, snapshot) = require_session(ctx).await?;
  let tag_uuid =
    Uuid::parse_str(&tag_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid tag_id".to_string())))?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service not configured".to_string())))?;
  let tag = calendar
    .update_event_tag(tag_uuid, workspace_uuid, input.name.as_deref(), input.color.as_deref())
    .await
    .map_err(map_gql_error)?;
  Ok(map_calendar_event_tag(tag))
}

#[instrument(skip_all)]
pub(super) async fn delete_event_tag(ctx: &Context<'_>, tag_id: String, workspace_id: String) -> Result<bool> {
  let (state, snapshot) = require_session(ctx).await?;
  let tag_uuid =
    Uuid::parse_str(&tag_id).map_err(|_| map_gql_error(AuthError::InvalidInput("invalid tag_id".to_string())))?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service not configured".to_string())))?;
  calendar
    .delete_event_tag(tag_uuid, workspace_uuid)
    .await
    .map_err(map_gql_error)?;
  Ok(true)
}

#[instrument(skip_all)]
pub(super) async fn update_workspace_calendar_settings(
  ctx: &Context<'_>,
  input: UpdateWorkspaceCalendarSettingsInput,
) -> Result<WorkspaceCalendarSettingsType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&input.workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let writeback_sub_id = input
    .writeback_subscription_id
    .as_deref()
    .map(Uuid::parse_str)
    .transpose()
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid writeback_subscription_id".to_string())))?;
  let calendar = state
    .calendar()
    .ok_or_else(|| map_gql_error(AuthError::Storage("calendar service not configured".to_string())))?;
  let settings = calendar
    .upsert_workspace_calendar_settings(workspace_uuid, writeback_sub_id, input.default_reminder_offset_minutes)
    .await
    .map_err(map_gql_error)?;
  Ok(map_workspace_calendar_settings(settings))
}

#[instrument(skip_all)]
pub(super) async fn import_workspace_calendar_ics(
  ctx: &Context<'_>,
  workspace_id: String,
  ics_body: String,
) -> Result<CalendarIcsImportResult> {
  const MAX_ICS_BYTES: usize = 5 * 1024 * 1024;
  if ics_body.len() > MAX_ICS_BYTES {
    return Err(map_gql_error(AuthError::InvalidInput(format!(
      "ics_body exceeds maximum allowed size ({MAX_ICS_BYTES} bytes)"
    ))));
  }
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_uuid = Uuid::parse_str(&workspace_id)
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspace_id".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id: workspace_uuid,
      },
      WorkspaceAction::SettingsUpdate,
    )
    .await
    .map_err(map_gql_error)?;
  let native = state
    .native_event_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("native event service not configured".to_string())))?;

  let parsed = myoxus_infrastructure::caldav::parse_ical_events(&ics_body);
  let mut imported_count = 0i32;
  let mut skipped_count = 0i32;
  let mut errors: Vec<String> = Vec::new();

  let mut inputs = Vec::new();
  for vevent in parsed {
    if vevent.ends_at <= vevent.starts_at {
      skipped_count += 1;
      errors.push(format!("UID {}: ends_at <= starts_at, skipped", vevent.uid));
      continue;
    }
    let create_input = NativeCreateInput {
      id: None,
      imported_recurrence: Some(myoxus_domain::scheduling::calendar::ImportedCalendarSource {
        uid: vevent.uid.clone(),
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
    };
    inputs.push(create_input);
  }
  for (uid, result) in native
    .import_sources(workspace_uuid, snapshot.user.id, inputs)
    .await
    .map_err(map_gql_error)?
  {
    match result {
      Ok(_) => imported_count += 1,
      Err(e) => {
        skipped_count += 1;
        errors.push(format!("UID {uid}: {e}"));
      }
    }
  }

  info!(
    workspace_id = %workspace_uuid,
    user_id = %snapshot.user.id,
    imported_count,
    skipped_count,
    "imported ICS calendar"
  );
  Ok(CalendarIcsImportResult {
    imported_count,
    skipped_count,
    errors,
  })
}

async fn resolve_protocol_template_source(
  state: &crate::state::ApiState,
  actor_id: Uuid,
  workspace_id: Uuid,
  kind: CalendarProtocolTemplateSourceKindGql,
  revision_id: Option<async_graphql::ID>,
  doc_external_id: Option<async_graphql::ID>,
) -> Result<myoxus_domain::entities::CalendarProtocolTemplateSource> {
  // Enforce workspace write + template catalog visibility BEFORE resolving any
  // document key so non-members or External users cannot probe document existence
  // across workspaces (`LRN-20261026-CATALOG-ACCESS`).
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: actor_id,
        workspace_id,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  state
    .permission_service()
    .assert_template_catalog_read(actor_id, workspace_id)
    .await
    .map_err(map_gql_error)?;

  match kind {
    CalendarProtocolTemplateSourceKindGql::RegistryRevision => {
      if doc_external_id.is_some() {
        return Err(map_gql_error(AuthError::InvalidInput(
          "templateDocExternalId must be omitted for REGISTRY_REVISION".to_string(),
        )));
      }
      let rev_str = revision_id.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "templateRevisionId is required for REGISTRY_REVISION".to_string(),
        ))
      })?;
      let revision_id = Uuid::parse_str(rev_str.as_str())
        .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid templateRevisionId".to_string())))?;
      Ok(myoxus_domain::entities::CalendarProtocolTemplateSource::RegistryRevision { revision_id })
    }
    CalendarProtocolTemplateSourceKindGql::WorkspaceDoc => {
      if revision_id.is_some() {
        return Err(map_gql_error(AuthError::InvalidInput(
          "templateRevisionId must be omitted for WORKSPACE_DOC".to_string(),
        )));
      }
      let ext_id = doc_external_id.ok_or_else(|| {
        map_gql_error(AuthError::InvalidInput(
          "templateDocExternalId is required for WORKSPACE_DOC".to_string(),
        ))
      })?;
      let doc_id = crate::graphql::utils::resolve_doc_id(state, workspace_id, ext_id.as_str()).await?;
      Ok(myoxus_domain::entities::CalendarProtocolTemplateSource::WorkspaceDoc { doc_id })
    }
  }
}

fn map_extra_inputs(
  items: Option<Vec<ProtocolTemplateVariableInput>>,
) -> Result<std::collections::BTreeMap<String, String>> {
  let mut out = std::collections::BTreeMap::new();
  if let Some(items) = items {
    if items.len() > 100 {
      return Err(map_gql_error(AuthError::InvalidInput(
        "at most 100 extra template variables allowed".to_string(),
      )));
    }
    for item in items {
      out.insert(item.key, item.value);
    }
  }
  Ok(out)
}

async fn map_protocol_schedule_input(
  state: &crate::state::ApiState,
  actor_id: Uuid,
  workspace_id: Uuid,
  input: ScheduleMeetingProtocolScheduleInputGql,
) -> Result<myoxus_application::calendar::ScheduleMeetingProtocolScheduleInput> {
  let template_source = resolve_protocol_template_source(
    state,
    actor_id,
    workspace_id,
    input.template_source_kind,
    input.template_revision_id,
    input.template_doc_external_id,
  )
  .await?;
  Ok(myoxus_application::calendar::ScheduleMeetingProtocolScheduleInput {
    lead_minutes: input.lead_minutes,
    template_source,
    folder_id: input.folder_id,
    new_folder_name: input.new_folder_name,
    locale: input.locale,
    title_pattern: input.title_pattern,
  })
}

#[instrument(skip_all)]
pub(super) async fn schedule_meeting(ctx: &Context<'_>, input: ScheduleMeetingInput) -> Result<ScheduleMeetingResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(input.workspace_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  let scheduling = state
    .meeting_scheduling_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("meeting scheduling service unavailable".to_string())))?;

  let tag_id = input
    .tag_id
    .as_ref()
    .map(|id| Uuid::parse_str(id.as_str()))
    .transpose()
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid tagId".to_string())))?;
  let recurrence = input
    .recurrence
    .map(super::super::recurrence::parse_calendar_rule)
    .transpose()?;
  let participants = input.participants.map(parse_native_participant_inputs).transpose()?;
  let reminders = input.reminders.map(|list| {
    list
      .into_iter()
      .map(|r| NativeSvcReminderInput {
        minutes_before: r.minutes_before,
        channel: r.channel.unwrap_or_else(|| "in_app".to_string()),
      })
      .collect()
  });

  let protocol = match input.protocol {
    Some(proto) => Some(myoxus_application::calendar::ScheduleMeetingProtocolInput {
      template_source: resolve_protocol_template_source(
        &state,
        snapshot.user.id,
        workspace_id,
        proto.template_source_kind,
        proto.template_revision_id,
        proto.template_doc_external_id,
      )
      .await?,
      title_override: proto.title_override,
      folder_id: proto.folder_id,
      new_folder_name: proto.new_folder_name,
      locale: proto.locale,
      extra_inputs: map_extra_inputs(proto.extra_inputs)?,
      shared_series_protocol: proto.shared_series_protocol.unwrap_or(false),
    }),
    None => None,
  };
  let protocol_schedule = match input.protocol_schedule {
    Some(sched) => Some(map_protocol_schedule_input(&state, snapshot.user.id, workspace_id, sched).await?),
    None => None,
  };

  let result = scheduling
    .schedule_meeting(
      snapshot.user.id,
      workspace_id,
      myoxus_application::calendar::ScheduleMeetingCommand {
        idempotency_key: input.idempotency_key,
        title: input.title,
        starts_at: input.starts_at,
        ends_at: input.ends_at,
        all_day: input.all_day.unwrap_or(false),
        location: input.location,
        tag_id,
        description_delta: input.description_delta.map(|j| j.0),
        all_members: input.all_members.unwrap_or(false),
        participants,
        recurrence,
        reminders,
        protocol,
        protocol_schedule,
      },
    )
    .await
    .map_err(map_gql_error)?;

  let event_gql = map_calendar_event_for_workspace(&state, workspace_id, result.event).await?;
  Ok(ScheduleMeetingResult {
    event: event_gql,
    protocol_external_id: result.protocol_external_id.map(async_graphql::ID),
    folder_id: result.folder_id,
  })
}

#[instrument(skip_all)]
pub(super) async fn create_event_protocol(
  ctx: &Context<'_>,
  input: CreateEventProtocolInput,
) -> Result<CreateEventProtocolResult> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(input.workspace_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
  let event_id = Uuid::parse_str(input.event_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid eventId".to_string())))?;
  let scheduling = state
    .meeting_scheduling_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("meeting scheduling service unavailable".to_string())))?;

  let template_source = resolve_protocol_template_source(
    &state,
    snapshot.user.id,
    workspace_id,
    input.template_source_kind,
    input.template_revision_id,
    input.template_doc_external_id,
  )
  .await?;

  let result = scheduling
    .create_event_protocol(
      snapshot.user.id,
      workspace_id,
      myoxus_application::calendar::CreateEventProtocolCommand {
        event_id,
        occurrence_start: input.occurrence_start,
        template_source,
        title_override: input.title_override,
        folder_id: input.folder_id,
        new_folder_name: input.new_folder_name,
        locale: input.locale,
        extra_inputs: map_extra_inputs(input.extra_inputs)?,
      },
    )
    .await
    .map_err(map_gql_error)?;

  let event_gql = map_calendar_event_for_workspace(&state, workspace_id, result.event).await?;
  Ok(CreateEventProtocolResult {
    event: event_gql,
    protocol_external_id: async_graphql::ID(result.protocol_external_id),
    folder_id: result.folder_id,
  })
}

#[instrument(skip_all)]
pub(super) async fn configure_event_protocol_schedule(
  ctx: &Context<'_>,
  input: ConfigureEventProtocolScheduleInput,
) -> Result<CalendarEventType> {
  let (state, snapshot) = require_session(ctx).await?;
  let workspace_id = Uuid::parse_str(input.workspace_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid workspaceId".to_string())))?;
  let event_id = Uuid::parse_str(input.event_id.as_str())
    .map_err(|_| map_gql_error(AuthError::InvalidInput("invalid eventId".to_string())))?;
  state
    .permission_service()
    .assert(
      &WorkspaceResource {
        user_id: snapshot.user.id,
        workspace_id,
      },
      WorkspaceAction::CreateDoc,
    )
    .await
    .map_err(map_gql_error)?;
  let scheduling = state
    .meeting_scheduling_service()
    .ok_or_else(|| map_gql_error(AuthError::Storage("meeting scheduling service unavailable".to_string())))?;

  let schedule = match input.schedule {
    Some(sched) => Some(map_protocol_schedule_input(&state, snapshot.user.id, workspace_id, sched).await?),
    None => None,
  };

  let event = scheduling
    .configure_event_protocol_schedule(
      snapshot.user.id,
      workspace_id,
      myoxus_application::calendar::ConfigureEventProtocolScheduleCommand { event_id, schedule },
    )
    .await
    .map_err(map_gql_error)?;

  map_calendar_event_for_workspace(&state, workspace_id, event).await
}
