// SPDX-License-Identifier: AGPL-3.0-or-later
//! P92-CAL-FIX-C-03 — Security invariant tests for calendar mutations.
//!
//! # Invariants tested
//!
//! * INV-CAL-SEC01: `updateCalendarEventRsvp` requires the caller to be a
//!   participant or member of the workspace that owns the event.  A user who
//!   does not own or share the event must receive an error.
//! * INV-CAL-SEC02: `updateCalendarEventInstance` requires workspace
//!   membership.  A foreign user must receive an error.
//! * INV-CAL-SEC03: `deleteCalendarEventInstance` requires workspace
//!   membership.  A foreign user must receive an error.
//!
//! # Status
//!
//! Ownership checks implemented in P92-CAL-FIX-B-04. Tests are green.

use crate::helpers;

use std::sync::Arc;

use axum::{body::Body, http::Request};
use chrono::{Duration, Utc};
use http_body_util::BodyExt;
use serde_json::{Value, json};
use tower::ServiceExt;
use uuid::Uuid;

use myoxus_api::{build_router_for_integration_tests as build_router, config::AppConfig, state::ApiState};
use myoxus_application::admin::{AdminService, InMemoryAdminStore};
use myoxus_application::auth::{AuthService, AuthStore, AuthUser, InMemoryAuthStore, NewSession};
use myoxus_application::calendar::CalendarService;
use myoxus_application::doc::{DocService, PanicDocStore};
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::workspace::WorkspaceService;
use myoxus_infrastructure::calendar::SqlxCalendarRepository;
use myoxus_infrastructure::mail::LogMailAdapter;

use helpers::DummyStorage;

// ── App factory ──────────────────────────────────────────────────────────────

async fn setup_test_app(pool: sqlx::PgPool) -> (axum::Router, Arc<InMemoryAuthStore>) {
  let config = AppConfig::load().expect("AppConfig must load");
  let auth_store = Arc::new(InMemoryAuthStore::default());
  let storage = Arc::new(DummyStorage);
  let auth_service = AuthService::new(
    auth_store.clone(),
    Arc::new(LogMailAdapter),
    storage.clone(),
    3600,
    3600,
  );
  let workspace_service = WorkspaceService::new(auth_store.clone());
  let admin_service = AdminService::new(Arc::new(InMemoryAdminStore));
  let doc_service = DocService::new(Arc::new(PanicDocStore));
  let blob_service = Arc::new(BlobService::new(
    Arc::new(myoxus_infrastructure::blob::SqlxBlobStore::new(
      sqlx::PgPool::connect_lazy("postgres://localhost").expect("lazy pool"),
    )),
    storage.clone(),
    "test-sign-key".to_string(),
  ));

  let state = Arc::new(
    ApiState::with_services(
      config,
      auth_service,
      workspace_service,
      admin_service,
      doc_service,
      blob_service,
      storage,
    )
    .with_calendar_service(Arc::new(CalendarService::new(Arc::new(SqlxCalendarRepository::new(
      pool,
    ))))),
  );

  (build_router((*state).clone()), auth_store)
}

// ── Session factory ───────────────────────────────────────────────────────────

async fn create_session(store: &InMemoryAuthStore, email: &str) -> (Uuid, Uuid) {
  let user_id = Uuid::new_v4();
  store.insert_user(AuthUser {
    id: user_id,
    email: email.to_string(),
    name: Some(email.to_string()),
    avatar_url: None,
    password_hash: Some("hash".to_string()),
    is_admin: false,
    disabled: false,
    email_verified_at: Some(Utc::now()),
    registered: true,
  });
  let session = store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id,
      csrf_token: "csrf".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: Utc::now() + Duration::hours(1),
      refresh_after: Utc::now() + Duration::minutes(30),
      created_at: Utc::now(),
    })
    .await
    .expect("session creation must succeed");
  (user_id, session.id)
}

// ── GraphQL helper ────────────────────────────────────────────────────────────

async fn graphql(app: &axum::Router, session_id: Uuid, payload: Value) -> Value {
  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", "application/json")
        .header("cookie", format!("affine_session={session_id}"))
        .body(Body::from(payload.to_string()))
        .expect("request"),
    )
    .await
    .expect("transport must not fail");
  let body = response.into_body().collect().await.expect("body").to_bytes();
  serde_json::from_slice(&body).expect("JSON")
}

// ── Seed helper ───────────────────────────────────────────────────────────────

/// Seed User A's calendar event in the DB; returns (user_a_id, account_id, event_id).
async fn seed_owner_event(pool: &sqlx::PgPool) -> (Uuid, Uuid, Uuid) {
  let user_a_id = Uuid::new_v4();
  let account_id = Uuid::new_v4();
  let event_id = Uuid::new_v4();
  let now = Utc::now();
  let email = format!("owner-{user_a_id}@sec.test");

  sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
    .bind(user_a_id)
    .bind(&email)
    .bind("Owner A")
    .execute(pool)
    .await
    .expect("seed owner");

  sqlx::query(
    "INSERT INTO calendar_accounts (id, user_id, provider, remote_account_id, config) VALUES ($1, $2, 'caldav', $3, '{}'::jsonb)",
  )
  .bind(account_id)
  .bind(user_a_id)
  .bind(format!("acc-{account_id}"))
  .execute(pool)
  .await
  .expect("seed account");

  sqlx::query(
    "INSERT INTO calendar_events (id, account_id, remote_event_id, starts_at, ends_at, title, payload)
     VALUES ($1, $2, $3, $4, $5, 'Owner Event', '{}'::jsonb)",
  )
  .bind(event_id)
  .bind(account_id)
  .bind(format!("uid-{event_id}"))
  .bind(now + Duration::hours(1))
  .bind(now + Duration::hours(2))
  .execute(pool)
  .await
  .expect("seed event");

  (user_a_id, account_id, event_id)
}

async fn cleanup_owner_event(pool: &sqlx::PgPool, user_a_id: Uuid, account_id: Uuid, event_id: Uuid) {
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
  sqlx::query("DELETE FROM calendar_accounts WHERE id = $1")
    .bind(account_id)
    .execute(pool)
    .await
    .ok();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user_a_id)
    .execute(pool)
    .await
    .ok();
}

// ── Tests ─────────────────────────────────────────────────────────────────────

/// INV-CAL-SEC01: `updateCalendarEventRsvp` must reject callers who are not
/// participants/members of the event's workspace.
///
/// A foreign user (User B) who has a valid session but NO relationship to User
/// A's calendar event must receive an error, not a successful RSVP update.
///
/// Ownership check implemented in P92-CAL-FIX-B-04.
#[tokio::test]
async fn inv_cal_sec01_rsvp_requires_workspace_membership() {
  let pool = helpers::setup_pool().await;
  let (app, auth_store) = setup_test_app(pool.clone()).await;

  let (user_a_id, account_id, event_id) = seed_owner_event(&pool).await;

  // User B: valid session but unrelated to the event.
  let (_user_b_id, session_b) = create_session(&auth_store, "user-b-sec01@sec.test").await;

  let resp = graphql(
    &app,
    session_b,
    json!({
      "query": "mutation($eventId: String!, $status: CalendarRsvpStatus!) { updateCalendarEventRsvp(eventId: $eventId, status: $status) { id } }",
      "variables": { "eventId": event_id.to_string(), "status": "ACCEPTED" }
    }),
  )
  .await;

  // INV-CAL-SEC01: foreign user must receive an error.
  assert!(
    resp.get("errors").is_some(),
    "INV-CAL-SEC01: updateCalendarEventRsvp by foreign user must return errors, got: {resp}"
  );

  cleanup_owner_event(&pool, user_a_id, account_id, event_id).await;
}

/// INV-CAL-SEC02: `updateCalendarEventInstance` must reject callers who do not
/// own or share the event.
///
/// Ownership check implemented in P92-CAL-FIX-B-04.
#[tokio::test]
async fn inv_cal_sec02_instance_update_requires_membership() {
  let pool = helpers::setup_pool().await;
  let (app, auth_store) = setup_test_app(pool.clone()).await;

  let (user_a_id, account_id, event_id) = seed_owner_event(&pool).await;

  let (_user_b_id, session_b) = create_session(&auth_store, "user-b-sec02@sec.test").await;
  let instance_start = (Utc::now() + Duration::hours(1)).to_rfc3339();

  let resp = graphql(
    &app,
    session_b,
    json!({
      "query": "mutation($input: UpdateCalendarEventInstanceInput!) { updateCalendarEventInstance(input: $input) { ok } }",
      "variables": {
        "input": {
          "eventId": event_id.to_string(),
          "instanceStart": instance_start,
          "scope": "THIS_ONLY",
          "changes": {}
        }
      }
    }),
  )
  .await;

  // INV-CAL-SEC02: foreign user must receive an error.
  assert!(
    resp.get("errors").is_some(),
    "INV-CAL-SEC02: updateCalendarEventInstance by foreign user must return errors, got: {resp}"
  );

  cleanup_owner_event(&pool, user_a_id, account_id, event_id).await;
}

/// INV-CAL-SEC03: `deleteCalendarEventInstance` must reject callers who do not
/// own or share the event.
///
/// Ownership check implemented in P92-CAL-FIX-B-04.
#[tokio::test]
async fn inv_cal_sec03_delete_instance_requires_membership() {
  let pool = helpers::setup_pool().await;
  let (app, auth_store) = setup_test_app(pool.clone()).await;

  let (user_a_id, account_id, event_id) = seed_owner_event(&pool).await;

  let (_user_b_id, session_b) = create_session(&auth_store, "user-b-sec03@sec.test").await;
  let instance_start = (Utc::now() + Duration::hours(1)).to_rfc3339();

  let resp = graphql(
    &app,
    session_b,
    json!({
      "query": "mutation($eventId: String!, $instanceStart: DateTime!, $scope: InstanceEditScope!) { deleteCalendarEventInstance(eventId: $eventId, instanceStart: $instanceStart, scope: $scope) }",
      "variables": {
        "eventId": event_id.to_string(),
        "instanceStart": instance_start,
        "scope": "THIS_ONLY"
      }
    }),
  )
  .await;

  // INV-CAL-SEC03: foreign user must receive an error.
  assert!(
    resp.get("errors").is_some(),
    "INV-CAL-SEC03: deleteCalendarEventInstance by foreign user must return errors, got: {resp}"
  );

  cleanup_owner_event(&pool, user_a_id, account_id, event_id).await;
}

/// MSA10-02: `updateCalendarAccountFreeBusy` enforces strict account ownership
/// (`LRN-20261212-CALENDAR-ACCOUNT-OWNERSHIP`) and persists opt-in state cleanly.
#[tokio::test]
async fn inv_cal_sec04_account_free_busy_enforces_account_ownership() {
  let pool = helpers::setup_pool().await;
  let (app, auth_store) = setup_test_app(pool.clone()).await;

  let (user_a_id, account_id, event_id) = seed_owner_event(&pool).await;
  auth_store.insert_user(AuthUser {
    id: user_a_id,
    email: format!("owner-{user_a_id}@sec.test"),
    name: Some("Owner A".to_string()),
    avatar_url: None,
    password_hash: Some("hash".to_string()),
    is_admin: false,
    disabled: false,
    email_verified_at: Some(Utc::now()),
    registered: true,
  });
  let session_a = auth_store
    .create_session(NewSession {
      id: Uuid::new_v4(),
      user_id: user_a_id,
      csrf_token: "csrf-a".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: Utc::now() + Duration::hours(1),
      refresh_after: Utc::now() + Duration::minutes(30),
      created_at: Utc::now(),
    })
    .await
    .expect("owner session")
    .id;
  let (_user_b_id, session_b) = create_session(&auth_store, "user-b-sec04@sec.test").await;

  // Foreign user cannot toggle User A's account free/busy opt-in.
  let foreign = graphql(
    &app,
    session_b,
    json!({
      "query": "mutation($accountId: ID!, $share: Boolean!) { updateCalendarAccountFreeBusy(accountId: $accountId, shareFreeBusy: $share) { id shareFreeBusy } }",
      "variables": { "accountId": account_id.to_string(), "share": true }
    }),
  )
  .await;
  assert!(
    foreign.get("errors").is_some(),
    "foreign caller must be rejected on updateCalendarAccountFreeBusy: {foreign}"
  );
  let stored_after_foreign: bool = sqlx::query_scalar("SELECT share_free_busy FROM calendar_accounts WHERE id = $1")
    .bind(account_id)
    .fetch_one(&pool)
    .await
    .expect("read share_free_busy");
  assert!(
    !stored_after_foreign,
    "foreign attempt must leave share_free_busy false"
  );

  // Owner toggles true -> false cleanly and sees it reflected on account queries.
  let enabled = graphql(
    &app,
    session_a,
    json!({
      "query": "mutation($accountId: ID!, $share: Boolean!) { updateCalendarAccountFreeBusy(accountId: $accountId, shareFreeBusy: $share) { id shareFreeBusy } }",
      "variables": { "accountId": account_id.to_string(), "share": true }
    }),
  )
  .await;
  assert!(enabled["errors"].is_null(), "owner toggle true failed: {enabled}");
  assert_eq!(enabled["data"]["updateCalendarAccountFreeBusy"]["shareFreeBusy"], true);

  let queried = graphql(
    &app,
    session_a,
    json!({ "query": "query { calendarAccounts { id shareFreeBusy } }" }),
  )
  .await;
  assert!(queried["errors"].is_null(), "calendarAccounts query failed: {queried}");
  assert!(
    queried["data"]["calendarAccounts"]
      .as_array()
      .expect("accounts array")
      .iter()
      .any(|row| row["id"] == account_id.to_string() && row["shareFreeBusy"] == true),
    "calendarAccounts must expose updated shareFreeBusy=true: {queried}"
  );

  let disabled = graphql(
    &app,
    session_a,
    json!({
      "query": "mutation($accountId: ID!, $share: Boolean!) { updateCalendarAccountFreeBusy(accountId: $accountId, shareFreeBusy: $share) { id shareFreeBusy } }",
      "variables": { "accountId": account_id.to_string(), "share": false }
    }),
  )
  .await;
  assert!(disabled["errors"].is_null(), "owner toggle false failed: {disabled}");
  assert_eq!(
    disabled["data"]["updateCalendarAccountFreeBusy"]["shareFreeBusy"],
    false
  );

  cleanup_owner_event(&pool, user_a_id, account_id, event_id).await;
}

/// MSA10-03: `calendarSchedulingAvailability` and upgraded `calendarFreeBusy`
/// require `Read` + `UsersRead` in the workspace, reject non-member `userIds`
/// with `ActionForbidden`, return true per-member busy periods (never broadcast),
/// and strip titles/IDs for external/other-workspace busy blocks.
#[tokio::test]
async fn inv_cal_sec05_availability_and_free_busy_enforce_membership_and_privacy() {
  use myoxus_application::workspace::WorkspaceStore;
  use myoxus_domain::entities::{MembershipStatus, WorkspaceRole};

  let pool = helpers::setup_pool().await;
  let (app, auth_store) = setup_test_app(pool.clone()).await;

  let ws_id = Uuid::new_v4();
  let alice_email = format!("alice-sec05-{ws_id}@sec.test");
  let bob_email = format!("bob-sec05-{ws_id}@sec.test");
  let reader_email = format!("reader-sec05-{ws_id}@sec.test");
  let outsider_email = format!("outsider-sec05-{ws_id}@sec.test");
  let (alice_id, alice_session) = create_session(&auth_store, &alice_email).await;
  let (bob_id, _bob_session) = create_session(&auth_store, &bob_email).await;
  let (reader_id, reader_session) = create_session(&auth_store, &reader_email).await;
  let (outsider_id, outsider_session) = create_session(&auth_store, &outsider_email).await;

  for (uid, email) in [
    (alice_id, alice_email.as_str()),
    (bob_id, bob_email.as_str()),
    (reader_id, reader_email.as_str()),
    (outsider_id, outsider_email.as_str()),
  ] {
    sqlx::query("INSERT INTO users (id, email, name, status) VALUES ($1, $2, $3, 'active')")
      .bind(uid)
      .bind(email)
      .bind(email)
      .execute(&pool)
      .await
      .expect("seed user");
  }

  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name, public) VALUES ($1, $2, 'Sec05 WS', false)")
    .bind(ws_id)
    .bind(alice_id)
    .execute(&pool)
    .await
    .expect("seed workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) \
     VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(ws_id)
  .bind(alice_id)
  .execute(&pool)
  .await
  .expect("seed owner membership");
  helpers::add_workspace_member(&pool, ws_id, bob_id).await;
  helpers::add_workspace_member(&pool, ws_id, reader_id).await;

  auth_store
    .add_or_update_member(ws_id, alice_id, WorkspaceRole::Owner, MembershipStatus::Accepted, None)
    .await
    .expect("in-memory alice");
  auth_store
    .add_or_update_member(
      ws_id,
      bob_id,
      WorkspaceRole::Collaborator,
      MembershipStatus::Accepted,
      None,
    )
    .await
    .expect("in-memory bob");
  auth_store
    .add_or_update_member(
      ws_id,
      reader_id,
      WorkspaceRole::Reader,
      MembershipStatus::Accepted,
      None,
    )
    .await
    .expect("in-memory reader");

  // Seed one workspace event ONLY for Alice (not Bob)
  let alice_evt = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO calendar_events (id, origin, workspace_id, starts_at, ends_at, title, all_members, payload) \
     VALUES ($1, 'native', $2, $3, $4, 'Alice Solo', false, '{}'::jsonb)",
  )
  .bind(alice_evt)
  .bind(ws_id)
  .bind("2032-07-05T10:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .bind("2032-07-05T11:00:00Z".parse::<chrono::DateTime<Utc>>().unwrap())
  .execute(&pool)
  .await
  .expect("seed alice event");
  sqlx::query(
    "INSERT INTO calendar_event_participants (id, event_id, user_id, email, response_status, is_organizer) \
     VALUES ($1, $2, $3, $4, 'accepted', true)",
  )
  .bind(Uuid::new_v4())
  .bind(alice_evt)
  .bind(alice_id)
  .bind(&alice_email)
  .execute(&pool)
  .await
  .expect("seed alice participant");

  let query = r#"
    query($input: CalendarSchedulingAvailabilityInput!) {
      calendarSchedulingAvailability(input: $input) {
        truncatedMembersCount
        members {
          userId
          coverage
          busyBlocks { start end sourceKind tentative title eventId }
        }
        suggestedSlots { start end availableCount totalCount conflictingUserIds }
      }
    }
  "#;

  // 1. Non-member caller rejected with FORBIDDEN
  let outsider_resp = graphql(
    &app,
    outsider_session,
    json!({
      "query": query,
      "variables": {
        "input": {
          "workspaceId": ws_id.to_string(),
          "userIds": [alice_id.to_string()],
          "from": "2032-07-05T08:00:00Z",
          "to": "2032-07-05T18:00:00Z"
        }
      }
    }),
  )
  .await;
  assert_eq!(
    outsider_resp["errors"][0]["extensions"]["name"], "ACTION_FORBIDDEN",
    "outsider must be rejected with ACTION_FORBIDDEN: {outsider_resp}"
  );

  // 2. Reader-only caller (lacks UsersRead) rejected with ACTION_FORBIDDEN on both queries
  let reader_resp = graphql(
    &app,
    reader_session,
    json!({
      "query": query,
      "variables": {
        "input": {
          "workspaceId": ws_id.to_string(),
          "userIds": [alice_id.to_string()],
          "from": "2032-07-05T08:00:00Z",
          "to": "2032-07-05T18:00:00Z"
        }
      }
    }),
  )
  .await;
  assert_eq!(
    reader_resp["errors"][0]["extensions"]["name"], "ACTION_FORBIDDEN",
    "reader lacking UsersRead must be rejected with ACTION_FORBIDDEN: {reader_resp}"
  );

  let reader_fb = graphql(
    &app,
    reader_session,
    json!({
      "query": "query($ws: String!, $users: [String!]!, $from: DateTime!, $to: DateTime!) { calendarFreeBusy(workspaceId: $ws, userIds: $users, from: $from, to: $to) { userId busyPeriods { start end } } }",
      "variables": {
        "ws": ws_id.to_string(),
        "users": [alice_id.to_string()],
        "from": "2032-07-05T08:00:00Z",
        "to": "2032-07-05T18:00:00Z"
      }
    }),
  )
  .await;
  assert_eq!(
    reader_fb["errors"][0]["extensions"]["name"], "ACTION_FORBIDDEN",
    "reader lacking UsersRead must be rejected on calendarFreeBusy: {reader_fb}"
  );

  // 3. Collaborator/Owner requesting a non-member userId fails closed with ACTION_FORBIDDEN on both queries
  let probe_outsider = graphql(
    &app,
    alice_session,
    json!({
      "query": query,
      "variables": {
        "input": {
          "workspaceId": ws_id.to_string(),
          "userIds": [alice_id.to_string(), outsider_id.to_string()],
          "from": "2032-07-05T08:00:00Z",
          "to": "2032-07-05T18:00:00Z"
        }
      }
    }),
  )
  .await;
  assert_eq!(
    probe_outsider["errors"][0]["extensions"]["name"], "ACTION_FORBIDDEN",
    "requesting non-member userId must fail closed with ACTION_FORBIDDEN: {probe_outsider}"
  );

  let probe_fb = graphql(
    &app,
    alice_session,
    json!({
      "query": "query($ws: String!, $users: [String!]!, $from: DateTime!, $to: DateTime!) { calendarFreeBusy(workspaceId: $ws, userIds: $users, from: $from, to: $to) { userId busyPeriods { start end } } }",
      "variables": {
        "ws": ws_id.to_string(),
        "users": [alice_id.to_string(), outsider_id.to_string()],
        "from": "2032-07-05T08:00:00Z",
        "to": "2032-07-05T18:00:00Z"
      }
    }),
  )
  .await;
  assert_eq!(
    probe_fb["errors"][0]["extensions"]["name"], "ACTION_FORBIDDEN",
    "calendarFreeBusy with non-member userId must fail closed with ACTION_FORBIDDEN: {probe_fb}"
  );

  // 4. Upgraded calendarFreeBusy returns true per-member separation (Alice busy, Bob free)
  let fb_resp = graphql(
    &app,
    alice_session,
    json!({
      "query": "query($ws: String!, $users: [String!]!, $from: DateTime!, $to: DateTime!) { calendarFreeBusy(workspaceId: $ws, userIds: $users, from: $from, to: $to) { userId busyPeriods { start end } } }",
      "variables": {
        "ws": ws_id.to_string(),
        "users": [alice_id.to_string(), bob_id.to_string()],
        "from": "2032-07-05T08:00:00Z",
        "to": "2032-07-05T18:00:00Z"
      }
    }),
  )
  .await;
  assert!(fb_resp["errors"].is_null(), "calendarFreeBusy failed: {fb_resp}");
  let rows = fb_resp["data"]["calendarFreeBusy"].as_array().expect("freeBusy array");
  assert_eq!(rows.len(), 2);
  assert_eq!(
    rows[0]["busyPeriods"].as_array().unwrap().len(),
    1,
    "Alice must have 1 busy period"
  );
  assert_eq!(
    rows[1]["busyPeriods"].as_array().unwrap().len(),
    0,
    "Bob must have 0 busy periods (no broadcast)"
  );

  // 5. Combined calendarSchedulingAvailability returns both members + suggestedSlots in one scan
  let combined = graphql(
    &app,
    alice_session,
    json!({
      "query": query,
      "variables": {
        "input": {
          "workspaceId": ws_id.to_string(),
          "userIds": [alice_id.to_string(), bob_id.to_string()],
          "from": "2032-07-05T08:00:00Z",
          "to": "2032-07-05T18:00:00Z",
          "durationMinutes": 60,
          "timezone": "UTC",
          "maxSuggestions": 2
        }
      }
    }),
  )
  .await;
  assert!(combined["errors"].is_null(), "combined availability failed: {combined}");
  let data = &combined["data"]["calendarSchedulingAvailability"];
  assert_eq!(data["members"].as_array().unwrap().len(), 2);
  assert_eq!(data["suggestedSlots"].as_array().unwrap().len(), 2);
  assert_eq!(data["suggestedSlots"][0]["availableCount"], 2);
  assert_eq!(data["suggestedSlots"][0]["totalCount"], 2);

  sqlx::query("DELETE FROM calendar_events WHERE id = $1")
    .bind(alice_evt)
    .execute(&pool)
    .await
    .expect("cleanup event");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  for uid in [alice_id, bob_id, reader_id, outsider_id] {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(uid)
      .execute(&pool)
      .await
      .expect("cleanup user");
  }
}
