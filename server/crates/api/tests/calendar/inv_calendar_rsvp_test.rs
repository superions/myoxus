//! Invariant tests for P90-CAL-H RSVP, free/busy, and iMIP token logic.
//!
//! Tested invariants:
//!   INV-CAL-H-01: update_rsvp changes the participant's response_status in DB.
//!   INV-CAL-H-02: free_busy returns instances that overlap the query window.
//!   INV-CAL-H-03: iMIP token sign + verify roundtrip succeeds; tampered token fails.
use crate::helpers;

use std::sync::Arc;

use chrono::{Duration, Utc};
use uuid::Uuid;

use myoxus_application::calendar::{CalendarService, RsvpStatus};
use myoxus_infrastructure::calendar::SqlxCalendarRepository;
use sqlx::PgPool;

// ── Seed helpers ──────────────────────────────────────────────────────────────

/// Returns (user_id, account_id, event_id, participant_id).
async fn seed_event_with_participant(pool: &PgPool) -> (Uuid, Uuid, Uuid, Uuid) {
  let user_id = Uuid::new_v4();
  let account_id = Uuid::new_v4();
  let event_id = Uuid::new_v4();
  let participant_id = Uuid::new_v4();
  let email = format!("rsvp-{}@example.test", user_id);

  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_id)
    .bind(&email)
    .bind("RSVP User")
    .execute(pool)
    .await
    .expect("seed user");

  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config) VALUES ($1, $2, $3, $4, '{}'::jsonb)",
  )
  .bind(account_id)
  .bind(user_id)
  .bind("caldav")
  .bind(format!("acc-{}", user_id))
  .execute(pool)
  .await
  .expect("seed calendar account");

  sqlx::query(
    "INSERT INTO calendar_events (id, account_id, remote_event_id, starts_at, ends_at, title, payload)
     VALUES ($1, $2, $3, $4, $5, $6, '{}'::jsonb)",
  )
  .bind(event_id)
  .bind(account_id)
  .bind(format!("evt-{}", event_id))
  .bind(Utc::now() + Duration::hours(1))
  .bind(Utc::now() + Duration::hours(2))
  .bind("RSVP Test Event")
  .execute(pool)
  .await
  .expect("seed calendar event");

  sqlx::query(
    "INSERT INTO calendar_event_participants (id, event_id, user_id, email, response_status)
     VALUES ($1, $2, $3, $4, 'needsAction')",
  )
  .bind(participant_id)
  .bind(event_id)
  .bind(user_id)
  .bind(&email)
  .execute(pool)
  .await
  .expect("seed participant");

  (user_id, account_id, event_id, participant_id)
}

async fn cleanup_event(pool: &PgPool, user_id: Uuid, event_id: Uuid) {
  sqlx::query("DELETE FROM calendar_event_participants WHERE event_id = $1")
    .bind(event_id)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM calendar_events WHERE id = $1")
    .bind(event_id)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM calendar_accounts WHERE user_id = $1")
    .bind(user_id)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(pool)
    .await
    .ok();
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// INV-CAL-H-01: update_rsvp persists the new response_status in the DB.
///
/// After calling CalendarService::update_rsvp with RsvpStatus::Accepted,
/// the participant row must show response_status = 'ACCEPTED'.
#[tokio::test]
async fn inv_cal_h01_update_rsvp_changes_partstat() {
  let pool = helpers::setup_pool().await;
  let (user_id, _account_id, event_id, _participant_id) = seed_event_with_participant(&pool).await;

  let repo = Arc::new(SqlxCalendarRepository::new(pool.clone()));
  let svc = CalendarService::new(repo);

  svc
    .update_rsvp(event_id, user_id, RsvpStatus::Accepted)
    .await
    .expect("update_rsvp must succeed");

  let row: (String,) =
    sqlx::query_as("SELECT response_status FROM calendar_event_participants WHERE event_id = $1 AND user_id = $2")
      .bind(event_id)
      .bind(user_id)
      .fetch_one(&pool)
      .await
      .expect("participant row must exist");

  assert_eq!(row.0, "ACCEPTED", "response_status must be ACCEPTED after update_rsvp");

  cleanup_event(&pool, user_id, event_id).await;
}

/// INV-CAL-H-02: free_busy returns calendar event instances within query window.
///
/// An event instance overlapping [from, to) must appear in the free/busy result.
#[tokio::test]
async fn inv_cal_h02_freebusy_returns_busy_instances() {
  let pool = helpers::setup_pool().await;

  let workspace_id = Uuid::new_v4();
  let user_id = Uuid::new_v4();
  let account_id = Uuid::new_v4();
  let event_id = Uuid::new_v4();
  let instance_id = Uuid::new_v4();
  let email = format!("freebusy-{}@example.test", user_id);

  let from = Utc::now() + Duration::hours(1);
  let to = from + Duration::hours(4);
  let inst_start = from + Duration::minutes(30);
  let inst_end = inst_start + Duration::hours(1);

  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_id)
    .bind(&email)
    .bind("FB User")
    .execute(&pool)
    .await
    .expect("seed user");

  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, $3, false)")
    .bind(workspace_id)
    .bind(user_id)
    .bind("FB Workspace")
    .execute(&pool)
    .await
    .expect("seed workspace");

  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config) VALUES ($1, $2, $3, $4, '{}'::jsonb)",
  )
  .bind(account_id).bind(user_id).bind("caldav").bind(format!("acc-{}", user_id))
  .execute(&pool).await.expect("seed account");

  sqlx::query(
    "INSERT INTO calendar_events (id, account_id, workspace_id, remote_event_id, starts_at, ends_at, title, payload)
     VALUES ($1, $2, $3, $4, $5, $6, $7, '{}'::jsonb)",
  )
  .bind(event_id)
  .bind(account_id)
  .bind(workspace_id)
  .bind(format!("evt-{}", event_id))
  .bind(inst_start)
  .bind(inst_end)
  .bind("FB Event")
  .execute(&pool)
  .await
  .expect("seed event");

  sqlx::query(
    "INSERT INTO calendar_event_instances (id, event_id, starts_at, ends_at, instance_start, instance_end)
     VALUES ($1, $2, $3, $4, $5, $6)",
  )
  .bind(instance_id)
  .bind(event_id)
  .bind(inst_start)
  .bind(inst_end)
  .bind(inst_start)
  .bind(inst_end)
  .execute(&pool)
  .await
  .expect("seed instance");

  let repo = Arc::new(SqlxCalendarRepository::new(pool.clone()));
  let svc = CalendarService::new(repo);

  let instances = svc
    .free_busy(workspace_id, from, to)
    .await
    .expect("free_busy must succeed");

  assert!(
    instances.iter().any(|i| i.id == instance_id),
    "busy instance must appear in free_busy result"
  );

  // Cleanup (reverse order of FK deps)
  sqlx::query("DELETE FROM calendar_event_instances WHERE id = $1")
    .bind(instance_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM calendar_events WHERE id = $1")
    .bind(event_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM calendar_accounts WHERE id = $1")
    .bind(account_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .execute(&pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_id)
    .execute(&pool)
    .await
    .ok();
}

/// INV-CAL-H-03: iMIP RSVP token sign+verify roundtrip; tampered token rejected.
///
/// A freshly signed token must decode to the original (event_id, user_id, status).
/// A token with a modified payload must not verify.
#[test]
fn inv_cal_h03_imip_token_roundtrip_and_tamper_rejection() {
  use myoxus_api::handlers::calendar::{imip_sign_token, imip_verify_token};

  let event_id = Uuid::new_v4();
  let user_id = Uuid::new_v4();
  let status = "accepted";
  let secret = "test-secret-key";
  let expires_ts = (Utc::now() + Duration::days(30)).timestamp();

  let token = imip_sign_token(event_id, user_id, status, expires_ts, secret);
  let result = imip_verify_token(&token, secret);

  assert!(result.is_some(), "valid token must verify");
  let (ev, us, st) = result.unwrap();
  assert_eq!(ev, event_id, "event_id must round-trip");
  assert_eq!(us, user_id, "user_id must round-trip");
  assert_eq!(st, status, "status must round-trip");

  // Tampered token: flip one character in the base64
  let mut tampered = token.clone();
  let bad_char = if tampered.ends_with('A') { 'B' } else { 'A' };
  tampered.pop();
  tampered.push(bad_char);
  assert!(
    imip_verify_token(&tampered, secret).is_none(),
    "tampered token must be rejected"
  );
}

/// MSA10-03: standalone `CalendarAvailabilityService` combines current-workspace,
/// anonymized other-workspace, and opted-in (`workspace_id IS NULL`) external
/// busy blocks, excludes `share_free_busy = false` accounts and `TRANSPARENT`
/// events, reports honest per-member coverage, and computes deterministic slot
/// suggestions honoring `exclude_event_id`.
#[tokio::test]
async fn msa10_03_availability_combines_sources_anonymizes_and_suggests_slots() {
  use myoxus_application::calendar::{CalendarAvailabilityService, SchedulingAvailabilityRequest};
  use myoxus_domain::repositories::{AvailabilityBusySource, AvailabilityCoverage};

  let pool = helpers::setup_pool().await;

  let ws_main = Uuid::new_v4();
  let ws_other = Uuid::new_v4();
  let owner_a = Uuid::new_v4();
  let member_b = Uuid::new_v4();
  let member_c = Uuid::new_v4();

  for (uid, name) in [(owner_a, "Owner A"), (member_b, "Member B"), (member_c, "Member C")] {
    sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
      .bind(uid)
      .bind(format!("avail-{uid}@example.test"))
      .bind(name)
      .execute(&pool)
      .await
      .expect("seed user");
  }

  // Main workspace: owner_a (owner), member_b + member_c (accepted collaborators)
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'Main WS', false)")
    .bind(ws_main)
    .bind(owner_a)
    .execute(&pool)
    .await
    .expect("seed main workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
     VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(ws_main)
  .bind(owner_a)
  .execute(&pool)
  .await
  .expect("seed main workspace owner membership");
  for member in [member_b, member_c] {
    helpers::add_workspace_member(&pool, ws_main, member).await;
  }

  // Second active workspace where member_b is owner (owner_a is NOT a member)
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'Secret WS', false)")
    .bind(ws_other)
    .bind(member_b)
    .execute(&pool)
    .await
    .expect("seed other workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
     VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(ws_other)
  .bind(member_b)
  .execute(&pool)
  .await
  .expect("seed other workspace owner membership");

  // Monday 2032-06-07 08:00..18:00 UTC
  let from: chrono::DateTime<Utc> = "2032-06-07T08:00:00Z".parse().unwrap();
  let to: chrono::DateTime<Utc> = "2032-06-07T18:00:00Z".parse().unwrap();

  // Source 1: current-workspace event (09:00..10:00) for owner_a + member_b; member_c declined!
  let event_ws = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, workspace_id, starts_at, ends_at, title, all_members, payload) \
     VALUES ($1, 'native', $2, $3, $4, 'Reschedulable Sync', false, '{}'::jsonb)",
  )
  .bind(event_ws)
  .bind(ws_main)
  .bind("2032-06-07T09:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-06-07T10:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed ws event");

  for (uid, status, org) in [
    (owner_a, "accepted", true),
    (member_b, "accepted", false),
    (member_c, "declined", false),
  ] {
    sqlx::query(
      "INSERT INTO calendar_event_participants (id, event_id, user_id, email, response_status, is_organizer) \
       VALUES ($1, $2, $3, $4, $5, $6)",
    )
    .bind(Uuid::new_v4())
    .bind(event_ws)
    .bind(uid)
    .bind(format!("avail-{uid}@example.test"))
    .bind(status)
    .bind(org)
    .execute(&pool)
    .await
    .expect("seed ws participant");
  }

  // Source 2: native event in ws_other (08:00..09:00) where member_b participates (all_members=true)
  let event_other = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, workspace_id, starts_at, ends_at, title, all_members, payload) \
     VALUES ($1, 'native', $2, $3, $4, 'Secret Board Prep', true, '{\"status\":\"tentative\"}'::jsonb)",
  )
  .bind(event_other)
  .bind(ws_other)
  .bind("2032-06-07T08:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-06-07T09:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed other ws event");

  // Source 3: member_b opted-in personal external account (workspace_id IS NULL, share_free_busy = true)
  let acc_b = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config, share_free_busy) \
     VALUES ($1, $2, 'caldav', $3, '{}'::jsonb, true)",
  )
  .bind(acc_b)
  .bind(member_b)
  .bind(format!("acc-b-{acc_b}"))
  .execute(&pool)
  .await
  .expect("seed shared external account");

  let ext_busy_b = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, account_id, workspace_id, remote_event_id, starts_at, ends_at, title, payload) \
     VALUES ($1, 'external', $2, NULL, $3, $4, $5, 'Private Doctor', '{\"transp\":\"OPAQUE\"}'::jsonb)",
  )
  .bind(ext_busy_b)
  .bind(acc_b)
  .bind(format!("ext-busy-{ext_busy_b}"))
  .bind("2032-06-07T10:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-06-07T11:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed external opaque event");

  // Transparent event on the same opted-in account MUST be ignored
  let ext_free_b = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, account_id, workspace_id, remote_event_id, starts_at, ends_at, title, payload) \
     VALUES ($1, 'external', $2, NULL, $3, $4, $5, 'Free Birthday', '{\"transp\":\"TRANSPARENT\"}'::jsonb)",
  )
  .bind(ext_free_b)
  .bind(acc_b)
  .bind(format!("ext-free-{ext_free_b}"))
  .bind("2032-06-07T11:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-06-07T12:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed external transparent event");

  // member_c has a private external account (share_free_busy = false) -> must be excluded!
  let acc_c = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config, share_free_busy) \
     VALUES ($1, $2, 'google', $3, '{}'::jsonb, false)",
  )
  .bind(acc_c)
  .bind(member_c)
  .bind(format!("acc-c-{acc_c}"))
  .execute(&pool)
  .await
  .expect("seed private external account");

  let ext_priv_c = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, account_id, workspace_id, remote_event_id, starts_at, ends_at, title, payload) \
     VALUES ($1, 'external', $2, NULL, $3, $4, $5, 'Private Therapy', '{}'::jsonb)",
  )
  .bind(ext_priv_c)
  .bind(acc_c)
  .bind(format!("ext-priv-{ext_priv_c}"))
  .bind("2032-06-07T11:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-06-07T12:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed private external event");

  let svc = CalendarAvailabilityService::new(Arc::new(SqlxCalendarRepository::new(pool.clone())));
  let res = svc
    .query(SchedulingAvailabilityRequest {
      workspace_id: ws_main,
      user_ids: vec![owner_a, member_b, member_c],
      all_members: false,
      from,
      to,
      exclude_event_id: None,
      duration_minutes: Some(60),
      timezone: Some("UTC".into()),
      working_hours_start_minute: Some(8 * 60),
      working_hours_end_minute: Some(18 * 60),
      include_weekends: false,
      max_suggestions: Some(3),
    })
    .await
    .expect("availability query succeeds");

  assert_eq!(res.members.len(), 3);
  assert_eq!(res.truncated_members_count, 0);

  // owner_a: MYOXUS_ONLY_NO_EXTERNAL, 1 WorkspaceEvent with title & event_id
  let a = &res.members[0];
  assert_eq!(a.coverage, AvailabilityCoverage::MyoxusOnlyNoExternal);
  assert_eq!(a.busy_blocks.len(), 1);
  assert_eq!(a.busy_blocks[0].source_kind, AvailabilityBusySource::WorkspaceEvent);
  assert_eq!(a.busy_blocks[0].title.as_deref(), Some("Reschedulable Sync"));
  assert_eq!(a.busy_blocks[0].event_id, Some(event_ws));

  // member_b: MYOXUS_AND_EXTERNAL, 3 blocks (OtherWorkspace 08-09, WorkspaceEvent 09-10, ExternalCalendar 10-11)
  let b = &res.members[1];
  assert_eq!(b.coverage, AvailabilityCoverage::MyoxusAndExternal);
  assert_eq!(
    b.busy_blocks.len(),
    3,
    "transparent event must be ignored: {:?}",
    b.busy_blocks
  );
  assert_eq!(b.busy_blocks[0].source_kind, AvailabilityBusySource::OtherWorkspace);
  assert_eq!(b.busy_blocks[0].title, None);
  assert_eq!(b.busy_blocks[0].event_id, None);
  assert!(b.busy_blocks[0].tentative);
  assert_eq!(b.busy_blocks[1].source_kind, AvailabilityBusySource::WorkspaceEvent);
  assert_eq!(b.busy_blocks[1].title.as_deref(), Some("Reschedulable Sync"));
  assert_eq!(b.busy_blocks[2].source_kind, AvailabilityBusySource::ExternalCalendar);
  assert_eq!(b.busy_blocks[2].title, None);
  assert_eq!(b.busy_blocks[2].event_id, None);

  // member_c: MYOXUS_ONLY_EXTERNAL_PRIVATE, 0 blocks (declined ws event + private external excluded)
  let c = &res.members[2];
  assert_eq!(c.coverage, AvailabilityCoverage::MyoxusOnlyExternalPrivate);
  assert!(
    c.busy_blocks.is_empty(),
    "declined & private external events must be excluded"
  );

  // First conflict-free 60m slot is 11:00..12:00 UTC (08-11 blocked by member_b across all 3 sources)
  assert_eq!(res.suggested_slots.len(), 3);
  assert_eq!(
    res.suggested_slots[0].start,
    "2032-06-07T11:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap()
  );
  assert_eq!(
    res.suggested_slots[0].end,
    "2032-06-07T12:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap()
  );
  assert_eq!(res.suggested_slots[0].available_count, 3);
  assert!(res.suggested_slots[0].conflicting_user_ids.is_empty());

  // Excluding `event_ws` when rescheduling opens 09:00..10:00 UTC immediately!
  let res_reschedule = svc
    .query(SchedulingAvailabilityRequest {
      workspace_id: ws_main,
      user_ids: vec![owner_a, member_b, member_c],
      all_members: false,
      from,
      to,
      exclude_event_id: Some(event_ws),
      duration_minutes: Some(60),
      timezone: Some("UTC".into()),
      working_hours_start_minute: Some(8 * 60),
      working_hours_end_minute: Some(18 * 60),
      include_weekends: false,
      max_suggestions: Some(2),
    })
    .await
    .expect("reschedule availability succeeds");
  assert_eq!(
    res_reschedule.suggested_slots[0].start,
    "2032-06-07T09:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap()
  );

  // Cleanup in reverse FK order
  for eid in [ext_busy_b, ext_free_b, ext_priv_c, event_other, event_ws] {
    sqlx::query("DELETE FROM calendar_events WHERE id = $1")
      .bind(eid)
      .execute(&pool)
      .await
      .expect("cleanup event");
  }
  for aid in [acc_b, acc_c] {
    sqlx::query("DELETE FROM calendar_accounts WHERE id = $1")
      .bind(aid)
      .execute(&pool)
      .await
      .expect("cleanup account");
  }
  for wid in [ws_main, ws_other] {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(wid)
      .execute(&pool)
      .await
      .expect("cleanup workspace");
  }
  for uid in [owner_a, member_b, member_c] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(uid)
      .execute(&pool)
      .await
      .expect("cleanup user");
  }
}
