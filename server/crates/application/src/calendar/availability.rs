// SPDX-License-Identifier: AGPL-3.0-or-later
//! Standalone per-member calendar availability & deterministic meeting-slot
//! suggestion service (MSA10-03).
//!
//! Designed to be reusable across GraphQL scheduling queries, future desktop
//! assistants, and MCP without coupling to HTTP/GraphQL transport or mutating
//! calendar caches.

use std::collections::HashSet;
use std::sync::Arc;

use chrono::{DateTime, Datelike, Duration, LocalResult, NaiveDate, NaiveTime, TimeZone, Utc, Weekday};
use tracing::instrument;
use uuid::Uuid;

use myoxus_domain::ids::{CalendarEventId, UserId, WorkspaceId};
use myoxus_domain::repositories::{
  AvailabilityBusyBlock, AvailabilityBusySource, AvailabilityMember, CalendarRepository, RepositoryError,
};
use myoxus_domain::timezone::IanaZone;

use crate::auth::{AuthError, AuthResult};

/// Hard ceiling for availability range queries (inclusive).
pub const MAX_AVAILABILITY_WINDOW_DAYS: i64 = 31;
/// Hard ceiling for slot-suggestion scanning from `from` (inclusive).
pub const MAX_SLOT_SCAN_DAYS: i64 = 14;
/// Maximum per-row members returned in one availability scan.
pub const MAX_AVAILABILITY_MEMBERS: usize = 50;
/// Minimum meeting duration for slot suggestions (minutes).
pub const MIN_DURATION_MINUTES: i32 = 5;
/// Maximum meeting duration for slot suggestions (minutes).
pub const MAX_DURATION_MINUTES: i32 = 480;
/// Default working-hours start (`08:00` local time, minutes since midnight).
pub const DEFAULT_WORKING_HOURS_START_MINUTE: i32 = 8 * 60;
/// Default working-hours end (`18:00` local time, minutes since midnight).
pub const DEFAULT_WORKING_HOURS_END_MINUTE: i32 = 18 * 60;
/// Default number of returned slot suggestions.
pub const DEFAULT_MAX_SUGGESTIONS: usize = 5;
/// Hard cap on returned slot suggestions.
pub const MAX_SUGGESTIONS: usize = 10;
/// Alignment step for candidate slot start boundaries (minutes).
const SLOT_STEP_MINUTES: i32 = 15;

/// Parameters for a combined per-member availability & slot-suggestion query.
#[derive(Debug, Clone)]
pub struct SchedulingAvailabilityRequest {
  pub workspace_id: WorkspaceId,
  pub user_ids: Vec<UserId>,
  pub all_members: bool,
  pub from: DateTime<Utc>,
  pub to: DateTime<Utc>,
  pub exclude_event_id: Option<CalendarEventId>,
  /// When set (`5..=480`), compute deterministic slot suggestions in the same pass.
  pub duration_minutes: Option<i32>,
  /// Pinned IANA timezone for working-hours boundaries (defaults to `UTC`).
  pub timezone: Option<String>,
  /// Local minutes since midnight for working-hours start (default `480` = `08:00`).
  pub working_hours_start_minute: Option<i32>,
  /// Local minutes since midnight for working-hours end (default `1080` = `18:00`).
  pub working_hours_end_minute: Option<i32>,
  /// Whether Saturday and Sunday are eligible for suggested slots.
  pub include_weekends: bool,
  /// Maximum suggestions to return (`1..=10`, default `5`).
  pub max_suggestions: Option<i32>,
}

/// One suggested meeting window derived from the scanned per-member busy blocks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SuggestedMeetingSlot {
  pub start: DateTime<Utc>,
  pub end: DateTime<Utc>,
  pub available_count: u32,
  pub total_count: u32,
  pub conflicting_user_ids: Vec<UserId>,
}

/// Combined availability breakdown + deterministic slot suggestions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SchedulingAvailabilityResult {
  pub members: Vec<AvailabilityMember>,
  pub truncated_members_count: u32,
  pub suggested_slots: Vec<SuggestedMeetingSlot>,
}

/// Standalone application service computing privacy-hardened per-member
/// availability and deterministic conflict-free slot suggestions.
#[derive(Clone)]
pub struct CalendarAvailabilityService {
  repo: Arc<dyn CalendarRepository>,
}

impl CalendarAvailabilityService {
  pub fn new(repo: Arc<dyn CalendarRepository>) -> Self {
    Self { repo }
  }

  /// Compute per-member availability across current workspace events, other
  /// active Myoxus workspaces (anonymized), and opted-in external calendars
  /// (anonymized), optionally returning deterministic slot suggestions from the
  /// same consistent scan.
  #[instrument(skip(self, request), fields(workspace_id = %request.workspace_id, all_members = request.all_members))]
  pub async fn query(&self, request: SchedulingAvailabilityRequest) -> AuthResult<SchedulingAvailabilityResult> {
    if request.to <= request.from {
      return Err(AuthError::InvalidInput(
        "availability window `to` must be greater than `from`".to_string(),
      ));
    }
    if request.to - request.from > Duration::days(MAX_AVAILABILITY_WINDOW_DAYS) {
      return Err(AuthError::InvalidInput(format!(
        "availability window must not exceed {MAX_AVAILABILITY_WINDOW_DAYS} days"
      )));
    }

    let mut deduped_users = Vec::with_capacity(request.user_ids.len());
    let mut seen = HashSet::with_capacity(request.user_ids.len());
    for uid in request.user_ids {
      if seen.insert(uid) {
        deduped_users.push(uid);
      }
    }
    if !request.all_members && deduped_users.len() > MAX_AVAILABILITY_MEMBERS {
      return Err(AuthError::InvalidInput(format!(
        "availability query supports at most {MAX_AVAILABILITY_MEMBERS} members"
      )));
    }

    let suggestion_params = if let Some(duration) = request.duration_minutes {
      if !(MIN_DURATION_MINUTES..=MAX_DURATION_MINUTES).contains(&duration) {
        return Err(AuthError::InvalidInput(format!(
          "duration_minutes must be between {MIN_DURATION_MINUTES} and {MAX_DURATION_MINUTES}"
        )));
      }
      let zone = match request.timezone.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        Some(name) => name
          .parse::<IanaZone>()
          .map_err(|_| AuthError::InvalidInput(format!("invalid IANA timezone '{name}'")))?,
        None => IanaZone::UTC,
      };
      let work_start = request
        .working_hours_start_minute
        .unwrap_or(DEFAULT_WORKING_HOURS_START_MINUTE);
      let work_end = request
        .working_hours_end_minute
        .unwrap_or(DEFAULT_WORKING_HOURS_END_MINUTE);
      if !(0..1440).contains(&work_start) || !(1..=1440).contains(&work_end) || work_start >= work_end {
        return Err(AuthError::InvalidInput(
          "working hours must satisfy 0 <= start < end <= 1440".to_string(),
        ));
      }
      if work_end - work_start < duration {
        return Err(AuthError::InvalidInput(
          "working hours window must be at least duration_minutes wide".to_string(),
        ));
      }
      let max_suggestions = match request.max_suggestions {
        Some(value) if (1..=(MAX_SUGGESTIONS as i32)).contains(&value) => value as usize,
        Some(_) => {
          return Err(AuthError::InvalidInput(format!(
            "max_suggestions must be between 1 and {MAX_SUGGESTIONS}"
          )));
        }
        None => DEFAULT_MAX_SUGGESTIONS,
      };
      Some((duration, zone, work_start, work_end, max_suggestions))
    } else {
      None
    };

    let mut snapshot = self
      .repo
      .load_scheduling_availability(
        request.workspace_id,
        &deduped_users,
        request.all_members,
        request.from,
        request.to,
        request.exclude_event_id,
        MAX_AVAILABILITY_MEMBERS,
      )
      .await
      .map_err(|error| match error {
        RepositoryError::Validation(msg) if msg == "participant_not_member" => AuthError::ActionForbidden,
        RepositoryError::Validation(msg) => AuthError::InvalidInput(msg),
        other => AuthError::Storage(other.to_string()),
      })?;

    // Defense-in-depth privacy barrier: non-current-workspace blocks must never
    // carry titles or event IDs regardless of storage adapter behavior.
    for member in &mut snapshot.members {
      for block in &mut member.busy_blocks {
        enforce_privacy_boundary(block);
      }
    }

    let suggested_slots = match suggestion_params {
      Some((duration, zone, work_start, work_end, max_suggestions)) => suggest_slots(
        &snapshot.members,
        request.from,
        request.to,
        duration,
        zone,
        work_start,
        work_end,
        request.include_weekends,
        max_suggestions,
      ),
      None => Vec::new(),
    };

    Ok(SchedulingAvailabilityResult {
      members: snapshot.members,
      truncated_members_count: snapshot.truncated_members_count,
      suggested_slots,
    })
  }
}

fn enforce_privacy_boundary(block: &mut AvailabilityBusyBlock) {
  if block.source_kind != AvailabilityBusySource::WorkspaceEvent {
    block.title = None;
    block.event_id = None;
  }
}

/// Resolve `(date, minute_of_day)` in `zone` to a concrete UTC instant, handling
/// `minute_of_day == 1440` (next midnight) and DST gaps/ambiguities cleanly.
/// When `prefer_latest` is true, ambiguous fall-back wall times pick the second
/// fold so working-hour end bounds include the full repeated hour.
fn resolve_local_minute(
  zone: IanaZone,
  date: NaiveDate,
  minute_of_day: i32,
  prefer_latest: bool,
) -> Option<DateTime<Utc>> {
  let (target_date, target_minute) = if minute_of_day == 1440 {
    (date.succ_opt()?, 0u32)
  } else {
    (date, u32::try_from(minute_of_day).ok()?)
  };
  let time = NaiveTime::from_hms_opt(target_minute / 60, target_minute % 60, 0)?;
  let naive = target_date.and_time(time);
  let pick_latest = prefer_latest && minute_of_day < 1440;
  match zone.from_local_datetime(&naive) {
    LocalResult::Single(dt) => Some(dt.with_timezone(&Utc)),
    LocalResult::Ambiguous(earlier, latest) => Some((if pick_latest { latest } else { earlier }).with_timezone(&Utc)),
    LocalResult::None => zone.gap_end(naive).map(|dt| dt.with_timezone(&Utc)),
  }
}

/// Deterministically scan 15-minute aligned slots within working hours over
/// `[from, min(to, from + 14d)]`, prioritizing conflict-free slots and falling
/// back to best partial-availability windows when fewer than `max_suggestions`
/// conflict-free slots exist.
#[allow(clippy::too_many_arguments)]
pub fn suggest_slots(
  members: &[AvailabilityMember],
  from: DateTime<Utc>,
  to: DateTime<Utc>,
  duration_minutes: i32,
  zone: IanaZone,
  work_start_minute: i32,
  work_end_minute: i32,
  include_weekends: bool,
  max_suggestions: usize,
) -> Vec<SuggestedMeetingSlot> {
  if max_suggestions == 0 || duration_minutes <= 0 {
    return Vec::new();
  }
  let scan_to = from
    .checked_add_signed(Duration::days(MAX_SLOT_SCAN_DAYS))
    .map_or(to, |cap| to.min(cap));
  let duration = Duration::minutes(i64::from(duration_minutes));
  let step = Duration::minutes(i64::from(SLOT_STEP_MINUTES));
  if scan_to - from < duration {
    return Vec::new();
  }

  let total_count = members.len() as u32;
  let start_date = from.with_timezone(&zone).date_naive();
  let end_date = scan_to.with_timezone(&zone).date_naive();
  let first_aligned_minute = ((work_start_minute + SLOT_STEP_MINUTES - 1) / SLOT_STEP_MINUTES) * SLOT_STEP_MINUTES;

  let mut conflict_free: Vec<SuggestedMeetingSlot> = Vec::new();
  let mut partial: Vec<SuggestedMeetingSlot> = Vec::new();
  let mut seen_starts: HashSet<DateTime<Utc>> = HashSet::new();

  let mut day = start_date;
  while day <= end_date {
    let is_weekend = matches!(day.weekday(), Weekday::Sat | Weekday::Sun);
    if include_weekends || !is_weekend {
      if let (Some(day_start_utc), Some(day_end_utc), Some(first_slot_utc)) = (
        resolve_local_minute(zone, day, work_start_minute, false),
        resolve_local_minute(zone, day, work_end_minute, true),
        resolve_local_minute(zone, day, first_aligned_minute, false),
      ) && day_end_utc > day_start_utc
      {
        // Step monotonically in UTC by 15 minutes across the resolved working
        // window so DST spring-forward gaps and fall-back repeated hours are
        // covered in exact chronological order without truncating the second fold.
        let mut slot_start = first_slot_utc.max(day_start_utc);
        while let Some(slot_end) = slot_start.checked_add_signed(duration) {
          if slot_end > day_end_utc || slot_start >= scan_to {
            break;
          }
          if slot_start >= from && slot_end <= scan_to && seen_starts.insert(slot_start) {
            let mut conflicting_user_ids: Vec<Uuid> = Vec::new();
            for member in members {
              let busy = member
                .busy_blocks
                .iter()
                .any(|block| block.start < slot_end && block.end > slot_start);
              if busy {
                conflicting_user_ids.push(member.user_id);
              }
            }
            let available_count = total_count.saturating_sub(conflicting_user_ids.len() as u32);
            let candidate = SuggestedMeetingSlot {
              start: slot_start,
              end: slot_end,
              available_count,
              total_count,
              conflicting_user_ids,
            };
            if candidate.conflicting_user_ids.is_empty() {
              conflict_free.push(candidate);
            } else if candidate.available_count > 0 {
              partial.push(candidate);
            }
          }
          let Some(next_start) = slot_start.checked_add_signed(step) else {
            break;
          };
          slot_start = next_start;
        }
      }
    }
    let Some(next) = day.succ_opt() else {
      break;
    };
    day = next;
  }

  let mut selected: Vec<SuggestedMeetingSlot> = Vec::with_capacity(max_suggestions);
  for slot in conflict_free {
    if selected.len() >= max_suggestions {
      break;
    }
    if !overlaps_any(&selected, slot.start, slot.end) {
      selected.push(slot);
    }
  }

  if selected.len() < max_suggestions && !partial.is_empty() {
    partial.sort_by_key(|slot| (slot.conflicting_user_ids.len(), slot.start));
    for slot in partial {
      if selected.len() >= max_suggestions {
        break;
      }
      if !overlaps_any(&selected, slot.start, slot.end) {
        selected.push(slot);
      }
    }
  }

  selected
}

fn overlaps_any(selected: &[SuggestedMeetingSlot], start: DateTime<Utc>, end: DateTime<Utc>) -> bool {
  selected.iter().any(|slot| slot.start < end && slot.end > start)
}

#[cfg(test)]
mod tests {
  use super::*;
  use async_trait::async_trait;
  use myoxus_domain::entities::{
    CalendarAccount, CalendarDeleteSnapshot, CalendarEvent, CalendarEventInstance, CalendarEventParticipant,
    CalendarEventTag, CalendarPendingWrite, CalendarReminder, CalendarReminderContext, CalendarSubscription,
    WebhookChannelInfo, WorkspaceCalendar, WorkspaceCalendarSettings,
  };
  use myoxus_domain::ids::CalendarSubscriptionId;
  use myoxus_domain::repositories::{
    AvailabilityCoverage, AvailabilitySnapshot, CalendarPendingWriteGuard, NativeEventInput, NativeEventUpdate,
    RepoResult,
  };

  struct StubAvailabilityRepo {
    result: Result<AvailabilitySnapshot, RepositoryError>,
  }

  #[async_trait]
  impl CalendarRepository for StubAvailabilityRepo {
    async fn load_scheduling_availability(
      &self,
      _workspace_id: WorkspaceId,
      _user_ids: &[UserId],
      _all_members: bool,
      _from: DateTime<Utc>,
      _to: DateTime<Utc>,
      _exclude_event_id: Option<CalendarEventId>,
      _max_members: usize,
    ) -> RepoResult<AvailabilitySnapshot> {
      self.result.clone()
    }

    async fn acquire_mail_delivery_guard(
      &self,
      _: Uuid,
    ) -> RepoResult<Box<dyn myoxus_domain::repositories::CalendarMailDeliveryGuard>> {
      unimplemented!()
    }
    async fn upsert_calendar_account(&self, _: &CalendarAccount) -> RepoResult<CalendarAccount> {
      unimplemented!()
    }
    async fn update_calendar_account(&self, _: &CalendarAccount) -> RepoResult<CalendarAccount> {
      unimplemented!()
    }
    async fn delete_calendar_account(&self, _: Uuid, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn list_user_calendar_accounts(&self, _: Uuid) -> RepoResult<Vec<CalendarAccount>> {
      unimplemented!()
    }
    async fn upsert_calendar_subscription(&self, _: &CalendarSubscription) -> RepoResult<CalendarSubscription> {
      unimplemented!()
    }
    async fn list_account_calendar_subscriptions(&self, _: Uuid) -> RepoResult<Vec<CalendarSubscription>> {
      unimplemented!()
    }
    async fn upsert_workspace_calendar(&self, _: &WorkspaceCalendar) -> RepoResult<WorkspaceCalendar> {
      unimplemented!()
    }
    async fn list_workspace_calendars(&self, _: Uuid) -> RepoResult<Vec<WorkspaceCalendar>> {
      unimplemented!()
    }
    async fn upsert_calendar_event(&self, _: &CalendarEvent) -> RepoResult<CalendarEvent> {
      unimplemented!()
    }
    async fn replace_calendar_event_participants(&self, _: Uuid, _: &[CalendarEventParticipant]) -> RepoResult<()> {
      unimplemented!()
    }
    async fn update_participant_response_status(
      &self,
      _: Uuid,
      _: &str,
    ) -> RepoResult<Option<CalendarEventParticipant>> {
      unimplemented!()
    }
    async fn replace_calendar_event_reminders(&self, _: Uuid, _: &[CalendarReminder]) -> RepoResult<()> {
      unimplemented!()
    }
    async fn mark_calendar_reminder_status(&self, _: Uuid, _: bool, _: DateTime<Utc>) -> RepoResult<()> {
      unimplemented!()
    }
    async fn acquire_reminder_delivery_guard(
      &self,
      _: Uuid,
    ) -> RepoResult<Box<dyn myoxus_domain::repositories::CalendarReminderDeliveryGuard>> {
      unimplemented!()
    }
    async fn list_workspace_events(
      &self,
      _: Uuid,
      _: DateTime<Utc>,
      _: DateTime<Utc>,
    ) -> RepoResult<Vec<CalendarEvent>> {
      unimplemented!()
    }
    async fn list_caldav_accounts(&self) -> RepoResult<Vec<CalendarAccount>> {
      unimplemented!()
    }
    async fn list_google_accounts(&self) -> RepoResult<Vec<CalendarAccount>> {
      unimplemented!()
    }
    async fn get_calendar_account_by_id(&self, _: Uuid) -> RepoResult<Option<CalendarAccount>> {
      unimplemented!()
    }
    async fn get_calendar_subscription_by_id(&self, _: Uuid) -> RepoResult<Option<CalendarSubscription>> {
      unimplemented!()
    }
    async fn find_subscription_by_channel_id(&self, _: &str) -> RepoResult<Option<CalendarSubscription>> {
      unimplemented!()
    }
    async fn touch_calendar_subscription(&self, _: CalendarSubscriptionId) -> RepoResult<()> {
      unimplemented!()
    }
    async fn list_subscriptions_expiring_within(&self, _: i64) -> RepoResult<Vec<CalendarSubscription>> {
      unimplemented!()
    }
    async fn update_subscription_webhook_channel(&self, _: Uuid, _: Option<&WebhookChannelInfo>) -> RepoResult<()> {
      unimplemented!()
    }
    async fn get_calendar_reminder_context(&self, _: Uuid) -> RepoResult<Option<CalendarReminderContext>> {
      unimplemented!()
    }
    async fn upsert_event_instance(&self, _: &CalendarEventInstance) -> RepoResult<CalendarEventInstance> {
      unimplemented!()
    }
    async fn list_event_instances(
      &self,
      _: Uuid,
      _: DateTime<Utc>,
      _: DateTime<Utc>,
    ) -> RepoResult<Vec<CalendarEventInstance>> {
      unimplemented!()
    }
    async fn list_instances_by_time_range(
      &self,
      _: Uuid,
      _: DateTime<Utc>,
      _: DateTime<Utc>,
    ) -> RepoResult<Vec<CalendarEventInstance>> {
      unimplemented!()
    }
    async fn cancel_event_instance(&self, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn delete_event_instances_by_event(&self, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn get_calendar_event(&self, _: Uuid) -> RepoResult<Option<CalendarEvent>> {
      unimplemented!()
    }
    async fn delete_calendar_event(&self, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn find_instance_by_event_and_start(
      &self,
      _: Uuid,
      _: DateTime<Utc>,
    ) -> RepoResult<Option<CalendarEventInstance>> {
      unimplemented!()
    }
    async fn update_event_etag(&self, _: Uuid, _: &str, _: &str) -> RepoResult<()> {
      unimplemented!()
    }
    async fn enqueue_pending_write(
      &self,
      _: Uuid,
      _: &str,
      _: Option<serde_json::Value>,
    ) -> RepoResult<CalendarPendingWrite> {
      unimplemented!()
    }
    async fn detach_delete_intent_and_delete_event(
      &self,
      _: Uuid,
      _: &CalendarDeleteSnapshot,
    ) -> RepoResult<CalendarPendingWrite> {
      unimplemented!()
    }
    async fn acquire_pending_write_guard(&self, _: Uuid) -> RepoResult<Box<dyn CalendarPendingWriteGuard>> {
      unimplemented!()
    }
    async fn get_pending_write(&self, _: Uuid) -> RepoResult<Option<CalendarPendingWrite>> {
      unimplemented!()
    }
    async fn list_due_pending_writes(&self, _: DateTime<Utc>, _: i64) -> RepoResult<Vec<CalendarPendingWrite>> {
      unimplemented!()
    }
    async fn update_pending_write_retry(&self, _: Uuid, _: i32, _: Option<DateTime<Utc>>, _: &str) -> RepoResult<()> {
      unimplemented!()
    }
    async fn delete_pending_write(&self, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn insert_native_event(&self, _: &NativeEventInput) -> RepoResult<CalendarEvent> {
      unimplemented!()
    }
    async fn update_native_event(&self, _: Uuid, _: &NativeEventUpdate) -> RepoResult<Option<CalendarEvent>> {
      unimplemented!()
    }
    async fn upsert_workspace_calendar_settings(
      &self,
      _: &WorkspaceCalendarSettings,
    ) -> RepoResult<WorkspaceCalendarSettings> {
      unimplemented!()
    }
    async fn get_workspace_calendar_settings(&self, _: Uuid) -> RepoResult<Option<WorkspaceCalendarSettings>> {
      unimplemented!()
    }
    async fn insert_calendar_event_tag(&self, _: &CalendarEventTag) -> RepoResult<CalendarEventTag> {
      unimplemented!()
    }
    async fn update_calendar_event_tag(
      &self,
      _: Uuid,
      _: Uuid,
      _: &str,
      _: &str,
    ) -> RepoResult<Option<CalendarEventTag>> {
      unimplemented!()
    }
    async fn delete_calendar_event_tag(&self, _: Uuid, _: Uuid) -> RepoResult<()> {
      unimplemented!()
    }
    async fn list_calendar_event_tags(&self, _: Uuid) -> RepoResult<Vec<CalendarEventTag>> {
      unimplemented!()
    }
    async fn add_event_exdate(&self, _: Uuid, _: DateTime<Utc>) -> RepoResult<()> {
      unimplemented!()
    }
  }

  fn dt(s: &str) -> DateTime<Utc> {
    s.parse().expect("valid RFC3339 timestamp")
  }

  #[tokio::test]
  async fn rejects_invalid_bounds_and_maps_non_member_to_forbidden() {
    let svc = CalendarAvailabilityService::new(Arc::new(StubAvailabilityRepo {
      result: Err(RepositoryError::Validation("participant_not_member".into())),
    }));
    let base = SchedulingAvailabilityRequest {
      workspace_id: Uuid::new_v4(),
      user_ids: vec![Uuid::new_v4()],
      all_members: false,
      from: dt("2026-05-04T08:00:00Z"),
      to: dt("2026-05-04T18:00:00Z"),
      exclude_event_id: None,
      duration_minutes: Some(30),
      timezone: Some("Europe/Berlin".into()),
      working_hours_start_minute: None,
      working_hours_end_minute: None,
      include_weekends: false,
      max_suggestions: Some(5),
    };

    // Inverted window
    let mut inverted = base.clone();
    inverted.to = inverted.from;
    assert!(matches!(svc.query(inverted).await, Err(AuthError::InvalidInput(_))));

    // > 31 days
    let mut too_long = base.clone();
    too_long.to = too_long.from + Duration::days(32);
    assert!(matches!(svc.query(too_long).await, Err(AuthError::InvalidInput(_))));

    // > 50 members
    let mut too_many = base.clone();
    too_many.user_ids = (0..51).map(|_| Uuid::new_v4()).collect();
    assert!(matches!(svc.query(too_many).await, Err(AuthError::InvalidInput(_))));

    // Bad duration
    let mut bad_dur = base.clone();
    bad_dur.duration_minutes = Some(4);
    assert!(matches!(svc.query(bad_dur).await, Err(AuthError::InvalidInput(_))));

    // Bad timezone
    let mut bad_tz = base.clone();
    bad_tz.timezone = Some("Mars/Olympus".into());
    assert!(matches!(svc.query(bad_tz).await, Err(AuthError::InvalidInput(_))));

    // Non-member fails closed with ActionForbidden
    assert!(matches!(svc.query(base).await, Err(AuthError::ActionForbidden)));
  }

  #[tokio::test]
  async fn scrubs_non_workspace_block_metadata_and_suggests_conflict_free_then_partial_slots() {
    let alice = Uuid::new_v4();
    let bob = Uuid::new_v4();
    let ws_evt = Uuid::new_v4();
    let leaked_evt = Uuid::new_v4();

    let snapshot = AvailabilitySnapshot {
      members: vec![
        AvailabilityMember {
          user_id: alice,
          name: Some("Alice".into()),
          email: "alice@example.test".into(),
          avatar_url: None,
          coverage: AvailabilityCoverage::MyoxusAndExternal,
          busy_blocks: vec![
            AvailabilityBusyBlock {
              start: dt("2026-05-04T08:00:00Z"),
              end: dt("2026-05-04T09:30:00Z"),
              source_kind: AvailabilityBusySource::WorkspaceEvent,
              tentative: false,
              title: Some("Sprint Review".into()),
              event_id: Some(ws_evt),
            },
            AvailabilityBusyBlock {
              start: dt("2026-05-04T11:00:00Z"),
              end: dt("2026-05-04T18:00:00Z"),
              source_kind: AvailabilityBusySource::ExternalCalendar,
              tentative: false,
              title: Some("SHOULD BE SCRUBBED".into()),
              event_id: Some(leaked_evt),
            },
          ],
        },
        AvailabilityMember {
          user_id: bob,
          name: Some("Bob".into()),
          email: "bob@example.test".into(),
          avatar_url: None,
          coverage: AvailabilityCoverage::MyoxusOnlyExternalPrivate,
          busy_blocks: vec![AvailabilityBusyBlock {
            start: dt("2026-05-04T08:00:00Z"),
            end: dt("2026-05-04T10:15:00Z"),
            source_kind: AvailabilityBusySource::OtherWorkspace,
            tentative: true,
            title: Some("SECRET WORKSPACE".into()),
            event_id: Some(leaked_evt),
          }],
        },
      ],
      truncated_members_count: 0,
    };

    let svc = CalendarAvailabilityService::new(Arc::new(StubAvailabilityRepo { result: Ok(snapshot) }));
    let res = svc
      .query(SchedulingAvailabilityRequest {
        workspace_id: Uuid::new_v4(),
        user_ids: vec![alice, bob],
        all_members: false,
        from: dt("2026-05-04T08:00:00Z"), // Monday
        to: dt("2026-05-04T18:00:00Z"),
        exclude_event_id: None,
        duration_minutes: Some(45),
        timezone: Some("UTC".into()),
        working_hours_start_minute: Some(8 * 60),
        working_hours_end_minute: Some(18 * 60),
        include_weekends: false,
        max_suggestions: Some(3),
      })
      .await
      .expect("availability query succeeds");

    // Verify privacy scrub
    assert_eq!(res.members[0].busy_blocks[0].title.as_deref(), Some("Sprint Review"));
    assert_eq!(res.members[0].busy_blocks[0].event_id, Some(ws_evt));
    assert_eq!(res.members[0].busy_blocks[1].title, None);
    assert_eq!(res.members[0].busy_blocks[1].event_id, None);
    assert_eq!(res.members[1].busy_blocks[0].title, None);
    assert_eq!(res.members[1].busy_blocks[0].event_id, None);

    // Only conflict-free 45m slot is 10:15..11:00; remaining 2 slots are partial fallbacks (1/2 available).
    assert_eq!(res.suggested_slots.len(), 3);
    assert_eq!(res.suggested_slots[0].start, dt("2026-05-04T10:15:00Z"));
    assert_eq!(res.suggested_slots[0].end, dt("2026-05-04T11:00:00Z"));
    assert_eq!(res.suggested_slots[0].available_count, 2);
    assert_eq!(res.suggested_slots[0].total_count, 2);
    assert!(res.suggested_slots[0].conflicting_user_ids.is_empty());

    assert_eq!(res.suggested_slots[1].available_count, 1);
    assert_eq!(res.suggested_slots[1].conflicting_user_ids.len(), 1);
    assert_eq!(res.suggested_slots[2].available_count, 1);
  }

  #[test]
  fn skips_weekends_by_default_and_respects_iana_timezone() {
    let members = vec![AvailabilityMember {
      user_id: Uuid::new_v4(),
      name: Some("Clara".into()),
      email: "clara@example.test".into(),
      avatar_url: None,
      coverage: AvailabilityCoverage::MyoxusOnlyNoExternal,
      busy_blocks: vec![],
    }];
    let zone: IanaZone = "Europe/Berlin".parse().unwrap(); // CEST (+02:00) on 2026-05-02..04
    let slots = suggest_slots(
      &members,
      dt("2026-05-02T00:00:00Z"), // Saturday
      dt("2026-05-05T00:00:00Z"), // Tuesday
      60,
      zone,
      8 * 60,
      18 * 60,
      false,
      2,
    );
    // First slot must be Monday 2026-05-04 08:00 Europe/Berlin = 06:00 UTC.
    assert_eq!(slots.len(), 2);
    assert_eq!(slots[0].start, dt("2026-05-04T06:00:00Z"));
    assert_eq!(slots[0].end, dt("2026-05-04T07:00:00Z"));
    assert_eq!(slots[1].start, dt("2026-05-04T07:00:00Z"));

    // With include_weekends = true, Saturday 08:00 Europe/Berlin = 06:00 UTC is first.
    let weekend_slots = suggest_slots(
      &members,
      dt("2026-05-02T00:00:00Z"),
      dt("2026-05-05T00:00:00Z"),
      60,
      zone,
      8 * 60,
      18 * 60,
      true,
      1,
    );
    assert_eq!(weekend_slots[0].start, dt("2026-05-02T06:00:00Z"));
  }

  #[test]
  fn handles_dst_fall_back_spring_forward_and_midnight_end_bound() {
    let uid = Uuid::new_v4();
    let zone: IanaZone = "Europe/Berlin".parse().unwrap();

    // Fall-back day: 2026-10-25 (02:00 occurs at 00:00Z CEST and again at 01:00Z CET).
    // Block 01:00..02:00 CEST (23:00Z..00:00Z) and 02:00..03:00 CEST fold (00:00Z..01:00Z).
    // The second fold (02:00..03:00 CET = 01:00Z..02:00Z) must be discovered!
    let members = vec![AvailabilityMember {
      user_id: uid,
      name: Some("DST User".into()),
      email: "dst@example.test".into(),
      avatar_url: None,
      coverage: AvailabilityCoverage::MyoxusOnlyNoExternal,
      busy_blocks: vec![AvailabilityBusyBlock {
        start: dt("2026-10-24T23:00:00Z"),
        end: dt("2026-10-25T01:00:00Z"),
        source_kind: AvailabilityBusySource::WorkspaceEvent,
        tentative: false,
        title: Some("Cutover".into()),
        event_id: Some(Uuid::new_v4()),
      }],
    }];
    let fallback_slots = suggest_slots(
      &members,
      dt("2026-10-24T23:00:00Z"),
      dt("2026-10-25T03:00:00Z"),
      60,
      zone,
      1 * 60, // 01:00
      3 * 60, // 03:00 CET = 02:00Z
      true,
      3,
    );
    assert_eq!(fallback_slots.len(), 1);
    assert_eq!(fallback_slots[0].start, dt("2026-10-25T01:00:00Z"));
    assert_eq!(fallback_slots[0].end, dt("2026-10-25T02:00:00Z"));

    // Spring-forward day: 2026-03-29 (02:00 jumps to 03:00; 01:00..04:00 is only 2 real hours: 00:00Z..02:00Z)
    let free_member = vec![AvailabilityMember {
      user_id: uid,
      name: Some("DST User".into()),
      email: "dst@example.test".into(),
      avatar_url: None,
      coverage: AvailabilityCoverage::MyoxusOnlyNoExternal,
      busy_blocks: vec![],
    }];
    let spring_slots = suggest_slots(
      &free_member,
      dt("2026-03-29T00:00:00Z"),
      dt("2026-03-29T03:00:00Z"),
      60,
      zone,
      1 * 60,
      4 * 60,
      true,
      5,
    );
    assert_eq!(spring_slots.len(), 2);
    assert_eq!(spring_slots[0].start, dt("2026-03-29T00:00:00Z"));
    assert_eq!(spring_slots[1].start, dt("2026-03-29T01:00:00Z"));

    // Midnight end bound (`work_end == 1440`, 23:00..24:00 UTC)
    let midnight_slots = suggest_slots(
      &free_member,
      dt("2026-05-04T23:00:00Z"),
      dt("2026-05-05T00:00:00Z"),
      60,
      IanaZone::UTC,
      23 * 60,
      1440,
      false,
      2,
    );
    assert_eq!(midnight_slots.len(), 1);
    assert_eq!(midnight_slots[0].start, dt("2026-05-04T23:00:00Z"));
    assert_eq!(midnight_slots[0].end, dt("2026-05-05T00:00:00Z"));
  }
}
