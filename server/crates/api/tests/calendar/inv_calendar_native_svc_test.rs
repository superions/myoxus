// SPDX-License-Identifier: AGPL-3.0-or-later
//! P-JCAL-SERVER-02-D: Invariant tests for NativeEventService scope semantics.
//!
//! Invariants tested:
//!   INV-CAL-SCOPE-01   scope=This creates override row + EXDATE on master
//!   INV-CAL-SCOPE-02   scope=All edits master in-place, overrides untouched
//!   INV-CAL-NATIVE-02  scope=This delete adds EXDATE, master survives
//!   (delete scope=All via FK cascade)
//!

use std::sync::Arc;

use crate::helpers;
use chrono::{DateTime, Duration, Utc};
use myoxus_domain::timezone::IanaZone;
use sqlx::PgPool;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthUser, InMemoryAuthStore};
use myoxus_application::calendar::native::{
  DeleteScope, NativeCreateInput, NativeEventService, ReminderInput, UpdateScope,
};
use myoxus_application::workspace::WorkspaceStore;
use myoxus_domain::entities::{MembershipStatus, WorkspaceRole};
use myoxus_domain::repositories::{NativeEventReminderInput, NativeEventUpdate};
use myoxus_infrastructure::calendar::SqlxCalendarRepository;

// ── Shared test helpers ───────────────────────────────────────────────────────

async fn connect_svc() -> Option<(sqlx::PgPool, NativeEventService, Arc<InMemoryAuthStore>, Uuid, Uuid)> {
  let url = std::env::var("TEST_DATABASE_URL").ok()?;
  let pool = sqlx::PgPool::connect(&url)
    .await
    .expect("configured isolated test database must be available");
  myoxus_infrastructure::migrations::run(&pool).await.expect("migrations");

  let user_id = Uuid::new_v4();
  let ws_id = Uuid::new_v4();

  sqlx::query("INSERT INTO users (id, name, email) VALUES ($1, 'svc-test', $2)")
    .bind(user_id)
    .bind(format!("svc-{user_id}@test.local"))
    .execute(&pool)
    .await
    .expect("seed user");
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'svc-ws')")
    .bind(ws_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("seed workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
     VALUES ($1, $2, 'Collaborator', 'Accepted', NOW())",
  )
  .bind(ws_id)
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed membership");

  let auth_store = Arc::new(InMemoryAuthStore::default());
  auth_store.insert_user(AuthUser {
    id: user_id,
    email: format!("svc-{user_id}@test.local"),
    name: Some("svc-test".into()),
    avatar_url: None,
    password_hash: None,
    is_admin: false,
    disabled: false,
    email_verified_at: Some(Utc::now()),
    registered: true,
  });
  auth_store
    .add_or_update_member(
      ws_id,
      user_id,
      WorkspaceRole::Collaborator,
      MembershipStatus::Accepted,
      None,
    )
    .await
    .expect("seed in-memory membership");

  let repo = Arc::new(SqlxCalendarRepository::new(pool.clone()));
  let svc = NativeEventService::new(repo, auth_store.clone());
  Some((pool, svc, auth_store, user_id, ws_id))
}

async fn cleanup(pool: &sqlx::PgPool, ws_id: Uuid, user_id: Uuid) {
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(pool)
    .await
    .expect("remove Calendar fixture workspace and timing definitions");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(pool)
    .await
    .expect("remove Calendar fixture user");
}

fn base_input(_ws_id: Uuid) -> NativeCreateInput {
  NativeCreateInput {
    id: None,
    imported_recurrence: None,
    recurrence: None,
    title: Some("Test Event".into()),
    description_delta: None,
    location: None,
    starts_at: Utc::now(),
    ends_at: Utc::now() + chrono::Duration::hours(1),
    all_day: false,
    all_members: false,
    tag_id: None,
    source_doc_id: None,
    source_anchor: None,
    source_relation: None,
    source_occurrence_start: None,
    participants: None,
    reminders: None,
  }
}

// ── Tests ─────────────────────────────────────────────────────────────────────

// INV-CAL-SCOPE-01: scope=This creates override row with recurrence_parent_id + EXDATE on master
#[tokio::test]
async fn inv_scope01_this_creates_override_and_exdate() {
  let Some((pool, svc, _auth_store, uid, ws)) = connect_svc().await else {
    return;
  };

  let mut input = base_input(ws);
  input.starts_at = "2031-03-23T08:00:00Z".parse().unwrap();
  input.ends_at = input.starts_at + chrono::Duration::hours(1);
  let rule = myoxus_domain::scheduling::RecurrenceRule {
    selector: myoxus_domain::scheduling::RecurrenceSelector::Weekly {
      weekdays: vec![chrono::Weekday::Sun],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: myoxus_domain::scheduling::ScheduleValue::LocalDateTime("2031-03-23T09:00:00".parse().unwrap()),
    end: None,
    zone: myoxus_domain::scheduling::AdmissionZone::try_from("Europe/Berlin".to_owned()).unwrap(),
  };
  input.recurrence = Some(rule.clone());
  let master = svc.create(ws, uid, input).await.expect("create master");
  let repo = myoxus_infrastructure::calendar::SqlxCalendarRepository::new(pool.clone());
  let timing = myoxus_domain::repositories::CalendarRepository::get_calendar_timing(&repo, master.id)
    .await
    .unwrap()
    .unwrap();
  assert_eq!(
    timing.rule,
    Some(myoxus_domain::scheduling::calendar::CalendarTimingRule::Fixed { rule })
  );
  assert_eq!(master.payload["rrule"], "FREQ=WEEKLY;BYDAY=SU;INTERVAL=1");
  let projection_only:bool=sqlx::query_scalar("SELECT next_admission_at IS NULL AND next_due_at IS NULL AND NOT EXISTS(SELECT 1 FROM scheduling_occurrences o WHERE o.schedule_id=s.id) FROM scheduling_schedules s WHERE id=$1")
    .bind(timing.id).fetch_one(&pool).await.unwrap();
  assert!(projection_only, "Calendar definitions do not admit workflow slots");
  let instance_start = master.starts_at;

  let update = NativeEventUpdate {
    title: Some(Some("Override Title".into())),
    ..Default::default()
  };
  let override_event = svc
    .update(master.id, ws, uid, UpdateScope::This { instance_start }, update)
    .await
    .expect("update scope=this");

  assert_eq!(
    override_event.recurrence_parent_id,
    Some(master.id),
    "INV-CAL-SCOPE-01: override must reference master"
  );
  assert_eq!(override_event.title.as_deref(), Some("Override Title"));
  assert!(
    myoxus_domain::repositories::CalendarRepository::get_calendar_timing(&repo, override_event.id)
      .await
      .unwrap()
      .is_none(),
    "an override keeps its original key without another timing owner"
  );

  let exdates: serde_json::Value =
    sqlx::query_scalar("SELECT COALESCE(payload->'exdates', '[]'::jsonb) FROM calendar_events WHERE id = $1")
      .bind(master.id)
      .fetch_one(&pool)
      .await
      .expect("fetch exdates");
  assert!(
    !exdates.as_array().unwrap().is_empty(),
    "INV-CAL-SCOPE-01: master must have EXDATE"
  );

  cleanup(&pool, ws, uid).await;
}

/// Native future edits retain cached originals and out-of-window overrides;
/// truncating at the first original must keep an empty, exportable head.
#[tokio::test]
async fn inv_scope_future_split_retains_originals_and_first_slot_truncates() {
  use myoxus_domain::{
    repositories::CalendarRepository,
    scheduling::{calendar::*, *},
  };
  let Some((pool, svc, auth, uid, ws)) = connect_svc().await else {
    return;
  };
  let recipient = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,name,email) VALUES($1,'Split recipient',$2)")
    .bind(recipient)
    .bind(format!("split-{recipient}@example.test"))
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_memberships(workspace_id,user_id,role,status) VALUES($1,$2,'Collaborator','Accepted')",
  )
  .bind(ws)
  .bind(recipient)
  .execute(&pool)
  .await
  .unwrap();
  let mut input = base_input(ws);
  input.all_members = true;
  input.starts_at = "2031-03-23T08:00:00Z".parse().unwrap();
  input.ends_at = input.starts_at + chrono::Duration::hours(1);
  input.recurrence = Some(RecurrenceRule {
    selector: RecurrenceSelector::Weekly {
      weekdays: vec![chrono::Weekday::Sun],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::LocalDateTime("2031-03-23T09:00:00".parse().unwrap()),
    end: Some(ScheduleValue::LocalDateTime("2036-04-01T09:00:00".parse().unwrap())),
    zone: AdmissionZone::try_from("Europe/Berlin".to_owned()).unwrap(),
  });
  let master = svc.create(ws, uid, input).await.unwrap();
  let repo = SqlxCalendarRepository::new(pool.clone());
  let from = "2034-03-01T00:00:00Z".parse().unwrap();
  let to = "2034-04-01T00:00:00Z".parse().unwrap();
  let cached = repo.list_event_instances(master.id, from, to).await.unwrap();
  assert_eq!(cached.len(), 4);
  let key = "2035-03-25T08:00:00Z".parse().unwrap();
  let exception = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::This { instance_start: key },
      NativeEventUpdate {
        title: Some(Some("Outside requested month".into())),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let at = cached[2].instance_start;
  auth
    .add_or_update_member(ws, uid, WorkspaceRole::Reader, MembershipStatus::Accepted, None)
    .await
    .unwrap();
  assert!(matches!(
    svc
      .update(
        master.id,
        ws,
        uid,
        UpdateScope::ThisAndFuture { instance_start: at },
        NativeEventUpdate::default()
      )
      .await,
    Err(AuthError::ActionForbidden)
  ));
  auth
    .add_or_update_member(ws, uid, WorkspaceRole::Collaborator, MembershipStatus::Accepted, None)
    .await
    .unwrap();
  let tail = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::ThisAndFuture { instance_start: at },
      NativeEventUpdate {
        title: Some(Some("Split tail".into())),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let association: Uuid = sqlx::query_scalar("SELECT recurrence_parent_id FROM calendar_events WHERE id=$1")
    .bind(exception.id)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(association, tail.id);
  let mail: Vec<serde_json::Value> =
    sqlx::query_scalar("SELECT payload FROM outbox_events WHERE event_type='calendar_mail' AND aggregate_id=$1")
      .bind(exception.id.to_string())
      .fetch_all(&pool)
      .await
      .unwrap();
  let old_cancel = mail
    .iter()
    .find(|intent| {
      intent["template"] == "calendar-cancellation" && intent["event"]["remote_event_id"] == master.id.to_string()
    })
    .expect("old UID cancellation intent");
  let new_invite = mail
    .iter()
    .find(|intent| {
      intent["template"] == "calendar-invitation" && intent["event"]["remote_event_id"] == tail.id.to_string()
    })
    .expect("new UID invitation intent for the retained child");
  assert!(
    new_invite["sequence"].as_i64().unwrap() > old_cancel["sequence"].as_i64().unwrap(),
    "a fresh tail's lower parent sequence must not reset the retained child's sequence"
  );
  assert_eq!(
    new_invite["event"]["payload"]["recurrenceId"],
    exception.payload["recurrenceId"]
  );
  let rows:Vec<(Uuid,Uuid,chrono::DateTime<Utc>)>=sqlx::query_as("SELECT id,event_id,instance_start FROM calendar_event_instances WHERE event_id=ANY($1) AND instance_start>=$2 AND instance_start<$3 ORDER BY instance_start")
    .bind(vec![master.id,tail.id]).bind(from).bind(to).fetch_all(&pool).await.unwrap();
  assert_eq!(
    rows,
    cached
      .iter()
      .map(|slot| (
        slot.id,
        if slot.instance_start < at { master.id } else { tail.id },
        slot.instance_start
      ))
      .collect::<Vec<_>>(),
    "the transaction must move, not recreate, already exposed originals"
  );
  let timing = repo.get_calendar_timing(tail.id).await.unwrap().unwrap();
  let Some(CalendarTimingRule::Fixed { rule }) = timing.rule else {
    panic!("native tail lost its typed rule")
  };
  assert_eq!(
    rule.end,
    Some(ScheduleValue::LocalDateTime("2036-04-01T09:00:00".parse().unwrap()))
  );
  let events = repo.list_workspace_events(ws, from, to).await.unwrap();
  assert_eq!(events.len(), 4);
  svc
    .delete(
      master.id,
      ws,
      uid,
      DeleteScope::ThisAndFuture {
        instance_start: master.starts_at,
      },
    )
    .await
    .unwrap();
  assert!(
    repo.get_calendar_event(master.id).await.unwrap().is_some(),
    "an empty head keeps its original source identity"
  );
  assert!(
    repo
      .list_event_instances(
        master.id,
        master.starts_at,
        master.starts_at + chrono::Duration::days(7)
      )
      .await
      .unwrap()
      .is_empty()
  );
  let final_events = repo.list_workspace_events(ws, from, to).await.unwrap();
  assert_eq!(final_events.len(), 2);
  let head = repo.get_calendar_event(master.id).await.unwrap().unwrap();
  assert!(
    head.payload["rrule"]
      .as_str()
      .unwrap()
      .contains("UNTIL=20310323T075959Z")
  );
  assert!(
    head.payload["exdate"].as_str().unwrap().contains("20310323T080000Z"),
    "standard exports exclude the retained DTSTART of an empty head"
  );
  sqlx::query("DELETE FROM outbox_events WHERE event_type='calendar_mail' AND payload->>'workspaceId'=$1")
    .bind(ws.to_string())
    .execute(&pool)
    .await
    .expect("remove detached split mail fixtures");
  cleanup(&pool, ws, uid).await;
  sqlx::query("DELETE FROM users WHERE id=$1")
    .bind(recipient)
    .execute(&pool)
    .await
    .expect("remove split recipient");
}

// INV-CAL-SCOPE-02: scope=All edits master in-place
#[tokio::test]
async fn inv_calendar_lifecycle_preserves_base_echoes_and_intentional_pauses() {
  use chrono::{Datelike, Duration, TimeZone};
  use myoxus_application::calendar::native::CalendarTimingControlError;
  use myoxus_domain::{
    repositories::CalendarRepository,
    scheduling::{calendar::*, *},
  };
  let Some((pool, svc, _auth, uid, ws)) = connect_svc().await else {
    return;
  };
  let repo = SqlxCalendarRepository::new(pool.clone());
  let recipient = Uuid::new_v4();
  sqlx::query("INSERT INTO users(id,name,email) VALUES($1,'Lifecycle recipient',$2)")
    .bind(recipient)
    .bind(format!("lifecycle-{recipient}@example.test"))
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query(
    "INSERT INTO workspace_memberships(workspace_id,user_id,role,status) VALUES($1,$2,'Collaborator','Accepted')",
  )
  .bind(ws)
  .bind(recipient)
  .execute(&pool)
  .await
  .unwrap();
  let zone = "Europe/Berlin".parse::<IanaZone>().unwrap();
  let today = Utc::now().with_timezone(&zone).date_naive();
  let civil = |date: chrono::NaiveDate| date.and_hms_opt(9, 0, 0).unwrap();
  let instant = |date: chrono::NaiveDate| {
    zone
      .from_local_datetime(&civil(date))
      .earliest()
      .unwrap()
      .with_timezone(&Utc)
  };
  let input_for = |date: chrono::NaiveDate| {
    let mut input = base_input(ws);
    input.all_members = true;
    input.starts_at = instant(date);
    input.ends_at = input.starts_at + Duration::hours(1);
    input.recurrence = Some(RecurrenceRule {
      selector: RecurrenceSelector::Daily,
      interval: std::num::NonZeroU32::new(1).unwrap(),
      start: ScheduleValue::LocalDateTime(civil(date)),
      end: None,
      zone: AdmissionZone::try_from(zone.name().to_owned()).unwrap(),
    });
    input.reminders = Some(vec![ReminderInput {
      minutes_before: 15,
      channel: "email".into(),
    }]);
    input
  };
  let future = svc.create(ws, uid, input_for(today + Duration::days(1))).await.unwrap();
  let mut initial = repo
    .list_event_instances(future.id, future.starts_at, future.starts_at + Duration::days(3))
    .await
    .unwrap();
  let old = initial[0].id;
  initial[0].id = Uuid::new_v4();
  sqlx::query("UPDATE calendar_event_instances SET id=$2 WHERE id=$1")
    .bind(old)
    .bind(initial[0].id)
    .execute(&pool)
    .await
    .unwrap();
  let revision = repo.get_calendar_timing(future.id).await.unwrap().unwrap().revision;
  svc
    .control_recurrence(future.id, ws, uid, revision, CalendarTimingChange::Pause)
    .await
    .unwrap();
  let paused = repo.get_calendar_timing(future.id).await.unwrap().unwrap();
  assert!(
    repo
      .list_event_instances(future.id, future.starts_at, future.starts_at + Duration::days(3))
      .await
      .unwrap()
      .is_empty()
  );
  let echo = repo.get_calendar_export_event(future.id).await.unwrap().unwrap();
  let ics = myoxus_infrastructure::caldav::calendar_event_to_vcalendar(&echo);
  assert!(ics.contains("DTSTART;TZID=Europe/Berlin:"));
  assert!(ics.contains("UNTIL="));
  assert!(ics.contains(&format!("UID:{}\r\n", future.id)));
  assert!(
    ics.contains(&future.starts_at.format("EXDATE:%Y%m%dT%H%M%SZ").to_string()),
    "a paused source before DTSTART must not export a standalone first occurrence"
  );
  repo
    .save_authored_calendar_event(&echo, &echo.participants, &echo.reminders)
    .await
    .unwrap();
  let reminder = future.reminders[0].id;
  let mut guard = repo.acquire_reminder_delivery_guard(reminder).await.unwrap();
  assert!(
    !guard.begin_dispatch(Uuid::new_v4(), Utc::now(), None).await.unwrap(),
    "an already queued but unstarted reminder is fenced"
  );
  assert!(guard.contexts().await.unwrap().is_empty());
  guard.release().await.unwrap();
  svc
    .control_recurrence(future.id, ws, uid, paused.revision, CalendarTimingChange::Resume)
    .await
    .unwrap();
  assert_eq!(
    repo
      .list_event_instances(future.id, future.starts_at, future.starts_at + Duration::days(3))
      .await
      .unwrap()
      .iter()
      .map(|slot| slot.id)
      .collect::<Vec<_>>(),
    initial.iter().map(|slot| slot.id).collect::<Vec<_>>(),
    "pause/resume retains deployed future instance identities"
  );
  assert!(matches!(
    svc
      .control_recurrence(future.id, ws, uid, paused.revision, CalendarTimingChange::Pause)
      .await,
    Err(CalendarTimingControlError::Conflict)
  ));
  let resumed = repo.get_calendar_export_event(future.id).await.unwrap().unwrap();
  assert_eq!(
    resumed.payload["rrule"], future.payload["rrule"],
    "our temporary exported UNTIL must not replace the base"
  );
  assert!(
    !resumed.payload["exdate"]
      .as_str()
      .unwrap_or_default()
      .contains(&future.starts_at.format("%Y%m%dT%H%M%SZ").to_string()),
    "the temporary DTSTART exclusion echo must not persist after resume"
  );
  let parsed = myoxus_infrastructure::caldav::parse_ical_events(
    &myoxus_infrastructure::caldav::calendar_event_to_vcalendar(&resumed),
  )
  .into_iter()
  .next()
  .expect("standard recurrence must parse after resume");
  assert_eq!(parsed.original_timezone.as_deref(), Some(zone.name()));
  let from = chrono::NaiveDate::from_ymd_opt(today.year() + 1, 3, 1)
    .unwrap()
    .and_hms_opt(0, 0, 0)
    .unwrap()
    .and_utc();
  let to = from + Duration::days(31);
  let exported = myoxus_application::scheduling::rrule::expand_zoned_rrule(
    parsed.rrule.as_deref().unwrap(),
    parsed.starts_at,
    Duration::hours(1),
    from,
    to,
    &[],
    zone,
    CalculationBudget::default(),
  )
  .unwrap();
  assert_eq!(
    exported.iter().map(|slot| slot.0).collect::<Vec<_>>(),
    repo
      .list_event_instances(future.id, from, to)
      .await
      .unwrap()
      .iter()
      .map(|slot| slot.instance_start)
      .collect::<Vec<_>>(),
    "the consuming ICS roundtrip must retain actual civil slots through DST, not only a TZID token"
  );
  // Resume rearms shared admission, not the superseded delivery generation.
  // Clearing only the old row's flag could pass while losing its next wake-up.
  let next: (
    Option<chrono::DateTime<Utc>>,
    Option<chrono::DateTime<Utc>>,
    Option<String>,
  ) = sqlx::query_as("SELECT next_due_at,next_admission_at,blocked_reason FROM scheduling_schedules WHERE id=$1")
    .bind(reminder)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert_eq!(
    next,
    (
      Some(future.starts_at),
      Some(future.starts_at - Duration::minutes(15)),
      None
    ),
    "resume must restore the next real reminder admission without reactivating old queued work"
  );

  let source = svc.create(ws, uid, input_for(today - Duration::days(2))).await.unwrap();
  let yesterday = instant(today - Duration::days(1));
  let tomorrow = instant(today + Duration::days(1));
  let elapsed = svc
    .update(
      source.id,
      ws,
      uid,
      UpdateScope::This {
        instance_start: yesterday,
      },
      NativeEventUpdate {
        starts_at: Some(tomorrow + Duration::hours(4)),
        ends_at: Some(tomorrow + Duration::hours(5)),
        title: Some(Some("Elapsed pause exception".into())),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let retained = svc
    .update(
      source.id,
      ws,
      uid,
      UpdateScope::This {
        instance_start: tomorrow,
      },
      NativeEventUpdate {
        title: Some(Some("Future exception".into())),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let revision = repo.get_calendar_timing(source.id).await.unwrap().unwrap().revision;
  svc
    .control_recurrence(source.id, ws, uid, revision, CalendarTimingChange::Pause)
    .await
    .unwrap();
  // Model an already persisted open pause from yesterday, without waiting or
  // changing production clocks; this fixture owns its isolated timing row.
  let since = (today - Duration::days(1)).and_hms_opt(0, 0, 0).unwrap().and_utc();
  sqlx::query("UPDATE scheduling_schedules SET paused_at=$2 WHERE id=(SELECT recurrence_schedule_id FROM calendar_events WHERE id=$1)").bind(source.id).bind(since).execute(&pool).await.unwrap();
  let paused = repo.get_calendar_timing(source.id).await.unwrap().unwrap();
  svc
    .control_recurrence(source.id, ws, uid, paused.revision, CalendarTimingChange::Resume)
    .await
    .unwrap();
  let timing = repo.get_calendar_timing(source.id).await.unwrap().unwrap();
  assert_eq!(timing.pauses.len(), 1);
  let mail: Vec<serde_json::Value> =
    sqlx::query_scalar("SELECT payload FROM outbox_events WHERE event_type='calendar_mail' AND aggregate_id=$1")
      .bind(retained.id.to_string())
      .fetch_all(&pool)
      .await
      .unwrap();
  let cancellation = mail
    .iter()
    .find(|intent| intent["template"] == "calendar-cancellation")
    .expect("paused override cancellation");
  let resumed_request = mail
    .iter()
    .find(|intent| {
      intent["template"] == "calendar-update"
        && intent["sequence"].as_i64().unwrap() > cancellation["sequence"].as_i64().unwrap()
    })
    .expect("Resume must not fingerprint away the child REQUEST after CANCEL");
  assert_eq!(resumed_request["event"]["remote_event_id"], source.id.to_string());
  assert_ne!(resumed_request["event"]["payload"]["status"], "CANCELLED");
  let projected = repo.get_calendar_export_event(source.id).await.unwrap().unwrap();
  let resumed_ics = myoxus_infrastructure::caldav::calendar_event_to_vcalendar(&projected);
  assert!(
    !projected.payload["rrule"].as_str().unwrap().contains("UNTIL="),
    "resume restores the unbounded original rule, not the old cutoff"
  );
  assert!(resumed_ics.contains(&yesterday.format("%Y%m%dT%H%M%SZ").to_string()));
  let canonical = repo.get_calendar_event(source.id).await.unwrap().unwrap();
  assert!(
    projected.payload["exdates"]
      .as_array()
      .unwrap()
      .iter()
      .all(|date| canonical.payload["exdates"]
        .as_array()
        .is_some_and(|base| base.contains(date))
        || chrono::DateTime::parse_from_rfc3339(date.as_str().unwrap())
          .unwrap()
          .with_timezone(&Utc)
          < timing.pauses[0].ends_at),
    "new paused exclusions must be elapsed; keep the separately authored future override exclusion"
  );
  let events = repo
    .list_workspace_events(ws, tomorrow, tomorrow + Duration::days(1))
    .await
    .unwrap();
  assert!(
    !events.iter().any(|event| event.id == elapsed.id),
    "original key suppresses an elapsed override even when its display was moved into the future"
  );
  assert!(events.iter().any(|event| event.id == retained.id));
  let elapsed_suppressed: bool = sqlx::query_scalar("SELECT suppressed FROM calendar_reminders WHERE event_id=$1")
    .bind(elapsed.id)
    .fetch_one(&pool)
    .await
    .unwrap();
  assert!(elapsed_suppressed);
  svc
    .control_recurrence(source.id, ws, uid, timing.revision, CalendarTimingChange::End)
    .await
    .unwrap();
  let ended = repo.get_calendar_timing(source.id).await.unwrap().unwrap();
  assert_eq!(ended.lifecycle, ScheduleLifecycle::Ended);
  assert!(repo.get_calendar_event(elapsed.id).await.unwrap().is_some());
  assert!(repo.get_calendar_event(retained.id).await.unwrap().is_some());
  assert!(
    !repo
      .list_workspace_events(ws, tomorrow, tomorrow + Duration::days(1))
      .await
      .unwrap()
      .iter()
      .any(|event| event.id == retained.id)
  );
  assert!(
    svc
      .control_recurrence(source.id, ws, uid, ended.revision, CalendarTimingChange::Resume)
      .await
      .is_err()
  );
  let behind = chrono::Timelike::hour(&Utc::now()) < 12;
  let date_zone = if behind { "Etc/GMT+12" } else { "Pacific/Kiritimati" }
    .parse::<IanaZone>()
    .unwrap();
  let date = Utc::now().with_timezone(&date_zone).date_naive() + Duration::days(if behind { 1 } else { 0 });
  let mut date_input = base_input(ws);
  date_input.all_day = true;
  date_input.starts_at = date.and_hms_opt(0, 0, 0).unwrap().and_utc();
  date_input.ends_at = date_input.starts_at + Duration::days(1);
  date_input.recurrence = Some(RecurrenceRule {
    selector: RecurrenceSelector::Daily,
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::Date(date),
    end: None,
    zone: AdmissionZone::try_from(date_zone.name().to_owned()).unwrap(),
  });
  let date_source = svc.create(ws, uid, date_input).await.unwrap();
  let revision = repo
    .get_calendar_timing(date_source.id)
    .await
    .unwrap()
    .unwrap()
    .revision;
  svc
    .control_recurrence(date_source.id, ws, uid, revision, CalendarTimingChange::Pause)
    .await
    .unwrap();
  let slots = repo
    .list_event_instances(date_source.id, date_source.starts_at, date_source.ends_at)
    .await
    .unwrap();
  let paused = repo.get_calendar_timing(date_source.id).await.unwrap().unwrap();
  let admission = date_zone
    .from_local_datetime(&date.and_hms_opt(0, 0, 0).unwrap())
    .earliest()
    .unwrap()
    .with_timezone(&Utc);
  assert_eq!(
    slots.len(),
    usize::from(admission < paused.paused_at.unwrap()),
    "pinned local date, not the UTC identity midpoint, decides whether the all-day event already started"
  );
  svc
    .control_recurrence(date_source.id, ws, uid, paused.revision, CalendarTimingChange::Resume)
    .await
    .unwrap();
  let resumed = repo.get_calendar_timing(date_source.id).await.unwrap().unwrap();
  let skipped = resumed
    .pauses
    .iter()
    .any(|pause| admission >= pause.starts_at && admission < pause.ends_at);
  assert_eq!(
    repo
      .list_event_instances(date_source.id, date_source.starts_at, date_source.ends_at)
      .await
      .unwrap()
      .len(),
    usize::from(!skipped)
  );
  sqlx::query("DELETE FROM outbox_events WHERE event_type='calendar_mail' AND payload->>'workspaceId'=$1")
    .bind(ws.to_string())
    .execute(&pool)
    .await
    .expect("remove detached lifecycle mail fixtures");
  cleanup(&pool, ws, uid).await;
  sqlx::query("DELETE FROM users WHERE id=$1")
    .bind(recipient)
    .execute(&pool)
    .await
    .expect("remove lifecycle recipient");
}

// INV-CAL-SCOPE-02: scope=All edits master in-place
#[tokio::test]
async fn inv_scope02_all_edits_master_inplace() {
  let Some((pool, svc, _auth_store, uid, ws)) = connect_svc().await else {
    return;
  };

  let mut input = base_input(ws);
  input.starts_at = "2031-03-23T08:00:00Z".parse().unwrap();
  input.ends_at = input.starts_at + chrono::Duration::hours(1);
  input.recurrence = Some(myoxus_domain::scheduling::RecurrenceRule {
    selector: myoxus_domain::scheduling::RecurrenceSelector::Yearly { month: 3, day: 23 },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: myoxus_domain::scheduling::ScheduleValue::LocalDateTime(input.starts_at.naive_utc()),
    end: None,
    zone: myoxus_domain::scheduling::AdmissionZone::try_from("UTC".to_owned()).unwrap(),
  });
  let master = svc.create(ws, uid, input).await.expect("create");
  let repo = SqlxCalendarRepository::new(pool.clone());
  let from = "2034-03-01T00:00:00Z".parse().unwrap();
  let to = "2034-04-01T00:00:00Z".parse().unwrap();
  let cached = myoxus_domain::repositories::CalendarRepository::list_event_instances(&repo, master.id, from, to)
    .await
    .unwrap();
  assert_eq!(cached.len(), 1);
  let protected = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::This {
        instance_start: "2038-07-04T08:00:00Z".parse().unwrap(),
      },
      NativeEventUpdate {
        title: Some(Some("Protected outside window".into())),
        ..Default::default()
      },
    )
    .await
    .unwrap();
  let update = NativeEventUpdate {
    title: Some(Some("All-Updated".into())),
    ends_at: Some(master.ends_at + chrono::Duration::hours(1)),
    recurrence: Some(Some(myoxus_domain::scheduling::calendar::ConfirmedCalendarRecurrence {
      rule: myoxus_domain::scheduling::RecurrenceRule {
        selector: myoxus_domain::scheduling::RecurrenceSelector::Daily,
        interval: std::num::NonZeroU32::new(1).unwrap(),
        start: myoxus_domain::scheduling::ScheduleValue::LocalDateTime(master.starts_at.naive_utc()),
        end: None,
        zone: myoxus_domain::scheduling::AdmissionZone::try_from("UTC".to_owned()).unwrap(),
      },
      actor_id: uid,
    })),
    ..Default::default()
  };
  let updated = svc
    .update(master.id, ws, uid, UpdateScope::All, update)
    .await
    .expect("update scope=all");

  assert_eq!(
    updated.title.as_deref(),
    Some("All-Updated"),
    "INV-CAL-SCOPE-02: master title must change"
  );
  let retained: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM calendar_events WHERE recurrence_parent_id = $1")
    .bind(master.id)
    .fetch_all(&pool)
    .await
    .expect("read retained overrides");
  assert_eq!(
    retained,
    vec![protected.id],
    "All retains the out-of-window original exception instead of replacing it"
  );
  let rows:Vec<(Uuid,chrono::DateTime<Utc>,chrono::DateTime<Utc>)>=sqlx::query_as("SELECT id,instance_start,instance_end FROM calendar_event_instances WHERE event_id=$1 AND instance_start>=$2 AND instance_start<$3 ORDER BY instance_start")
    .bind(master.id).bind(from).bind(to).fetch_all(&pool).await.unwrap();
  assert_eq!(
    rows.len(),
    31,
    "sparse yearly slots must not shrink the recorded requested window during a daily edit"
  );
  assert!(
    rows
      .iter()
      .any(|row| row.0 == cached[0].id && row.1 == cached[0].instance_start)
  );
  assert!(
    rows.iter().all(|row| row.2 - row.1 == chrono::Duration::hours(2)),
    "the native write commits reprojected cache, without a repairing read"
  );

  cleanup(&pool, ws, uid).await;
}

/// Reminder update patches replace atomically, clear explicitly, and leave the
/// existing rows untouched when the patch is omitted.
#[tokio::test]
async fn inv_calendar_reminder_update_replaces_clears_and_preserves_on_omission() {
  use myoxus_domain::repositories::CalendarRepository;
  let Some((pool, svc, _auth_store, uid, ws)) = connect_svc().await else {
    return;
  };

  let mut input = base_input(ws);
  let repo = SqlxCalendarRepository::new(pool.clone());
  repo
    .upsert_workspace_calendar_settings(&myoxus_domain::entities::WorkspaceCalendarSettings {
      workspace_id: ws,
      writeback_subscription_id: None,
      default_reminder_offset_minutes: Some(45),
      updated_at: Utc::now(),
    })
    .await
    .unwrap();
  let inherited = svc.create(ws, uid, base_input(ws)).await.unwrap();
  assert_eq!(
    inherited.reminders[0].minutes_before, 45,
    "omission inherits the workspace default"
  );
  let mut none = base_input(ws);
  none.reminders = Some(vec![]);
  assert!(
    svc.create(ws, uid, none).await.unwrap().reminders.is_empty(),
    "an explicit No reminder must not silently restore the workspace default"
  );
  input.description_delta = Some(serde_json::json!({"text":"Description to clear"}));
  input.reminders = Some(vec![ReminderInput {
    minutes_before: 30,
    channel: "in_app".to_string(),
  }]);
  let master = svc.create(ws, uid, input).await.expect("create with reminder");
  assert_eq!(master.reminders.len(), 1, "creation must return its persisted reminder");
  assert_eq!(master.reminders[0].minutes_before, 30);
  assert_eq!(master.reminders[0].channel, "in_app");
  let created_reminder: (i64, Option<i32>) =
    sqlx::query_as("SELECT COUNT(*)::bigint, MIN(minutes_before) FROM calendar_reminders WHERE event_id = $1")
      .bind(master.id)
      .fetch_one(&pool)
      .await
      .expect("created reminder row");
  assert_eq!(created_reminder, (1, Some(30)));

  let replaced = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::All,
      NativeEventUpdate {
        description_delta: Some(None),
        reminders: Some(vec![
          NativeEventReminderInput {
            minutes_before: 5,
            channel: "in_app".to_string(),
          },
          NativeEventReminderInput {
            minutes_before: 60,
            channel: "email".to_string(),
          },
        ]),
        ..Default::default()
      },
    )
    .await
    .expect("replace reminders");
  assert_eq!(
    replaced.description_delta, None,
    "an explicit cleared description is not an omitted patch"
  );
  let mut replaced_minutes = replaced
    .reminders
    .iter()
    .map(|reminder| reminder.minutes_before)
    .collect::<Vec<_>>();
  replaced_minutes.sort_unstable();
  assert_eq!(
    replaced_minutes,
    vec![5, 60],
    "replace must return the reloaded reminder rows"
  );

  let delivered_id = replaced.reminders[0].id;
  sqlx::query("UPDATE calendar_reminders SET delivered_at = now() WHERE id = $1")
    .bind(delivered_id)
    .execute(&pool)
    .await
    .expect("mark reminder delivered");
  let repeated = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::All,
      NativeEventUpdate {
        reminders: Some(
          replaced
            .reminders
            .iter()
            .rev()
            .map(|reminder| NativeEventReminderInput {
              minutes_before: reminder.minutes_before,
              channel: reminder.channel.clone(),
            })
            .collect(),
        ),
        ..Default::default()
      },
    )
    .await
    .expect("repeat unchanged reminder patch");
  let ids = |event: &myoxus_domain::entities::CalendarEvent| {
    event
      .reminders
      .iter()
      .map(|r| r.id)
      .collect::<std::collections::BTreeSet<_>>()
  };
  assert_eq!(
    ids(&repeated),
    ids(&replaced),
    "identical patches must retain reminder identities"
  );
  assert!(
    repeated
      .reminders
      .iter()
      .find(|r| r.id == delivered_id)
      .unwrap()
      .delivered_at
      .is_some(),
    "identical patches must not rearm a delivered reminder"
  );

  let unchanged = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::All,
      NativeEventUpdate {
        title: Some(Some("Renamed".to_string())),
        ..Default::default()
      },
    )
    .await
    .expect("update without reminder patch");
  let mut unchanged_minutes = unchanged
    .reminders
    .iter()
    .map(|reminder| reminder.minutes_before)
    .collect::<Vec<_>>();
  unchanged_minutes.sort_unstable();
  assert_eq!(
    unchanged_minutes,
    vec![5, 60],
    "omitting reminders must preserve existing rows"
  );

  let cleared = svc
    .update(
      master.id,
      ws,
      uid,
      UpdateScope::All,
      NativeEventUpdate {
        reminders: Some(Vec::new()),
        ..Default::default()
      },
    )
    .await
    .expect("clear reminders");
  assert!(cleared.reminders.is_empty(), "empty replacement must clear reminders");
  let row_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM calendar_reminders WHERE event_id = $1")
    .bind(master.id)
    .fetch_one(&pool)
    .await
    .expect("count reminder rows");
  assert_eq!(row_count, 0);

  cleanup(&pool, ws, uid).await;
}

// Delete scope=This: master survives, EXDATE added
#[tokio::test]
async fn inv_scope_this_delete_adds_exdate() {
  let Some((pool, svc, _auth_store, uid, ws)) = connect_svc().await else {
    return;
  };

  let account_id = Uuid::new_v4();
  let subscription_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config)
     VALUES ($1, $2, 'caldav', $3, '{}'::jsonb)",
  )
  .bind(account_id)
  .bind(uid)
  .bind(format!("scope-this-{uid}"))
  .execute(&pool)
  .await
  .expect("seed writeback account");
  sqlx::query(
    "INSERT INTO calendar_subscriptions (id, account_id, remote_calendar_id)
     VALUES ($1, $2, 'http://caldav.example/scope-this/')",
  )
  .bind(subscription_id)
  .bind(account_id)
  .execute(&pool)
  .await
  .expect("seed writeback subscription");
  sqlx::query(
    "INSERT INTO workspace_calendar_settings (workspace_id, writeback_subscription_id, updated_at)
     VALUES ($1, $2, NOW())",
  )
  .bind(ws)
  .bind(subscription_id)
  .execute(&pool)
  .await
  .expect("configure writeback");

  let master = svc.create(ws, uid, base_input(ws)).await.expect("create");
  sqlx::query("DELETE FROM calendar_pending_writes WHERE event_id = $1")
    .bind(master.id)
    .execute(&pool)
    .await
    .expect("clear create write before scope assertion");
  let instance_start = master.starts_at;

  svc
    .delete(master.id, ws, uid, DeleteScope::This { instance_start })
    .await
    .expect("delete scope=this");

  // Master must still exist
  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM calendar_events WHERE id = $1")
    .bind(master.id)
    .fetch_one(&pool)
    .await
    .expect("count master");
  assert_eq!(count, 1, "scope=This delete must NOT remove the master event");

  let exdates: serde_json::Value =
    sqlx::query_scalar("SELECT COALESCE(payload->'exdates', '[]'::jsonb) FROM calendar_events WHERE id = $1")
      .bind(master.id)
      .fetch_one(&pool)
      .await
      .expect("fetch exdates");
  assert!(
    !exdates.as_array().unwrap().is_empty(),
    "scope=This delete must add EXDATE to master"
  );
  let operations: Vec<String> =
    sqlx::query_scalar("SELECT operation FROM calendar_pending_writes WHERE event_id = $1 ORDER BY created_at")
      .bind(master.id)
      .fetch_all(&pool)
      .await
      .expect("read occurrence writeback");
  assert_eq!(
    operations,
    ["update".to_string()],
    "scope=This must serialize the EXDATE as a master update, never a remote delete"
  );

  cleanup(&pool, ws, uid).await;
}

// Delete scope=All: event removed from DB (FK cascade takes overrides)
#[tokio::test]
async fn inv_scope_all_delete_removes_event() {
  let Some((pool, svc, _auth_store, uid, ws)) = connect_svc().await else {
    return;
  };

  let master = svc.create(ws, uid, base_input(ws)).await.expect("create");

  svc
    .delete(master.id, ws, uid, DeleteScope::All)
    .await
    .expect("delete scope=all");

  let count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM calendar_events WHERE id = $1")
    .bind(master.id)
    .fetch_one(&pool)
    .await
    .expect("count after delete");
  assert_eq!(count, 0, "scope=All delete must remove the event from DB");

  cleanup(&pool, ws, uid).await;
}

/// An authorized member of two workspaces must not be able to disguise an
/// event from one workspace as an update or delete in the other workspace.
#[tokio::test]
async fn inv_native_event_mutations_bind_the_event_to_the_authorized_workspace() {
  let Some((pool, svc, auth_store, uid, workspace)) = connect_svc().await else {
    return;
  };
  let other_workspace = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'svc-other-ws')")
    .bind(other_workspace)
    .bind(uid)
    .execute(&pool)
    .await
    .expect("seed second workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
     VALUES ($1, $2, 'Collaborator', 'Accepted', NOW())",
  )
  .bind(other_workspace)
  .bind(uid)
  .execute(&pool)
  .await
  .expect("seed second workspace membership");
  auth_store
    .add_or_update_member(
      other_workspace,
      uid,
      WorkspaceRole::Collaborator,
      MembershipStatus::Accepted,
      None,
    )
    .await
    .expect("seed second in-memory membership");

  let event = svc
    .create(workspace, uid, base_input(workspace))
    .await
    .expect("create event");
  let update_error = svc
    .update(
      event.id,
      other_workspace,
      uid,
      UpdateScope::All,
      NativeEventUpdate {
        title: Some(Some("cross-workspace mutation".to_string())),
        ..Default::default()
      },
    )
    .await
    .expect_err("cross-workspace update must fail");
  assert!(matches!(update_error, AuthError::ActionForbidden));

  let delete_error = svc
    .delete(event.id, other_workspace, uid, DeleteScope::All)
    .await
    .expect_err("cross-workspace delete must fail");
  assert!(matches!(delete_error, AuthError::ActionForbidden));
  let persisted_title: Option<String> = sqlx::query_scalar("SELECT title FROM calendar_events WHERE id = $1")
    .bind(event.id)
    .fetch_one(&pool)
    .await
    .expect("event must remain in its original workspace");
  assert_eq!(persisted_title.as_deref(), Some("Test Event"));

  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(other_workspace)
    .execute(&pool)
    .await
    .expect("delete second workspace");
  cleanup(&pool, workspace, uid).await;
}

/// MSA10-02: native events persist participants, actor organizer attribution,
/// location clear/preserve semantics, multi-reminders atomically before mail
/// enqueue, preserve RSVPs across updates, and transfer per-occurrence
/// `'minutes_for'` protocol links across `ThisAndFuture` splits.
#[tokio::test]
async fn msa10_02_native_participants_organizer_location_reminders_and_split_protocols() {
  use crate::helpers;
  use chrono::{DateTime, Duration};
  use myoxus_domain::repositories::CalendarRepository;
  use myoxus_domain::scheduling::{AdmissionZone, RecurrenceRule, RecurrenceSelector, ScheduleValue};

  let Some((pool, svc, auth_store, owner_id, ws)) = connect_svc().await else {
    return;
  };
  let planner_id = helpers::create_user(&pool, "msa10_planner", false).await;
  let invitee_id = helpers::create_user(&pool, "msa10_invitee", false).await;
  let outsider_id = helpers::create_user(&pool, "msa10_outsider", false).await;
  for member in [planner_id, invitee_id] {
    helpers::add_workspace_member(&pool, ws, member).await;
    let member_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
      .bind(member)
      .fetch_one(&pool)
      .await
      .expect("member email");
    auth_store.insert_user(AuthUser {
      id: member,
      email: member_email,
      name: Some("MSA10 Member".to_string()),
      avatar_url: None,
      password_hash: Some("hash".to_string()),
      is_admin: false,
      disabled: false,
      email_verified_at: Some(Utc::now()),
      registered: true,
    });
    auth_store
      .add_or_update_member(
        ws,
        member,
        WorkspaceRole::Collaborator,
        MembershipStatus::Accepted,
        None,
      )
      .await
      .expect("add in-memory workspace member");
  }
  let planner_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
    .bind(planner_id)
    .fetch_one(&pool)
    .await
    .expect("planner email");

  // 1. Non-member userId must fail closed with ActionForbidden.
  let mut bad = base_input(ws);
  bad.participants = Some(vec![myoxus_domain::repositories::NativeParticipantInput {
    user_id: Some(outsider_id),
    email: None,
    display_name: None,
  }]);
  let err = svc
    .create(ws, planner_id, bad)
    .await
    .expect_err("non-member participant must fail closed");
  assert!(matches!(err, AuthError::ActionForbidden));

  // 2. Planner (non-owner) creates recurring series with location, explicit
  //    member + external guest, and 2 reminders -> organizer is planner,
  //    outbox mail already contains attendees + planner organizer.
  let start: DateTime<Utc> = "2032-05-03T09:00:00Z".parse().unwrap();
  let mut create = base_input(ws);
  create.title = Some("Architektur-Sync".into());
  create.location = Some("  Raum A / https://meet.example.test/arch  ".into());
  create.starts_at = start;
  create.ends_at = start + Duration::hours(1);
  create.recurrence = Some(RecurrenceRule {
    selector: RecurrenceSelector::Weekly {
      weekdays: vec![chrono::Weekday::Mon],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::LocalDateTime("2032-05-03T09:00:00".parse().unwrap()),
    end: None,
    zone: AdmissionZone::try_from("UTC".to_owned()).unwrap(),
  });
  create.participants = Some(vec![
    myoxus_domain::repositories::NativeParticipantInput {
      user_id: Some(invitee_id),
      email: None,
      display_name: None,
    },
    myoxus_domain::repositories::NativeParticipantInput {
      user_id: None,
      email: Some("guest@external.invalid".into()),
      display_name: Some("External Guest".into()),
    },
  ]);
  create.reminders = Some(vec![
    ReminderInput {
      minutes_before: 15,
      channel: "in_app".into(),
    },
    ReminderInput {
      minutes_before: 60,
      channel: "email".into(),
    },
  ]);

  let master = svc
    .create(ws, planner_id, create)
    .await
    .expect("create recurring meeting");
  assert_eq!(
    master.location.as_deref(),
    Some("Raum A / https://meet.example.test/arch")
  );
  assert_eq!(master.reminders.len(), 2);
  let org = master
    .participants
    .iter()
    .find(|p| p.is_organizer)
    .expect("organizer participant row must exist");
  assert_eq!(org.user_id, Some(planner_id));
  assert_eq!(org.response_status, "accepted");
  assert_eq!(master.participants.len(), 3, "organizer + member + external guest");

  let mail_organizers: Vec<String> = sqlx::query_scalar(
    "SELECT payload->>'organizerEmail' FROM outbox_events WHERE event_type='calendar_mail' AND aggregate_id=$1",
  )
  .bind(master.id.to_string())
  .fetch_all(&pool)
  .await
  .expect("outbox intents");
  assert_eq!(
    mail_organizers.len(),
    2,
    "invitation intents for member + external guest"
  );
  assert!(
    mail_organizers
      .iter()
      .all(|email| email.eq_ignore_ascii_case(&planner_email)),
    "organizerEmail must be actual planner ({planner_email}), got: {mail_organizers:?}"
  );

  // 3. Preserving RSVP & reminder IDs on update, plus location preserve vs explicit clear.
  let invitee_participant = master
    .participants
    .iter()
    .find(|p| p.user_id == Some(invitee_id))
    .expect("invitee row");
  let saved_reminder_ids: Vec<Uuid> = master.reminders.iter().map(|r| r.id).collect();
  sqlx::query("UPDATE calendar_event_participants SET response_status = 'accepted' WHERE id = $1")
    .bind(invitee_participant.id)
    .execute(&pool)
    .await
    .expect("record invitee RSVP");

  // Omit location + re-save identical reminders + add owner -> preserves location, RSVP, and reminder IDs.
  let updated = svc
    .update(
      master.id,
      ws,
      planner_id,
      UpdateScope::All,
      NativeEventUpdate {
        participants: Some(vec![
          myoxus_domain::repositories::NativeParticipantInput {
            user_id: Some(invitee_id),
            email: None,
            display_name: None,
          },
          myoxus_domain::repositories::NativeParticipantInput {
            user_id: Some(owner_id),
            email: None,
            display_name: None,
          },
        ]),
        reminders: Some(vec![
          myoxus_domain::repositories::NativeEventReminderInput {
            minutes_before: 15,
            channel: "in_app".into(),
          },
          myoxus_domain::repositories::NativeEventReminderInput {
            minutes_before: 60,
            channel: "email".into(),
          },
        ]),
        ..Default::default()
      },
    )
    .await
    .expect("update preserving location/RSVP/reminders");
  assert_eq!(
    updated.location.as_deref(),
    Some("Raum A / https://meet.example.test/arch")
  );
  let retained_invitee = updated
    .participants
    .iter()
    .find(|p| p.user_id == Some(invitee_id))
    .expect("retained invitee");
  assert_eq!(retained_invitee.response_status, "accepted");
  assert_eq!(
    updated.reminders.iter().map(|r| r.id).collect::<Vec<_>>(),
    saved_reminder_ids,
    "unchanged reminders must retain IDs and delivery receipts"
  );

  // Explicit null location clears payload.location.
  let cleared_loc = svc
    .update(
      master.id,
      ws,
      planner_id,
      UpdateScope::All,
      NativeEventUpdate {
        location: Some(None),
        ..Default::default()
      },
    )
    .await
    .expect("clear location");
  assert_eq!(cleared_loc.location, None);
  assert!(cleared_loc.payload.get("location").is_none());

  // 4. ThisAndFuture split moves per-occurrence minutes_for links >= split_at
  //    to tail, keeps < split_at on head, and copies shared (NULL) link to tail.
  let repo = SqlxCalendarRepository::new(pool.clone());
  let occ1 = start;
  let occ2 = start + Duration::days(7);
  let occ3 = start + Duration::days(14);
  let doc_occ1 = helpers::create_doc(&pool, ws, planner_id).await;
  let doc_occ2 = helpers::create_doc(&pool, ws, planner_id).await;
  let doc_occ3 = helpers::create_doc(&pool, ws, planner_id).await;
  let doc_shared = helpers::create_doc(&pool, ws, planner_id).await;
  repo
    .upsert_event_protocol_link(master.id, doc_occ1, Some(occ1), Some(planner_id))
    .await
    .expect("link occ1");
  repo
    .upsert_event_protocol_link(master.id, doc_occ2, Some(occ2), Some(planner_id))
    .await
    .expect("link occ2");
  repo
    .upsert_event_protocol_link(master.id, doc_occ3, Some(occ3), Some(planner_id))
    .await
    .expect("link occ3");
  repo
    .upsert_event_protocol_link(master.id, doc_shared, None, Some(planner_id))
    .await
    .expect("link shared");

  let tail = svc
    .update(
      master.id,
      ws,
      planner_id,
      UpdateScope::ThisAndFuture { instance_start: occ2 },
      NativeEventUpdate {
        title: Some(Some("Architektur-Sync V2".into())),
        ..Default::default()
      },
    )
    .await
    .expect("ThisAndFuture split");
  assert_ne!(tail.id, master.id);

  let head_links: Vec<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
    "SELECT source_doc_id, occurrence_start FROM calendar_event_source_links \
     WHERE event_id = $1 AND relation = 'minutes_for' ORDER BY occurrence_start NULLS FIRST",
  )
  .bind(master.id)
  .fetch_all(&pool)
  .await
  .expect("head protocol links");
  let tail_links: Vec<(Uuid, Option<DateTime<Utc>>)> = sqlx::query_as(
    "SELECT source_doc_id, occurrence_start FROM calendar_event_source_links \
     WHERE event_id = $1 AND relation = 'minutes_for' ORDER BY occurrence_start NULLS FIRST",
  )
  .bind(tail.id)
  .fetch_all(&pool)
  .await
  .expect("tail protocol links");
  assert_eq!(head_links, vec![(doc_shared, None), (doc_occ1, Some(occ1))]);
  assert_eq!(
    tail_links,
    vec![(doc_shared, None), (doc_occ2, Some(occ2)), (doc_occ3, Some(occ3))]
  );

  cleanup(&pool, ws, owner_id).await;
  for user in [planner_id, invitee_id, outsider_id] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(user)
      .execute(&pool)
      .await
      .expect("cleanup extra user");
  }
}

/// Helper: create a managed workspace template document containing `meeting.*`
/// variables and a `meeting.participants` repeat list item.
async fn seed_meeting_protocol_template(
  state: &myoxus_api::state::ApiState,
  pool: &PgPool,
  workspace_id: Uuid,
  actor_id: Uuid,
  include_mandatory_input: bool,
) -> (Uuid, String) {
  use yrs::{Array, Map, ReadTxn, Transact};
  let doc = yrs::Doc::with_options(yrs::Options {
    offset_kind: yrs::OffsetKind::Bytes,
    ..Default::default()
  });
  {
    let blocks = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    let page = blocks.insert(&mut txn, "page", yrs::MapPrelim::default());
    page.insert(&mut txn, "sys:flavour", "myoxus:page");
    page.insert(&mut txn, "prop:title", yrs::TextPrelim::new("Meeting Template"));
    let page_children = page.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    page_children.push_back(&mut txn, "note");

    let note = blocks.insert(&mut txn, "note", yrs::MapPrelim::default());
    note.insert(&mut txn, "sys:flavour", "myoxus:note");
    let note_children = note.insert(&mut txn, "sys:children", yrs::ArrayPrelim::default());
    note_children.push_back(&mut txn, "p1");
    note_children.push_back(&mut txn, "p2");
    note_children.push_back(&mut txn, "part");

    let p1 = blocks.insert(&mut txn, "p1", yrs::MapPrelim::default());
    p1.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
    let body = if include_mandatory_input {
      "Topic: {{meeting.title}} | {{input.secret_code}}"
    } else {
      "Topic: {{meeting.title}} | Date: {{meeting.date}} | Loc: {{meeting.location}} | Notes: {{meeting.notes}} | Who: {{meeting.participants}}"
    };
    p1.insert(&mut txn, "prop:text", yrs::TextPrelim::new(body));

    let p2 = blocks.insert(&mut txn, "p2", yrs::MapPrelim::default());
    p2.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
    p2.insert(
      &mut txn,
      "prop:text",
      yrs::TextPrelim::new("Organizer: {{meeting.organizer.name}} <{{meeting.organizer.email}}>"),
    );

    let part = blocks.insert(&mut txn, "part", yrs::MapPrelim::default());
    part.insert(&mut txn, "sys:flavour", "myoxus:list");
    part.insert(&mut txn, "prop:type", "bulleted");
    part.insert(
      &mut txn,
      "prop:text",
      yrs::TextPrelim::new("{{participant.name}} ({{participant.role}})"),
    );
    part.insert(
      &mut txn,
      "prop:repeat",
      yrs::Any::Map(Arc::new(std::collections::HashMap::from([
        ("source".to_string(), yrs::Any::String("meeting.participants".into())),
        ("alias".to_string(), yrs::Any::String("participant".into())),
      ]))),
    );
  }
  let snapshot = doc.transact().encode_state_as_update_v1(&yrs::StateVector::default());
  let (created, _) = state
    .doc()
    .create_page_from_snapshot_with_sync_updates(workspace_id, actor_id, Some("Meeting Template".into()), snapshot)
    .await
    .expect("create template page");
  let _ = pool;
  state
    .document_template_service()
    .expect("document_template_service")
    .set_template_state_by_external_id(actor_id, workspace_id, &created.external_id, true)
    .await
    .expect("mark document template");
  (created.id, created.external_id)
}

#[tokio::test]
#[ignore = "requires PostgreSQL (TEST_DATABASE_URL)"]
async fn msa10_05_schedule_meeting_atomicity_idempotency_compensation_and_mail() {
  use myoxus_application::calendar::{
    ScheduleMeetingCommand, ScheduleMeetingProtocolInput, ScheduleMeetingProtocolScheduleInput,
  };
  use myoxus_domain::entities::CalendarProtocolTemplateSource;
  use myoxus_domain::repositories::NativeParticipantInput;
  use myoxus_domain::scheduling::{AdmissionZone, RecurrenceRule, RecurrenceSelector, ScheduleValue};

  let (_router, pool, _auth, state) = helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
  let owner_id = helpers::create_user(&pool, "msa05_owner", false).await;
  let member_id = helpers::create_user(&pool, "msa05_member", false).await;
  let outsider_id = helpers::create_user(&pool, "msa05_outsider", false).await;
  let ws = helpers::create_workspace(&pool, owner_id).await;
  state
    .workspace()
    .seed_root_doc(
      ws,
      owner_id,
      yjs::create_initial_workspace_doc("MSA10-05 Sync Workspace"),
    )
    .await
    .expect("seed workspace root doc");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, created_at) \
     VALUES ($1, $2, 'Collaborator', 'Accepted', now()) ON CONFLICT DO NOTHING",
  )
  .bind(ws)
  .bind(member_id)
  .execute(&pool)
  .await
  .expect("add member");

  let (tpl_doc_id, _tpl_ext) = seed_meeting_protocol_template(&state, &pool, ws, owner_id, false).await;
  let (input_tpl_id, _) = seed_meeting_protocol_template(&state, &pool, ws, owner_id, true).await;

  let scheduling = state
    .meeting_scheduling_service()
    .expect("meeting_scheduling_service wired");

  let occ1: DateTime<Utc> = "2033-06-06T09:00:00Z".parse().unwrap();
  let occ2: DateTime<Utc> = "2033-06-13T09:00:00Z".parse().unwrap();
  let rule = RecurrenceRule {
    selector: RecurrenceSelector::Weekly {
      weekdays: vec![chrono::Weekday::Mon],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::LocalDateTime("2033-06-06T09:00:00".parse().unwrap()),
    end: None,
    zone: AdmissionZone::try_from("UTC".to_owned()).unwrap(),
  };

  // 1. Recurring advance schedule MUST reject templates with mandatory {{input.*}}.
  let bad_schedule_err = scheduling
    .schedule_meeting(
      owner_id,
      ws,
      ScheduleMeetingCommand {
        idempotency_key: format!("msa05-bad-tpl-{}", Uuid::new_v4()),
        title: "Invalid Input Template Series".into(),
        starts_at: occ1,
        ends_at: occ1 + Duration::minutes(45),
        all_day: false,
        location: None,
        tag_id: None,
        description_delta: None,
        all_members: false,
        participants: None,
        recurrence: Some(rule.clone()),
        reminders: Some(vec![]),
        protocol: None,
        protocol_schedule: Some(ScheduleMeetingProtocolScheduleInput {
          lead_minutes: 10080,
          template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: input_tpl_id },
          folder_id: None,
          new_folder_name: None,
          locale: Some("de".into()),
          title_pattern: None,
        }),
      },
    )
    .await
    .expect_err("mandatory {{input.*}} template must be rejected for background advance schedule");
  assert!(matches!(bad_schedule_err, AuthError::InvalidInput(_)));

  // 2. Synchronous idempotent scheduleMeeting with immediate protocol, new folder,
  //    member + external guest, 2 reminders, and 1-week advance schedule.
  let idem_key = format!("msa05-sync-{}", Uuid::new_v4());
  let cmd = ScheduleMeetingCommand {
    idempotency_key: idem_key.clone(),
    title: "Architektur-Sync".into(),
    starts_at: occ1,
    ends_at: occ1 + Duration::minutes(60),
    all_day: false,
    location: Some("Raum A / https://meet.example.test/arch".into()),
    tag_id: None,
    description_delta: Some(serde_json::json!([{ "insert": "Agenda: API & Security\n" }])),
    all_members: false,
    participants: Some(vec![
      NativeParticipantInput {
        user_id: Some(member_id),
        email: None,
        display_name: None,
      },
      NativeParticipantInput {
        user_id: None,
        email: Some("external-guest@example.invalid".into()),
        display_name: Some("Gast Extern".into()),
      },
    ]),
    recurrence: Some(rule.clone()),
    reminders: Some(vec![
      ReminderInput {
        minutes_before: 15,
        channel: "in_app".into(),
      },
      ReminderInput {
        minutes_before: 60,
        channel: "email".into(),
      },
    ]),
    protocol: Some(ScheduleMeetingProtocolInput {
      template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: tpl_doc_id },
      title_override: None,
      folder_id: None,
      new_folder_name: Some("Besprechungsprotokolle".into()),
      locale: Some("de".into()),
      extra_inputs: Default::default(),
      shared_series_protocol: false,
    }),
    protocol_schedule: Some(ScheduleMeetingProtocolScheduleInput {
      lead_minutes: 10080,
      template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: tpl_doc_id },
      folder_id: None,
      new_folder_name: None,
      locale: Some("de".into()),
      title_pattern: None,
    }),
  };

  let scheduled = scheduling
    .schedule_meeting(owner_id, ws, cmd.clone())
    .await
    .expect("schedule_meeting succeeds synchronously");
  let proto_ext = scheduled
    .protocol_external_id
    .clone()
    .expect("protocol_external_id returned");
  let folder_id = scheduled.folder_id.clone().expect("created folder_id returned");
  assert_eq!(scheduled.event.reminders.len(), 2);

  // Verify created protocol doc content: embedded myoxus:event + meeting.* + meeting.participants + DE title.
  let (proto_doc_id, proto_title): (Uuid, Option<String>) =
    sqlx::query_as("SELECT id, title FROM docs WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL")
      .bind(ws)
      .bind(&proto_ext)
      .fetch_one(&pool)
      .await
      .expect("protocol doc row");
  assert_eq!(
    proto_title.as_deref(),
    Some("Protokoll zum Termin Architektur-Sync 06.06.2033")
  );
  let snapshot = state
    .doc()
    .load_full_doc(ws, proto_doc_id)
    .await
    .expect("load snapshot");
  assert!(
    yjs::snapshot_has_event_block(&snapshot, Some(&scheduled.event.id.to_string())).expect("event block check"),
    "protocol snapshot must embed live myoxus:event block pointing to reserved event_id"
  );
  let md = yjs::extract_text_from_yjs(&snapshot)
    .expect("extract markdown")
    .markdown;
  assert!(md.contains("Architektur-Sync"), "meeting.title rendered: {md}");
  assert!(
    md.contains("Raum A / https://meet.example.test/arch"),
    "meeting.location rendered: {md}"
  );
  assert!(
    md.contains("Agenda: API & Security"),
    "meeting.notes extracted from description_delta: {md}"
  );
  assert!(md.contains("Gast Extern"), "meeting.participants rendered: {md}");

  // Verify `minutes_for` link carries occurrence_start = occ1.
  let linked: (Uuid, Option<DateTime<Utc>>) = sqlx::query_as(
    "SELECT source_doc_id, occurrence_start FROM calendar_event_source_links \
     WHERE event_id = $1 AND relation = 'minutes_for'",
  )
  .bind(scheduled.event.id)
  .fetch_one(&pool)
  .await
  .expect("minutes_for link");
  assert_eq!(linked, (proto_doc_id, Some(occ1)));

  // Verify iTIP invitation outbox delivers protocol URL ONLY for member, NEVER for external guest.
  let outbox_rows: Vec<(Uuid, serde_json::Value)> = sqlx::query_as(
    "SELECT id, payload \
       FROM outbox_events \
      WHERE event_type = 'calendar_mail' AND aggregate_id = $1 \
      ORDER BY created_at ASC",
  )
  .bind(scheduled.event.id.to_string())
  .fetch_all(&pool)
  .await
  .expect("calendar_mail outbox");
  assert_eq!(outbox_rows.len(), 2);
  let mail_adapter = Arc::new(
    myoxus_infrastructure::mail::TestMailAdapter::new_with_templates(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../templates/mail"
    ))
    .expect("mail templates"),
  );
  let mail_dispatcher = myoxus_application::calendar::mail::CalendarSchedulingMailDispatcher::new(
    Arc::new(SqlxCalendarRepository::new(pool.clone())),
    Arc::new(myoxus_infrastructure::auth::SqlxAuthStore::from_pool(pool.clone())),
    Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(
      pool.clone(),
      helpers::database_starter_catalog(),
    )),
    mail_adapter.clone(),
    true,
    "Myoxus <noreply@example.test>".into(),
    myoxus_infrastructure::caldav::ical_serializer::calendar_event_to_scheduling,
    myoxus_infrastructure::caldav::ical_serializer::normalize_scheduling_mailbox,
  );
  for (intent_id, mut payload) in outbox_rows {
    payload["intentId"] = serde_json::json!(intent_id);
    let intent = myoxus_application::calendar::mail::CalendarSchedulingMailIntent::from_payload(&payload)
      .expect("decode calendar mail intent");
    mail_dispatcher.dispatch(&intent).await.expect("dispatch invitation");
  }
  let sent_mails = mail_adapter.sent_mails.lock().expect("sent mails").clone();
  assert_eq!(sent_mails.len(), 2, "member + external guest invitations sent");
  let expected_path = format!("/workspace/{ws}/{proto_ext}");
  for sent in &sent_mails {
    if sent.to == "external-guest@example.invalid" {
      assert!(
        !sent.body.contains(&expected_path),
        "external guest must never receive protocol URL in rendered email"
      );
    } else {
      assert!(
        sent.body.contains(&expected_path),
        "workspace member must receive protocol URL in rendered email: {}",
        sent.body
      );
    }
  }

  // Verify occurrence 1 was pre-consumed so next_admission_at points to occ2 - 1 week.
  let sched_readback = scheduling
    .get_protocol_schedule(owner_id, ws, scheduled.event.id)
    .await
    .expect("read protocol schedule")
    .expect("protocol schedule exists");
  assert_eq!(sched_readback.lead_minutes, 10080);
  assert_eq!(sched_readback.folder_id.as_deref(), Some(folder_id.as_str()));
  assert_eq!(sched_readback.next_admission_at, Some(occ2 - Duration::days(7)));
  assert!(sched_readback.blocked_reason.is_none());

  // 3. Idempotent replay with identical key + params returns exact same event & protocol.
  let replay = scheduling
    .schedule_meeting(owner_id, ws, cmd.clone())
    .await
    .expect("idempotent replay succeeds");
  assert_eq!(replay.event.id, scheduled.event.id);
  assert_eq!(replay.protocol_external_id.as_deref(), Some(proto_ext.as_str()));

  // 4. Replay with same key + mutated title fails closed.
  let mut conflicting = cmd.clone();
  conflicting.title = "Mutated Title".into();
  let conflict_err = scheduling
    .schedule_meeting(owner_id, ws, conflicting)
    .await
    .expect_err("conflicting idempotency replay must fail");
  assert!(matches!(conflict_err, AuthError::InvalidInput(_)));

  // 5. Upfront validation (M3): invalid tag_id fails BEFORE creating any doc or folder.
  let docs_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1 AND deleted_at IS NULL")
    .bind(ws)
    .fetch_one(&pool)
    .await
    .expect("docs count before");
  let mut failing = cmd.clone();
  failing.idempotency_key = format!("msa05-badtag-{}", Uuid::new_v4());
  failing.tag_id = Some(Uuid::new_v4()); // non-existent / foreign tag_id
  failing.protocol.as_mut().unwrap().new_folder_name = Some("Never Created Folder".into());
  failing.protocol.as_mut().unwrap().folder_id = None;
  let fail_err = scheduling
    .schedule_meeting(owner_id, ws, failing)
    .await
    .expect_err("invalid tag_id must fail before creating protocol or folder");
  assert!(matches!(fail_err, AuthError::InvalidInput(_)));
  let docs_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1 AND deleted_at IS NULL")
    .bind(ws)
    .fetch_one(&pool)
    .await
    .expect("docs count after");
  assert_eq!(
    docs_after, docs_before,
    "failed scheduleMeeting must not leave any live protocol doc"
  );

  // 5b. Concurrent/duplicate event_id protection (C1): a conflicting non-override
  //     insert_native_event with an already-committed ID must return Conflict
  //     (never silently overwrite the committed row).
  use myoxus_domain::repositories::CalendarRepository;
  let repo = SqlxCalendarRepository::new(pool.clone());
  let dup_err = repo
    .insert_native_event(&myoxus_domain::repositories::NativeEventInput {
      id: Some(scheduled.event.id),
      workspace_id: ws,
      title: Some("Overwrite Attempt".into()),
      description_delta: None,
      location: None,
      starts_at: occ1,
      ends_at: occ1 + Duration::minutes(30),
      all_day: false,
      all_members: false,
      tag_id: None,
      source_doc_id: None,
      source_anchor: None,
      source_relation: None,
      source_occurrence_start: None,
      recurrence_parent_id: None,
      recurrence_ical_id: None,
      imported_recurrence: None,
      recurrence: None,
      actor_id: Some(owner_id),
      participants: None,
      reminders: vec![],
      protocol_schedule: None,
      mark_initial_protocol_occurrence: None,
      schedule_idempotency_meta: None,
    })
    .await
    .expect_err("duplicate non-override insert_native_event must conflict");
  assert!(matches!(
    dup_err,
    myoxus_domain::repositories::RepositoryError::Conflict(_)
  ));
  let preserved_title: Option<String> = sqlx::query_scalar("SELECT title FROM calendar_events WHERE id = $1")
    .bind(scheduled.event.id)
    .fetch_one(&pool)
    .await
    .expect("preserved title");
  assert_eq!(preserved_title.as_deref(), Some("Architektur-Sync"));

  // 5c. Brace-bearing meeting title (H6) + single ongoing shared series protocol (M7):
  //     preserves literal `{{...}}` without double-expanding or failing and links
  //     with `occurrence_start IS NULL`.
  let mut shared_cmd = cmd;
  shared_cmd.idempotency_key = format!("msa05-shared-{}", Uuid::new_v4());
  shared_cmd.title = "Sprint {{Q3}} & {{meeting.date}}".into();
  shared_cmd.protocol_schedule = None;
  {
    let p = shared_cmd.protocol.as_mut().unwrap();
    p.new_folder_name = None;
    p.folder_id = Some(folder_id.clone());
    p.shared_series_protocol = true;
  }
  let shared_res = scheduling
    .schedule_meeting(owner_id, ws, shared_cmd)
    .await
    .expect("brace-bearing title + sharedSeriesProtocol must succeed");
  let shared_ext = shared_res
    .protocol_external_id
    .as_deref()
    .expect("shared protocol external_id");
  let (shared_doc_id, shared_title): (Uuid, Option<String>) =
    sqlx::query_as("SELECT id, title FROM docs WHERE workspace_id = $1 AND external_id = $2 AND deleted_at IS NULL")
      .bind(ws)
      .bind(shared_ext)
      .fetch_one(&pool)
      .await
      .expect("shared protocol doc row");
  assert_eq!(
    shared_title.as_deref(),
    Some("Protokoll zum Termin Sprint {{Q3}} & {{meeting.date}} 06.06.2033"),
    "brace-bearing title must remain literal without failing or double-expanding"
  );
  let shared_occ: Option<DateTime<Utc>> = sqlx::query_scalar(
    "SELECT occurrence_start FROM calendar_event_source_links \
     WHERE event_id = $1 AND source_doc_id = $2 AND relation = 'minutes_for'",
  )
  .bind(shared_res.event.id)
  .bind(shared_doc_id)
  .fetch_one(&pool)
  .await
  .expect("shared minutes_for link");
  assert_eq!(
    shared_occ, None,
    "sharedSeriesProtocol must link with occurrence_start IS NULL"
  );

  // Also ensure outsider_id fails closed before creating any doc.
  let mut outsider_cmd = ScheduleMeetingCommand {
    idempotency_key: format!("msa05-outsider-{}", Uuid::new_v4()),
    title: "Forbidden".into(),
    starts_at: occ1,
    ends_at: occ1 + Duration::minutes(30),
    all_day: false,
    location: None,
    tag_id: None,
    description_delta: None,
    all_members: false,
    participants: Some(vec![NativeParticipantInput {
      user_id: Some(outsider_id),
      email: None,
      display_name: None,
    }]),
    recurrence: None,
    reminders: Some(vec![]),
    protocol: None,
    protocol_schedule: None,
  };
  let outsider_err = scheduling
    .schedule_meeting(owner_id, ws, outsider_cmd.clone())
    .await
    .expect_err("non-member participant must be rejected");
  assert!(matches!(outsider_err, AuthError::ActionForbidden));
  outsider_cmd.participants = None;
  let no_perm_err = scheduling
    .schedule_meeting(outsider_id, ws, outsider_cmd)
    .await
    .expect_err("outsider caller must be rejected");
  assert!(matches!(no_perm_err, AuthError::ActionForbidden));

  cleanup(&pool, ws, owner_id).await;
  for user in [member_id, outsider_id] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(user)
      .execute(&pool)
      .await
      .expect("cleanup extra user");
  }
}

#[tokio::test]
#[ignore = "requires PostgreSQL (TEST_DATABASE_URL)"]
async fn msa10_05_glirulus_calendar_protocol_advance_moves_exdate_pause_split_and_no_recreate() {
  Box::pin(msa10_05_glirulus_calendar_protocol_body()).await;
}

async fn msa10_05_glirulus_calendar_protocol_body() {
  use chrono::Datelike;
  use myoxus_application::calendar::{
    ScheduleMeetingCommand, ScheduleMeetingProtocolInput, ScheduleMeetingProtocolScheduleInput,
  };
  use myoxus_domain::entities::CalendarProtocolTemplateSource;
  use myoxus_domain::repositories::NativeParticipantInput;
  use myoxus_domain::scheduling::{AdmissionZone, RecurrenceRule, RecurrenceSelector, ScheduleValue};

  let (_router, pool, _auth, state) = helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
  let owner_id = helpers::create_user(&pool, "msa05g_owner", false).await;
  let member_id = helpers::create_user(&pool, "msa05g_member", false).await;
  let ws = helpers::create_workspace(&pool, owner_id).await;
  state
    .workspace()
    .seed_root_doc(
      ws,
      owner_id,
      yjs::create_initial_workspace_doc("MSA10-05 Glirulus Workspace"),
    )
    .await
    .expect("seed workspace root doc");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, created_at) \
     VALUES ($1, $2, 'Collaborator', 'Accepted', now()) ON CONFLICT DO NOTHING",
  )
  .bind(ws)
  .bind(member_id)
  .execute(&pool)
  .await
  .expect("add member");

  let (tpl_doc_id, tpl_ext) = seed_meeting_protocol_template(&state, &pool, ws, owner_id, false).await;

  // Build Glirulus runtime with `optional_automations_enabled = false` to prove
  // internal `calendar_protocol` runs even when optional automations are disabled.
  let automation = state
    .workspace_automation_service()
    .expect("workspace_automation_service wired");
  let runtime = Arc::new(
    myoxus_infrastructure::workflow_runtime::GlirulusWorkspaceAutomationRuntime::new(
      pool.clone(),
      automation.native_executor(),
    )
    .with_optional_automations_enabled(false),
  );
  runtime.start().await.expect("start Glirulus worker");
  let scheduler = myoxus_infrastructure::scheduling::PgSchedulingRepository::new(pool.clone(), runtime.clone());

  let scheduling = state.meeting_scheduling_service().expect("meeting_scheduling_service");
  let native = state.native_event_service().expect("native_event_service");

  let occ1: DateTime<Utc> = "2034-07-03T10:00:00Z".parse().unwrap();
  let occ2 = occ1 + Duration::days(7);
  let occ3 = occ1 + Duration::days(14);
  let occ4 = occ1 + Duration::days(21);
  let occ5 = occ1 + Duration::days(28);
  let occ6 = occ1 + Duration::days(35);
  let rule = RecurrenceRule {
    selector: RecurrenceSelector::Weekly {
      weekdays: vec![chrono::Weekday::Mon],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::LocalDateTime("2034-07-03T10:00:00".parse().unwrap()),
    end: None,
    zone: AdmissionZone::try_from("UTC".to_owned()).unwrap(),
  };

  let scheduled = scheduling
    .schedule_meeting(
      owner_id,
      ws,
      ScheduleMeetingCommand {
        idempotency_key: format!("msa05g-{}", Uuid::new_v4()),
        title: "Wochen-Sync".into(),
        starts_at: occ1,
        ends_at: occ1 + Duration::minutes(60),
        all_day: false,
        location: Some("Raum B".into()),
        tag_id: None,
        description_delta: None,
        all_members: false,
        participants: Some(vec![NativeParticipantInput {
          user_id: Some(member_id),
          email: None,
          display_name: None,
        }]),
        recurrence: Some(rule),
        reminders: Some(vec![]),
        protocol: Some(ScheduleMeetingProtocolInput {
          template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: tpl_doc_id },
          title_override: None,
          folder_id: None,
          new_folder_name: None,
          locale: Some("de".into()),
          extra_inputs: Default::default(),
          shared_series_protocol: false,
        }),
        protocol_schedule: Some(ScheduleMeetingProtocolScheduleInput {
          lead_minutes: 10080, // 1 week
          template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: tpl_doc_id },
          folder_id: None,
          new_folder_name: None,
          locale: Some("de".into()),
          title_pattern: None,
        }),
      },
    )
    .await
    .expect("schedule weekly series");
  let master_id = scheduled.event.id;

  // Helper to wait for a Glirulus `calendar_protocol` run to reach `succeeded`.
  async fn wait_protocol_runs(pool: &PgPool, workspace_id: Uuid, expected_succeeded: i64) {
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(15);
    loop {
      let count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM workspace_automation_runs \
          WHERE workspace_id = $1 AND origin_kind = 'calendar_protocol' AND status = 'succeeded'",
      )
      .bind(workspace_id)
      .fetch_one(pool)
      .await
      .expect("count succeeded runs");
      if count >= expected_succeeded {
        return;
      }
      if tokio::time::Instant::now() >= deadline {
        let rows: Vec<(String, Option<String>)> = sqlx::query_as(
          "SELECT status, error_message FROM workspace_automation_runs \
            WHERE workspace_id = $1 AND origin_kind = 'calendar_protocol'",
        )
        .bind(workspace_id)
        .fetch_all(pool)
        .await
        .unwrap_or_default();
        panic!("timed out waiting for {expected_succeeded} succeeded calendar_protocol runs; current={rows:?}");
      }
      tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
  }

  // 1. Advance admission for occ2 at `occ2 - 1w` -> Glirulus creates occ2 protocol + notifications.
  let report = scheduler
    .dispatch_due(occ2 - Duration::days(7), 50)
    .await
    .expect("dispatch occ2");
  assert!(report.admitted >= 1, "occ2 must be admitted at occ2 - 1w");
  wait_protocol_runs(&pool, ws, 1).await;

  let occ2_doc_id: Uuid = sqlx::query_scalar(
    "SELECT source_doc_id FROM calendar_event_source_links \
      WHERE event_id = $1 AND relation = 'minutes_for' AND occurrence_start = $2",
  )
  .bind(master_id)
  .bind(occ2)
  .fetch_one(&pool)
  .await
  .expect("occ2 minutes_for link");
  let occ2_title: String = sqlx::query_scalar("SELECT title FROM docs WHERE id = $1")
    .bind(occ2_doc_id)
    .fetch_one(&pool)
    .await
    .expect("occ2 doc title");
  assert_eq!(occ2_title, "Protokoll zum Termin Wochen-Sync 10.07.2034");

  // Verify idempotent `calendar_protocol_ready` notifications for both owner and member.
  let notif_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM notifications \
      WHERE notification_type = 'calendar_protocol_ready' \
        AND payload->>'workspaceId' = $1 \
        AND user_id IN ($2, $3)",
  )
  .bind(ws.to_string())
  .bind(owner_id)
  .bind(member_id)
  .fetch_one(&pool)
  .await
  .expect("count calendar_protocol_ready notifications");
  assert_eq!(
    notif_count, 2,
    "both active participants must receive calendar_protocol_ready"
  );

  // 2. Deleted-protocol non-recreation: delete occ2 protocol & dispatch again -> never recreated.
  state
    .doc()
    .trash_page(ws, occ2_doc_id, owner_id)
    .await
    .expect("trash occ2 protocol");
  let _ = scheduler
    .dispatch_due(occ2 - Duration::days(6), 50)
    .await
    .expect("re-dispatch after delete");
  let runs_after_delete: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM workspace_automation_runs \
      WHERE workspace_id = $1 AND origin_kind = 'calendar_protocol'",
  )
  .bind(ws)
  .fetch_one(&pool)
  .await
  .expect("count workspace runs after delete");
  assert_eq!(runs_after_delete, 1, "deleted protocol must never be recreated");

  // 3. RECURRENCE-ID move on occ3: move occ3 2 days later with overridden title.
  let occ3_moved = occ3 + Duration::days(2);
  native
    .update(
      master_id,
      ws,
      owner_id,
      UpdateScope::This { instance_start: occ3 },
      NativeEventUpdate {
        title: Some(Some("Wochen-Sync (Verschoben)".into())),
        starts_at: Some(occ3_moved),
        ends_at: Some(occ3_moved + Duration::minutes(60)),
        ..Default::default()
      },
    )
    .await
    .expect("move occ3");
  let sched_after_move = scheduling
    .get_protocol_schedule(owner_id, ws, master_id)
    .await
    .expect("schedule after move")
    .expect("schedule present");
  assert_eq!(
    sched_after_move.next_admission_at,
    Some(occ3_moved - Duration::days(7)),
    "moved occurrence must shift next_admission_at to moved_start - lead_minutes"
  );
  let report_occ3 = scheduler
    .dispatch_due(occ3_moved - Duration::days(7), 50)
    .await
    .expect("dispatch moved occ3");
  assert!(report_occ3.admitted >= 1);
  wait_protocol_runs(&pool, ws, 2).await;
  let occ3_doc_id: Uuid = sqlx::query_scalar(
    "SELECT source_doc_id FROM calendar_event_source_links \
      WHERE event_id = $1 AND relation = 'minutes_for' AND occurrence_start = $2",
  )
  .bind(master_id)
  .bind(occ3)
  .fetch_one(&pool)
  .await
  .expect("occ3 minutes_for link");
  let occ3_title: String = sqlx::query_scalar("SELECT title FROM docs WHERE id = $1")
    .bind(occ3_doc_id)
    .fetch_one(&pool)
    .await
    .expect("occ3 doc title");
  assert_eq!(
    occ3_title, "Protokoll zum Termin Wochen-Sync (Verschoben) 19.07.2034",
    "moved occurrence must use overridden title & moved date"
  );

  // 4. EXDATE skip: delete occ4 -> cursor skips directly to occ5!
  native
    .delete(master_id, ws, owner_id, DeleteScope::This { instance_start: occ4 })
    .await
    .expect("delete occ4");
  let sched_after_exdate = scheduling
    .get_protocol_schedule(owner_id, ws, master_id)
    .await
    .expect("schedule after exdate")
    .expect("schedule present");
  assert_eq!(
    sched_after_exdate.next_admission_at,
    Some(occ5 - Duration::days(7)),
    "EXDATE-cancelled occ4 must be skipped"
  );

  // 5. Pause -> no admission while paused; Resume -> no backfill of paused window.
  let timing_before_pause = state
    .calendar()
    .expect("calendar svc")
    .recurrence(master_id)
    .await
    .expect("timing")
    .expect("timing exists");
  native
    .control_recurrence(
      master_id,
      ws,
      owner_id,
      timing_before_pause.revision,
      myoxus_domain::scheduling::calendar::CalendarTimingChange::Pause,
    )
    .await
    .expect("pause series");
  let _ = scheduler.dispatch_due(occ5, 50).await.expect("dispatch while paused");
  let runs_while_paused: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM workspace_automation_runs \
      WHERE workspace_id = $1 AND origin_kind = 'calendar_protocol'",
  )
  .bind(ws)
  .fetch_one(&pool)
  .await
  .expect("count runs while paused");
  assert_eq!(runs_while_paused, 2, "paused series must not admit protocols");
  let timing_paused = state
    .calendar()
    .expect("calendar svc")
    .recurrence(master_id)
    .await
    .expect("timing paused")
    .expect("timing exists");
  native
    .control_recurrence(
      master_id,
      ws,
      owner_id,
      timing_paused.revision,
      myoxus_domain::scheduling::calendar::CalendarTimingChange::Resume,
    )
    .await
    .expect("resume series");

  // 6. ThisAndFuture split at occ6 -> tail inherits protocol schedule cleanly!
  let tail = native
    .update(
      master_id,
      ws,
      owner_id,
      UpdateScope::ThisAndFuture { instance_start: occ6 },
      NativeEventUpdate {
        title: Some(Some("Wochen-Sync V2".into())),
        ..Default::default()
      },
    )
    .await
    .expect("ThisAndFuture split");
  let tail_schedule = scheduling
    .get_protocol_schedule(owner_id, ws, tail.id)
    .await
    .expect("tail schedule")
    .expect("tail must inherit protocol schedule on ThisAndFuture split");
  assert_eq!(tail_schedule.lead_minutes, 10080);
  assert_eq!(tail_schedule.next_admission_at, Some(occ6 - Duration::days(7)));

  // 6b. Adopting an existing historical recurring series (H5) must NEVER backfill
  //     past occurrences: next_admission_at starts at the first upcoming slot.
  let hist_start = (Utc::now() - Duration::days(21))
    .date_naive()
    .and_hms_opt(10, 0, 0)
    .unwrap()
    .and_utc();
  let hist_rule = RecurrenceRule {
    selector: RecurrenceSelector::Weekly {
      weekdays: vec![hist_start.weekday()],
    },
    interval: std::num::NonZeroU32::new(1).unwrap(),
    start: ScheduleValue::LocalDateTime(hist_start.naive_utc()),
    end: None,
    zone: AdmissionZone::try_from("UTC".to_owned()).unwrap(),
  };
  let hist_event = native
    .create(
      ws,
      owner_id,
      myoxus_application::calendar::NativeCreateInput {
        id: None,
        imported_recurrence: None,
        recurrence: Some(hist_rule),
        title: Some("Historical Weekly".into()),
        description_delta: None,
        location: None,
        starts_at: hist_start,
        ends_at: hist_start + Duration::minutes(60),
        all_day: false,
        all_members: false,
        tag_id: None,
        source_doc_id: None,
        source_anchor: None,
        source_relation: None,
        source_occurrence_start: None,
        participants: None,
        reminders: Some(vec![]),
      },
    )
    .await
    .expect("create historical weekly");
  scheduling
    .configure_event_protocol_schedule(
      owner_id,
      ws,
      myoxus_application::calendar::ConfigureEventProtocolScheduleCommand {
        event_id: hist_event.id,
        schedule: Some(ScheduleMeetingProtocolScheduleInput {
          lead_minutes: 60,
          template_source: CalendarProtocolTemplateSource::WorkspaceDoc { doc_id: tpl_doc_id },
          folder_id: None,
          new_folder_name: None,
          locale: Some("de".into()),
          title_pattern: Some("Protokoll {{title}} ({{date}})".into()),
        }),
      },
    )
    .await
    .expect("configure schedule on historical series");
  let hist_sched = scheduling
    .get_protocol_schedule(owner_id, ws, hist_event.id)
    .await
    .expect("read historical schedule")
    .expect("historical schedule present");
  assert!(
    hist_sched
      .next_admission_at
      .is_some_and(|at| at >= Utc::now() - Duration::minutes(120)),
    "adopting historical series must skip past occurrences instead of backfilling: {:?}",
    hist_sched.next_admission_at
  );

  // 7. Revoked template -> blocked_reason recorded WITHOUT consuming occ6 slot!
  state
    .document_template_service()
    .expect("document_template_service")
    .set_template_state_by_external_id(owner_id, ws, &tpl_ext, false)
    .await
    .expect("unmark template");
  let report_blocked = scheduler
    .dispatch_due(occ6 - Duration::days(7), 50)
    .await
    .expect("dispatch with revoked template");
  assert!(report_blocked.blocked >= 1);
  let tail_blocked = scheduling
    .get_protocol_schedule(owner_id, ws, tail.id)
    .await
    .expect("tail blocked schedule")
    .expect("tail schedule present");
  assert_eq!(
    tail_blocked.blocked_reason.as_deref(),
    Some("calendarProtocolTemplateUnavailable")
  );
  let consumed_occ6: i64 =
    sqlx::query_scalar("SELECT COUNT(*) FROM scheduling_occurrences WHERE schedule_id = $1 AND nominal_due_at = $2")
      .bind(tail_blocked.id)
      .bind(occ6)
      .fetch_one(&pool)
      .await
      .expect("count occ6 receipts");
  assert_eq!(
    consumed_occ6, 0,
    "blocked admission must NOT consume the occurrence slot"
  );

  // 7b. Permanent template deletion (`ON DELETE SET NULL`, H4): readback still
  //     succeeds cleanly with `template_doc_id = None` and `blocked_reason` intact.
  sqlx::query("DELETE FROM docs WHERE id = $1")
    .bind(tpl_doc_id)
    .execute(&pool)
    .await
    .expect("permanently delete template doc");
  let tail_after_perm_delete = scheduling
    .get_protocol_schedule(owner_id, ws, tail.id)
    .await
    .expect("readback must succeed after ON DELETE SET NULL")
    .expect("schedule row remains present");
  assert_eq!(tail_after_perm_delete.template_doc_id, None);
  assert_eq!(tail_after_perm_delete.template_doc_external_id, None);
  assert_eq!(
    tail_after_perm_delete.blocked_reason.as_deref(),
    Some("calendarProtocolTemplateUnavailable")
  );

  runtime
    .shutdown(std::time::Duration::from_secs(5))
    .await
    .expect("shutdown Glirulus worker");
  cleanup(&pool, ws, owner_id).await;
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(member_id)
    .execute(&pool)
    .await
    .expect("cleanup member");
}
