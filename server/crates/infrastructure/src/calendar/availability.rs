// SPDX-License-Identifier: AGPL-3.0-or-later
//! Read-only PostgreSQL availability scanner for [`CalendarAvailabilityService`]
//! (MSA10-03).
//!
//! Runs inside a single `REPEATABLE READ READ ONLY` transaction with zero
//! `FOR UPDATE` locks and zero mutations across workspaces or external calendar
//! accounts, projecting recurrences in memory through the shared
//! `myoxus_application::calendar::projection` engine.

use std::collections::{HashMap, HashSet};

use chrono::{DateTime, Utc};
use sqlx::{PgConnection, PgPool, Row};
use tracing::warn;
use uuid::Uuid;

use myoxus_application::calendar::projection::{occurrence_event, occurrences, source_excluded};
use myoxus_domain::entities::{CalendarEvent, CalendarEventInstance, CalendarEventOrigin, CalendarEventParticipant};
use myoxus_domain::ids::{CalendarEventId, UserId, WorkspaceId};
use myoxus_domain::repositories::{
  AvailabilityBusyBlock, AvailabilityBusySource, AvailabilityCoverage, AvailabilityMember, AvailabilitySnapshot,
  RepoResult, RepositoryError,
};

use super::{SqlxCalendarRepository, projection};

const SOURCE1_EVENT_LIMIT: usize = 2_000;
const CROSS_SOURCE_EVENT_LIMIT: usize = 4_000;
const INSTANCE_ROW_LIMIT: usize = 10_000;

struct CandidateEvent {
  event: CalendarEvent,
  has_recurrence_schedule: bool,
}

struct ProjectedInterval {
  start: DateTime<Utc>,
  end: DateTime<Utc>,
  title: Option<String>,
  tentative: bool,
}

fn is_cancelled_payload(payload: &serde_json::Value) -> bool {
  payload
    .get("status")
    .and_then(|v| v.as_str())
    .is_some_and(|s| s.eq_ignore_ascii_case("cancelled"))
}

fn is_transparent_payload(payload: &serde_json::Value) -> bool {
  payload
    .get("transp")
    .and_then(|v| v.as_str())
    .is_some_and(|s| s.eq_ignore_ascii_case("transparent"))
    || payload
      .get("transparency")
      .and_then(|v| v.as_str())
      .is_some_and(|s| s.eq_ignore_ascii_case("transparent"))
}

fn is_tentative_payload(payload: &serde_json::Value) -> bool {
  payload
    .get("status")
    .and_then(|v| v.as_str())
    .is_some_and(|s| s.eq_ignore_ascii_case("tentative"))
}

fn budget_exceeded(kind: &str) -> RepositoryError {
  warn!(budget_kind = kind, "calendar availability query budget exceeded");
  RepositoryError::Validation(
    "RESULT_TOO_LARGE: Calendar availability query budget exceeded; narrow the time window or member list".into(),
  )
}

async fn load_participants_map(
  conn: &mut PgConnection,
  event_ids: &[Uuid],
) -> RepoResult<HashMap<Uuid, Vec<CalendarEventParticipant>>> {
  if event_ids.is_empty() {
    return Ok(HashMap::new());
  }
  let rows = sqlx::query(
    r#"
    SELECT id, event_id, user_id, email, display_name, response_status, is_organizer, created_at, updated_at
    FROM calendar_event_participants
    WHERE event_id = ANY($1)
    "#,
  )
  .bind(event_ids)
  .fetch_all(&mut *conn)
  .await
  .map_err(SqlxCalendarRepository::map_db_err)?;

  let mut by_event: HashMap<Uuid, Vec<CalendarEventParticipant>> = HashMap::new();
  for row in rows {
    let event_id: Uuid = row.get("event_id");
    by_event.entry(event_id).or_default().push(CalendarEventParticipant {
      id: row.get("id"),
      event_id,
      user_id: row.get("user_id"),
      email: row.get("email"),
      display_name: row.get("display_name"),
      response_status: row.get("response_status"),
      is_organizer: row.get("is_organizer"),
      created_at: row.get("created_at"),
      updated_at: row.get("updated_at"),
    });
  }
  Ok(by_event)
}

/// Load only window-relevant instance rows, avoiding historical overrides from
/// outside `[from, to)` and skipping ordinary cached rows for unblocked
/// recurring masters (whose base occurrences are computed in memory). Fails
/// closed if the bounded instance budget is exceeded.
async fn load_instances_map(
  conn: &mut PgConnection,
  event_ids: &[Uuid],
  from: DateTime<Utc>,
  to: DateTime<Utc>,
) -> RepoResult<HashMap<Uuid, Vec<CalendarEventInstance>>> {
  if event_ids.is_empty() {
    return Ok(HashMap::new());
  }
  let rows = sqlx::query(
    r#"
    SELECT i.id, i.event_id, i.starts_at, i.ends_at, i.instance_start, i.instance_end,
           i.is_override, i.is_cancelled, i.override_payload, i.created_at
    FROM calendar_event_instances i
    JOIN calendar_events e ON e.id = i.event_id
    LEFT JOIN scheduling_schedules s ON s.id = e.recurrence_schedule_id
    WHERE i.event_id = ANY($1)
      AND (
        i.is_override
        OR i.is_cancelled
        OR s.id IS NULL
        OR s.blocked_reason IS NOT NULL
      )
      AND (
        (i.instance_start < $3 AND i.instance_end > $2)
        OR (
          i.is_override
          AND (i.override_payload->>'starts_at' IS NOT NULL OR i.override_payload->>'ends_at' IS NOT NULL)
          AND CASE
                WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                THEN (i.override_payload->>'starts_at')::timestamptz
                ELSE i.instance_start
              END < $3
          AND CASE
                WHEN pg_input_is_valid(i.override_payload->>'ends_at', 'timestamptz')
                THEN (i.override_payload->>'ends_at')::timestamptz
                WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                THEN (i.override_payload->>'starts_at')::timestamptz + (i.instance_end - i.instance_start)
                ELSE i.instance_end
              END > $2
        )
      )
    ORDER BY i.instance_start ASC, i.id ASC
    LIMIT $4
    "#,
  )
  .bind(event_ids)
  .bind(from)
  .bind(to)
  .bind((INSTANCE_ROW_LIMIT + 1) as i64)
  .fetch_all(&mut *conn)
  .await
  .map_err(SqlxCalendarRepository::map_db_err)?;

  if rows.len() > INSTANCE_ROW_LIMIT {
    return Err(budget_exceeded("instance"));
  }

  let mut by_event: HashMap<Uuid, Vec<CalendarEventInstance>> = HashMap::new();
  for row in rows {
    let inst = SqlxCalendarRepository::map_instance(row);
    by_event.entry(inst.event_id).or_default().push(inst);
  }
  Ok(by_event)
}

fn push_bare_event_if_busy(
  event: &CalendarEvent,
  from: DateTime<Utc>,
  to: DateTime<Utc>,
  intervals: &mut Vec<ProjectedInterval>,
) {
  if !source_excluded(event).unwrap_or(false)
    && event.starts_at < to
    && event.ends_at > from
    && event.ends_at > event.starts_at
    && !is_cancelled_payload(&event.payload)
    && !is_transparent_payload(&event.payload)
  {
    intervals.push(ProjectedInterval {
      start: event.starts_at,
      end: event.ends_at,
      title: event.title.clone(),
      tentative: is_tentative_payload(&event.payload),
    });
  }
}

/// Read-only recurrence + exception projector for a single event over `[from, to)`.
async fn project_event_busy_intervals(
  conn: &mut PgConnection,
  candidate: &CandidateEvent,
  stored_instances: &[CalendarEventInstance],
  from: DateTime<Utc>,
  to: DateTime<Utc>,
) -> RepoResult<Vec<ProjectedInterval>> {
  let event = &candidate.event;
  if event.recurrence_parent_id.is_some() {
    match projection::child_suppressed_in(conn, event).await {
      Ok(true) => return Ok(Vec::new()),
      Ok(false) => {}
      Err(RepositoryError::Validation(message)) => {
        warn!(event_id = %event.id, error = %message, "ignoring malformed recurrenceId during availability scan");
      }
      Err(error) => return Err(error),
    }
  }

  let timing = if candidate.has_recurrence_schedule {
    match crate::scheduling::calendar::read_in(conn, event.id).await {
      Ok(timing) => timing,
      Err(RepositoryError::Validation(message)) => {
        warn!(event_id = %event.id, error = %message, "degrading invalid calendar schedule during availability scan");
        None
      }
      Err(error) => return Err(error),
    }
  } else {
    None
  };

  let mut intervals = Vec::new();

  if let Some(timing) = timing.as_ref() {
    let computed = if timing.blocked_reason.is_none() {
      occurrences(event, timing, from, to).ok()
    } else {
      None
    };

    if let Some(projected_base) = computed {
      // Merge computed base occurrences with persisted override/cancellation rows
      // keyed by original `instance_start`.
      let mut by_key: HashMap<DateTime<Utc>, CalendarEventInstance> =
        HashMap::with_capacity(projected_base.len() + stored_instances.len());
      for inst in projected_base {
        by_key.insert(inst.instance_start, inst);
      }
      for stored in stored_instances {
        if stored.is_override || stored.is_cancelled {
          by_key.insert(stored.instance_start, stored.clone());
        }
      }
      for inst in by_key.into_values() {
        if inst.is_cancelled || timing.suppresses(inst.instance_start) {
          continue;
        }
        let displayed = occurrence_event(event, &inst);
        if displayed.starts_at < to
          && displayed.ends_at > from
          && displayed.ends_at > displayed.starts_at
          && !is_cancelled_payload(&displayed.payload)
          && !is_transparent_payload(&displayed.payload)
        {
          intervals.push(ProjectedInterval {
            start: displayed.starts_at,
            end: displayed.ends_at,
            title: displayed.title,
            tentative: is_tentative_payload(&displayed.payload),
          });
        }
      }
    } else if !stored_instances.is_empty() {
      // Unsupported imported rule or blocked timing with materialized rows:
      // fall back safely to persisted non-cancelled instances without aborting
      // other members.
      for inst in stored_instances {
        if inst.is_cancelled || timing.suppresses(inst.instance_start) {
          continue;
        }
        let displayed = occurrence_event(event, inst);
        if displayed.starts_at < to
          && displayed.ends_at > from
          && displayed.ends_at > displayed.starts_at
          && !is_cancelled_payload(&displayed.payload)
          && !is_transparent_payload(&displayed.payload)
        {
          intervals.push(ProjectedInterval {
            start: displayed.starts_at,
            end: displayed.ends_at,
            title: displayed.title,
            tentative: is_tentative_payload(&displayed.payload),
          });
        }
      }
    } else if !timing.suppresses(event.starts_at) {
      // Blocked/unsupported imported rule without materialized instances:
      // retain the master's own DTSTART occurrence when it overlaps [from, to).
      push_bare_event_if_busy(event, from, to, &mut intervals);
    }
  } else if !stored_instances.is_empty() {
    for inst in stored_instances {
      if inst.is_cancelled {
        continue;
      }
      let displayed = occurrence_event(event, inst);
      if displayed.starts_at < to
        && displayed.ends_at > from
        && displayed.ends_at > displayed.starts_at
        && !is_cancelled_payload(&displayed.payload)
        && !is_transparent_payload(&displayed.payload)
      {
        intervals.push(ProjectedInterval {
          start: displayed.starts_at,
          end: displayed.ends_at,
          title: displayed.title,
          tentative: is_tentative_payload(&displayed.payload),
        });
      }
    }
  } else {
    push_bare_event_if_busy(event, from, to, &mut intervals);
  }

  Ok(intervals)
}

fn find_member_participant<'a>(
  participants: &'a [CalendarEventParticipant],
  user_id: UserId,
  email: &str,
) -> Option<&'a CalendarEventParticipant> {
  participants
    .iter()
    .find(|p| p.user_id == Some(user_id) || p.email.eq_ignore_ascii_case(email))
}

fn is_declined(participant: Option<&CalendarEventParticipant>) -> bool {
  participant.is_some_and(|p| p.response_status.eq_ignore_ascii_case("declined"))
}

fn is_tentative_participant(participant: Option<&CalendarEventParticipant>) -> bool {
  participant.is_some_and(|p| p.response_status.eq_ignore_ascii_case("tentative"))
}

fn map_candidate(row: sqlx::postgres::PgRow) -> CandidateEvent {
  let has_recurrence_schedule: bool = row.get("has_recurrence_schedule");
  CandidateEvent {
    event: SqlxCalendarRepository::map_event_base(row),
    has_recurrence_schedule,
  }
}

/// Execute the single read-only per-member availability scan across Sources 1, 2,
/// and 3 in one consistent PostgreSQL `REPEATABLE READ READ ONLY` transaction.
#[allow(clippy::too_many_arguments)]
pub(super) async fn load_scheduling_availability_in(
  pool: &PgPool,
  workspace_id: WorkspaceId,
  user_ids: &[UserId],
  all_members: bool,
  from: DateTime<Utc>,
  to: DateTime<Utc>,
  exclude_event_id: Option<CalendarEventId>,
  max_members: usize,
) -> RepoResult<AvailabilitySnapshot> {
  let mut tx = pool.begin().await.map_err(SqlxCalendarRepository::map_db_err)?;
  sqlx::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
    .execute(&mut *tx)
    .await
    .map_err(SqlxCalendarRepository::map_db_err)?;

  // ── Step A: Resolve and authorize target active workspace members ─────────
  let (mut members, truncated_members_count) = if all_members {
    let rows = sqlx::query(
      r#"
      SELECT u.id, u.name, u.email, u.avatar_key, COUNT(*) OVER() AS total_count
      FROM workspace_effective_roles m
      JOIN workspaces w ON w.id = m.workspace_id
      JOIN users u ON u.id = m.user_id
      WHERE m.workspace_id = $1
        AND w.deleted_at IS NULL
        AND w.lifecycle_state = 'active'
        AND u.status = 'active'
      ORDER BY LOWER(COALESCE(NULLIF(BTRIM(u.name), ''), u.email)) ASC, u.id ASC
      LIMIT $2
      "#,
    )
    .bind(workspace_id)
    .bind(max_members as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(SqlxCalendarRepository::map_db_err)?;

    let total_count: i64 = rows.first().map(|row| row.get::<i64, _>("total_count")).unwrap_or(0);
    let truncated = total_count
      .saturating_sub(rows.len() as i64)
      .clamp(0, i64::from(u32::MAX)) as u32;
    let resolved = rows
      .into_iter()
      .map(|row| AvailabilityMember {
        user_id: row.get("id"),
        name: row.get("name"),
        email: row.get("email"),
        avatar_url: row.get("avatar_key"),
        coverage: AvailabilityCoverage::MyoxusOnlyNoExternal,
        busy_blocks: Vec::new(),
      })
      .collect::<Vec<_>>();
    (resolved, truncated)
  } else {
    if user_ids.is_empty() {
      tx.commit().await.map_err(SqlxCalendarRepository::map_db_err)?;
      return Ok(AvailabilitySnapshot {
        members: Vec::new(),
        truncated_members_count: 0,
      });
    }
    let rows = sqlx::query(
      r#"
      SELECT u.id, u.name, u.email, u.avatar_key
      FROM workspace_effective_roles m
      JOIN workspaces w ON w.id = m.workspace_id
      JOIN users u ON u.id = m.user_id
      WHERE m.workspace_id = $1
        AND w.deleted_at IS NULL
        AND w.lifecycle_state = 'active'
        AND u.status = 'active'
        AND u.id = ANY($2)
      "#,
    )
    .bind(workspace_id)
    .bind(user_ids)
    .fetch_all(&mut *tx)
    .await
    .map_err(SqlxCalendarRepository::map_db_err)?;

    let mut by_id: HashMap<Uuid, AvailabilityMember> = rows
      .into_iter()
      .map(|row| {
        let uid: Uuid = row.get("id");
        (
          uid,
          AvailabilityMember {
            user_id: uid,
            name: row.get("name"),
            email: row.get("email"),
            avatar_url: row.get("avatar_key"),
            coverage: AvailabilityCoverage::MyoxusOnlyNoExternal,
            busy_blocks: Vec::new(),
          },
        )
      })
      .collect();

    let mut ordered = Vec::with_capacity(user_ids.len());
    for uid in user_ids {
      let Some(member) = by_id.remove(uid) else {
        return Err(RepositoryError::Validation("participant_not_member".into()));
      };
      ordered.push(member);
    }
    (ordered, 0)
  };

  if members.is_empty() {
    tx.commit().await.map_err(SqlxCalendarRepository::map_db_err)?;
    return Ok(AvailabilitySnapshot {
      members,
      truncated_members_count,
    });
  }

  let target_user_ids: Vec<Uuid> = members.iter().map(|m| m.user_id).collect();
  let member_index: HashMap<Uuid, usize> = members
    .iter()
    .enumerate()
    .map(|(idx, member)| (member.user_id, idx))
    .collect();

  // ── Step B: Per-member external account coverage & opted-in account set ───
  let account_rows = sqlx::query(
    r#"
    SELECT id, user_id, share_free_busy
    FROM calendar_accounts
    WHERE user_id = ANY($1)
    "#,
  )
  .bind(&target_user_ids)
  .fetch_all(&mut *tx)
  .await
  .map_err(SqlxCalendarRepository::map_db_err)?;

  let mut has_any_external: HashSet<Uuid> = HashSet::new();
  let mut has_shared_external: HashSet<Uuid> = HashSet::new();
  let mut shared_account_owner: HashMap<Uuid, Uuid> = HashMap::new();
  for row in account_rows {
    let account_id: Uuid = row.get("id");
    let owner_uid: Uuid = row.get("user_id");
    let shared: bool = row.get("share_free_busy");
    has_any_external.insert(owner_uid);
    if shared {
      has_shared_external.insert(owner_uid);
      shared_account_owner.insert(account_id, owner_uid);
    }
  }
  for member in &mut members {
    member.coverage = if has_shared_external.contains(&member.user_id) {
      AvailabilityCoverage::MyoxusAndExternal
    } else if has_any_external.contains(&member.user_id) {
      AvailabilityCoverage::MyoxusOnlyExternalPrivate
    } else {
      AvailabilityCoverage::MyoxusOnlyNoExternal
    };
  }

  // ── Step C: Source 1 — Current workspace events ───────────────────────────
  let source1_rows = sqlx::query(
    r#"
    SELECT e.id, e.origin::text AS origin, e.account_id, e.workspace_id, e.remote_event_id,
           e.starts_at, e.ends_at, e.title, e.description_delta, e.source_doc_id,
           e.all_members, e.tag_id, e.recurrence_parent_id, e.payload, e.updated_at,
           e.etag, e.remote_href,
           (e.recurrence_schedule_id IS NOT NULL) AS has_recurrence_schedule
    FROM calendar_events e
    LEFT JOIN scheduling_schedules s ON s.id = e.recurrence_schedule_id
    WHERE e.workspace_id = $1
      AND ($4::uuid IS NULL OR e.id <> $4)
      AND (
        (e.recurrence_schedule_id IS NOT NULL AND (s.ends_before IS NULL OR s.ends_before > ($2 - GREATEST(e.ends_at - e.starts_at, interval '0'))))
        OR (e.starts_at < $3 AND e.ends_at > $2)
        OR EXISTS (
          SELECT 1 FROM calendar_event_instances i
          WHERE i.event_id = e.id
            AND (
              (i.instance_start < $3 AND i.instance_end > $2)
              OR (
                i.is_override
                AND (i.override_payload->>'starts_at' IS NOT NULL OR i.override_payload->>'ends_at' IS NOT NULL)
                AND CASE
                      WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                      THEN (i.override_payload->>'starts_at')::timestamptz
                      ELSE i.instance_start
                    END < $3
                AND CASE
                      WHEN pg_input_is_valid(i.override_payload->>'ends_at', 'timestamptz')
                      THEN (i.override_payload->>'ends_at')::timestamptz
                      WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                      THEN (i.override_payload->>'starts_at')::timestamptz + (i.instance_end - i.instance_start)
                      ELSE i.instance_end
                    END > $2
              )
            )
        )
      )
    ORDER BY e.starts_at ASC, e.id ASC
    LIMIT $5
    "#,
  )
  .bind(workspace_id)
  .bind(from)
  .bind(to)
  .bind(exclude_event_id)
  .bind((SOURCE1_EVENT_LIMIT + 1) as i64)
  .fetch_all(&mut *tx)
  .await
  .map_err(SqlxCalendarRepository::map_db_err)?;

  if source1_rows.len() > SOURCE1_EVENT_LIMIT {
    return Err(budget_exceeded("workspace event"));
  }

  let source1_candidates: Vec<CandidateEvent> = source1_rows.into_iter().map(map_candidate).collect();
  let source1_ids: Vec<Uuid> = source1_candidates.iter().map(|c| c.event.id).collect();
  let seen_source1_ids: HashSet<Uuid> = source1_ids.iter().copied().collect();
  let source1_participants = load_participants_map(&mut *tx, &source1_ids).await?;
  let source1_instances = load_instances_map(&mut *tx, &source1_ids, from, to).await?;

  let source1_account_ids: Vec<Uuid> = source1_candidates
    .iter()
    .filter_map(|c| c.event.account_id)
    .collect::<HashSet<_>>()
    .into_iter()
    .collect();
  let source1_account_owners: HashMap<Uuid, Uuid> = if source1_account_ids.is_empty() {
    HashMap::new()
  } else {
    sqlx::query("SELECT id, user_id FROM calendar_accounts WHERE id = ANY($1)")
      .bind(&source1_account_ids)
      .fetch_all(&mut *tx)
      .await
      .map_err(SqlxCalendarRepository::map_db_err)?
      .into_iter()
      .map(|row| (row.get::<Uuid, _>("id"), row.get::<Uuid, _>("user_id")))
      .collect()
  };

  for candidate in &source1_candidates {
    let participants = source1_participants
      .get(&candidate.event.id)
      .map(Vec::as_slice)
      .unwrap_or(&[]);
    let account_owner = candidate
      .event
      .account_id
      .and_then(|aid| source1_account_owners.get(&aid).copied());

    let mut applicable: Vec<(usize, bool)> = Vec::new();
    for (idx, member) in members.iter().enumerate() {
      let part = find_member_participant(participants, member.user_id, &member.email);
      if is_declined(part) {
        continue;
      }
      let applies = match candidate.event.origin {
        CalendarEventOrigin::Native => candidate.event.all_members || part.is_some(),
        CalendarEventOrigin::External => account_owner == Some(member.user_id) || part.is_some(),
      };
      if applies {
        applicable.push((idx, is_tentative_participant(part)));
      }
    }
    if applicable.is_empty() {
      continue;
    }

    let stored = source1_instances
      .get(&candidate.event.id)
      .map(Vec::as_slice)
      .unwrap_or(&[]);
    let intervals = project_event_busy_intervals(&mut *tx, candidate, stored, from, to).await?;
    for (idx, part_tentative) in applicable {
      for interval in &intervals {
        members[idx].busy_blocks.push(AvailabilityBusyBlock {
          start: interval.start,
          end: interval.end,
          source_kind: AvailabilityBusySource::WorkspaceEvent,
          tentative: interval.tentative || part_tentative,
          title: interval.title.clone(),
          event_id: Some(candidate.event.id),
        });
      }
    }
  }

  // ── Step D: Source 2 — Member's OTHER active Myoxus workspaces (anonymized)
  let other_ws_rows = sqlx::query(
    r#"
    SELECT m.workspace_id, m.user_id
    FROM workspace_effective_roles m
    JOIN workspaces w ON w.id = m.workspace_id
    WHERE m.user_id = ANY($1)
      AND m.workspace_id <> $2
      AND w.deleted_at IS NULL
      AND w.lifecycle_state = 'active'
    "#,
  )
  .bind(&target_user_ids)
  .bind(workspace_id)
  .fetch_all(&mut *tx)
  .await
  .map_err(SqlxCalendarRepository::map_db_err)?;

  let mut other_ws_members: HashMap<Uuid, Vec<usize>> = HashMap::new();
  for row in other_ws_rows {
    let ws_id: Uuid = row.get("workspace_id");
    let uid: Uuid = row.get("user_id");
    if let Some(&idx) = member_index.get(&uid) {
      other_ws_members.entry(ws_id).or_default().push(idx);
    }
  }

  if !other_ws_members.is_empty() {
    let other_ws_ids: Vec<Uuid> = other_ws_members.keys().copied().collect();
    let source2_rows = sqlx::query(
      r#"
      SELECT e.id, e.origin::text AS origin, e.account_id, e.workspace_id, e.remote_event_id,
             e.starts_at, e.ends_at, e.title, e.description_delta, e.source_doc_id,
             e.all_members, e.tag_id, e.recurrence_parent_id, e.payload, e.updated_at,
             e.etag, e.remote_href,
             (e.recurrence_schedule_id IS NOT NULL) AS has_recurrence_schedule
      FROM calendar_events e
      LEFT JOIN scheduling_schedules s ON s.id = e.recurrence_schedule_id
      WHERE e.origin = 'native'
        AND e.workspace_id = ANY($1)
        AND (
          (e.recurrence_schedule_id IS NOT NULL AND (s.ends_before IS NULL OR s.ends_before > ($2 - GREATEST(e.ends_at - e.starts_at, interval '0'))))
          OR (e.starts_at < $3 AND e.ends_at > $2)
          OR EXISTS (
            SELECT 1 FROM calendar_event_instances i
            WHERE i.event_id = e.id
              AND (
                (i.instance_start < $3 AND i.instance_end > $2)
                OR (
                  i.is_override
                  AND (i.override_payload->>'starts_at' IS NOT NULL OR i.override_payload->>'ends_at' IS NOT NULL)
                  AND CASE
                        WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                        THEN (i.override_payload->>'starts_at')::timestamptz
                        ELSE i.instance_start
                      END < $3
                  AND CASE
                        WHEN pg_input_is_valid(i.override_payload->>'ends_at', 'timestamptz')
                        THEN (i.override_payload->>'ends_at')::timestamptz
                        WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                        THEN (i.override_payload->>'starts_at')::timestamptz + (i.instance_end - i.instance_start)
                        ELSE i.instance_end
                      END > $2
                )
              )
          )
        )
      ORDER BY e.starts_at ASC, e.id ASC
      LIMIT $4
      "#,
    )
    .bind(&other_ws_ids)
    .bind(from)
    .bind(to)
    .bind((CROSS_SOURCE_EVENT_LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(SqlxCalendarRepository::map_db_err)?;

    if source2_rows.len() > CROSS_SOURCE_EVENT_LIMIT {
      return Err(budget_exceeded("cross-workspace event"));
    }

    let source2_candidates: Vec<CandidateEvent> = source2_rows.into_iter().map(map_candidate).collect();
    let source2_ids: Vec<Uuid> = source2_candidates.iter().map(|c| c.event.id).collect();
    let source2_participants = load_participants_map(&mut *tx, &source2_ids).await?;
    let source2_instances = load_instances_map(&mut *tx, &source2_ids, from, to).await?;

    for candidate in &source2_candidates {
      let Some(ev_ws_id) = candidate.event.workspace_id else {
        continue;
      };
      let Some(ws_member_indices) = other_ws_members.get(&ev_ws_id) else {
        continue;
      };
      let participants = source2_participants
        .get(&candidate.event.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);

      let mut applicable: Vec<(usize, bool)> = Vec::new();
      for &idx in ws_member_indices {
        let member = &members[idx];
        let part = find_member_participant(participants, member.user_id, &member.email);
        if is_declined(part) {
          continue;
        }
        if candidate.event.all_members || part.is_some() {
          applicable.push((idx, is_tentative_participant(part)));
        }
      }
      if applicable.is_empty() {
        continue;
      }

      let stored = source2_instances
        .get(&candidate.event.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
      let intervals = project_event_busy_intervals(&mut *tx, candidate, stored, from, to).await?;
      for (idx, part_tentative) in applicable {
        for interval in &intervals {
          let clamped_start = interval.start.max(from);
          let clamped_end = interval.end.min(to);
          if clamped_end <= clamped_start {
            continue;
          }
          members[idx].busy_blocks.push(AvailabilityBusyBlock {
            start: clamped_start,
            end: clamped_end,
            source_kind: AvailabilityBusySource::OtherWorkspace,
            tentative: interval.tentative || part_tentative,
            title: None,
            event_id: None,
          });
        }
      }
    }
  }

  // ── Step E: Source 3 — Opted-in external calendar accounts (anonymized) ───
  if !shared_account_owner.is_empty() {
    let shared_account_ids: Vec<Uuid> = shared_account_owner.keys().copied().collect();
    let source3_rows = sqlx::query(
      r#"
      SELECT e.id, e.origin::text AS origin, e.account_id, e.workspace_id, e.remote_event_id,
             e.starts_at, e.ends_at, e.title, e.description_delta, e.source_doc_id,
             e.all_members, e.tag_id, e.recurrence_parent_id, e.payload, e.updated_at,
             e.etag, e.remote_href,
             (e.recurrence_schedule_id IS NOT NULL) AS has_recurrence_schedule
      FROM calendar_events e
      LEFT JOIN scheduling_schedules s ON s.id = e.recurrence_schedule_id
      WHERE e.account_id = ANY($1)
        AND (e.workspace_id IS NULL OR e.workspace_id <> $4)
        AND (
          (e.recurrence_schedule_id IS NOT NULL AND (s.ends_before IS NULL OR s.ends_before > ($2 - GREATEST(e.ends_at - e.starts_at, interval '0'))))
          OR (e.starts_at < $3 AND e.ends_at > $2)
          OR EXISTS (
            SELECT 1 FROM calendar_event_instances i
            WHERE i.event_id = e.id
              AND (
                (i.instance_start < $3 AND i.instance_end > $2)
                OR (
                  i.is_override
                  AND (i.override_payload->>'starts_at' IS NOT NULL OR i.override_payload->>'ends_at' IS NOT NULL)
                  AND CASE
                        WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                        THEN (i.override_payload->>'starts_at')::timestamptz
                        ELSE i.instance_start
                      END < $3
                  AND CASE
                        WHEN pg_input_is_valid(i.override_payload->>'ends_at', 'timestamptz')
                        THEN (i.override_payload->>'ends_at')::timestamptz
                        WHEN pg_input_is_valid(i.override_payload->>'starts_at', 'timestamptz')
                        THEN (i.override_payload->>'starts_at')::timestamptz + (i.instance_end - i.instance_start)
                        ELSE i.instance_end
                      END > $2
                )
              )
          )
        )
      ORDER BY e.starts_at ASC, e.id ASC
      LIMIT $5
      "#,
    )
    .bind(&shared_account_ids)
    .bind(from)
    .bind(to)
    .bind(workspace_id)
    .bind((CROSS_SOURCE_EVENT_LIMIT + 1) as i64)
    .fetch_all(&mut *tx)
    .await
    .map_err(SqlxCalendarRepository::map_db_err)?;

    if source3_rows.len() > CROSS_SOURCE_EVENT_LIMIT {
      return Err(budget_exceeded("external calendar event"));
    }

    let source3_candidates: Vec<CandidateEvent> = source3_rows.into_iter().map(map_candidate).collect();
    let source3_ids: Vec<Uuid> = source3_candidates.iter().map(|c| c.event.id).collect();
    let source3_participants = load_participants_map(&mut *tx, &source3_ids).await?;
    let source3_instances = load_instances_map(&mut *tx, &source3_ids, from, to).await?;

    for candidate in &source3_candidates {
      if seen_source1_ids.contains(&candidate.event.id) {
        continue;
      }
      let Some(account_id) = candidate.event.account_id else {
        continue;
      };
      let Some(&owner_uid) = shared_account_owner.get(&account_id) else {
        continue;
      };
      let Some(&idx) = member_index.get(&owner_uid) else {
        continue;
      };
      let participants = source3_participants
        .get(&candidate.event.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
      let owner_part = find_member_participant(participants, members[idx].user_id, &members[idx].email);
      if is_declined(owner_part) {
        continue;
      }
      let part_tentative = is_tentative_participant(owner_part);

      let stored = source3_instances
        .get(&candidate.event.id)
        .map(Vec::as_slice)
        .unwrap_or(&[]);
      let intervals = project_event_busy_intervals(&mut *tx, candidate, stored, from, to).await?;
      for interval in &intervals {
        let clamped_start = interval.start.max(from);
        let clamped_end = interval.end.min(to);
        if clamped_end <= clamped_start {
          continue;
        }
        members[idx].busy_blocks.push(AvailabilityBusyBlock {
          start: clamped_start,
          end: clamped_end,
          source_kind: AvailabilityBusySource::ExternalCalendar,
          tentative: interval.tentative || part_tentative,
          title: None,
          event_id: None,
        });
      }
    }
  }

  for member in &mut members {
    member
      .busy_blocks
      .sort_by_key(|block| (block.start, block.end, block.source_kind, block.event_id));
  }

  tx.commit().await.map_err(SqlxCalendarRepository::map_db_err)?;
  Ok(AvailabilitySnapshot {
    members,
    truncated_members_count,
  })
}
