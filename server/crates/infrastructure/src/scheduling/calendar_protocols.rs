// SPDX-License-Identifier: AGPL-3.0-or-later
//! Glirulus 2.1.0 advance admission for recurring meeting protocols (MSA10-05).
//!
//! Mirrors `reminders.rs` (candidate selection over shared Calendar timing,
//! exceptions, pauses, and EXDATEs) and `recurring_task` admission (atomic
//! `scheduling_occurrences` + `workspace_automation_runs` + Glirulus initial
//! snapshot in one PostgreSQL transaction).

use super::*;
use myoxus_application::workspace_automation::calendar_protocol;
use myoxus_domain::entities::{
  CalendarProtocolSchedule, CalendarProtocolScheduleConfig, CalendarProtocolTemplateSource,
};
use sha2::{Digest, Sha256};
use std::collections::BTreeSet;

struct ProtocolCandidate {
  key: DateTime<Utc>,
  starts: DateTime<Utc>,
  ends: DateTime<Utc>,
  all_day: bool,
  target_event_id: Uuid,
}

impl ProtocolCandidate {
  fn admission_at(&self, lead_minutes: i32) -> RepoResult<DateTime<Utc>> {
    self
      .starts
      .checked_sub_signed(Duration::minutes(i64::from(lead_minutes)))
      .ok_or_else(|| blocked("calendarProtocolDateOutOfRange"))
  }
}

fn definition_fingerprint(source: &reminders::Source, definition: &sqlx::postgres::PgRow) -> RepoResult<String> {
  let value = serde_json::json!([
    source.fingerprint,
    definition.get::<i32, _>("lead_minutes"),
    definition.get::<String, _>("template_source_kind"),
    definition.get::<Option<Uuid>, _>("template_revision_id"),
    definition.get::<Option<Uuid>, _>("template_doc_id"),
    definition.get::<Option<String>, _>("folder_id"),
    definition.get::<String, _>("locale"),
    definition.get::<Option<String>, _>("title_pattern"),
    definition.get::<Option<Uuid>, _>("confirmed_by"),
  ]);
  Ok(hex::encode(Sha256::digest(
    serde_json::to_vec(&value).map_err(storage)?,
  )))
}

async fn candidate_in(
  conn: &mut PgConnection,
  source: &reminders::Source,
  definition_id: Uuid,
  definition_created_at: DateTime<Utc>,
) -> RepoResult<Option<ProtocolCandidate>> {
  let event = &source.event;
  if source.parent_cancelled
    || event.payload["status"]
      .as_str()
      .is_some_and(|status| status.eq_ignore_ascii_case("CANCELLED"))
  {
    return Ok(None);
  }
  let Some(timing) = &source.timing else {
    return Ok(None);
  };
  // Any occurrence already admitted (across ANY generation, including pre-consumed
  // occurrence 1 from synchronous `scheduleMeeting` or deleted protocols) OR
  // already linked with `'minutes_for'` is permanently consumed and never recreated.
  let keys: Vec<DateTime<Utc>> = sqlx::query_scalar(
    "SELECT nominal_due_at FROM scheduling_occurrences WHERE schedule_id = $1 \
     UNION \
     SELECT occurrence_start FROM calendar_event_source_links \
      WHERE event_id = $2 AND relation = 'minutes_for' AND occurrence_start IS NOT NULL \
     ORDER BY 1 LIMIT 100001",
  )
  .bind(definition_id)
  .bind(event.id)
  .fetch_all(&mut *conn)
  .await
  .map_err(storage)?;
  if keys.len() > CalculationBudget::default().scans {
    return Err(blocked("calendarProtocolReceiptBudget"));
  }
  let consumed = keys.into_iter().collect::<BTreeSet<_>>();

  // Pause excludes future original keys without rewriting canonical pause intervals.
  let mut delivery_timing = timing.clone();
  if let Some(start) = delivery_timing.paused_at {
    let bound = delivery_timing.pause_key_bound(start);
    delivery_timing.ends_before = Some(delivery_timing.ends_before.map_or(bound, |end| end.min(bound)));
    delivery_timing.paused_at = None;
  }

  // Skip historical occurrences that started before this schedule was enabled
  // so adopting an existing recurring series never backfills past protocols.
  let instance = myoxus_application::calendar::projection::next_reminder_instance_not_before(
    event,
    &delivery_timing,
    &source.exceptions,
    &consumed,
    Some(definition_created_at),
  )
  .map_err(calculation_error)?;
  let Some(instance) = instance else {
    return Ok(None);
  };
  let shown = myoxus_application::calendar::projection::occurrence_event(event, &instance);
  Ok(Some(ProtocolCandidate {
    key: instance.instance_start,
    starts: shown.starts_at,
    ends: shown.ends_at,
    all_day: shown.all_day,
    target_event_id: source
      .child_ids
      .get(&instance.instance_start)
      .copied()
      .unwrap_or(event.id),
  }))
}

async fn update_cursor_in(
  conn: &mut PgConnection,
  source: &reminders::Source,
  definition_id: Uuid,
  lead_minutes: i32,
  definition_created_at: DateTime<Utc>,
) -> RepoResult<()> {
  let (candidate, reason) = match candidate_in(conn, source, definition_id, definition_created_at).await {
    Ok(candidate) => (candidate, None),
    Err(RepositoryError::Validation(reason)) => (None, Some(reason)),
    Err(error) => return Err(error),
  };
  let key = candidate
    .as_ref()
    .map(|candidate| candidate.key)
    .or_else(|| reason.as_ref().map(|_| source.event.starts_at));
  let admission = candidate
    .as_ref()
    .map(|candidate| candidate.admission_at(lead_minutes))
    .transpose()?;
  sqlx::query(
    "UPDATE scheduling_schedules \
        SET next_nominal = $2, \
            next_due_at = $3, \
            next_admission_at = CASE WHEN $5::text IS NOT NULL THEN clock_timestamp() + interval '30 seconds' ELSE $4 END, \
            blocked_reason = $5, \
            updated_at = clock_timestamp() \
      WHERE id = $1",
  )
  .bind(definition_id)
  .bind(
    key
      .map(|key| serde_json::to_value(ScheduleValue::LocalDateTime(key.naive_utc())))
      .transpose()
      .map_err(storage)?,
  )
  .bind(
    candidate
      .as_ref()
      .map(|candidate| candidate.starts)
      .or_else(|| reason.as_ref().map(|_| source.event.starts_at)),
  )
  .bind(admission)
  .bind(reason)
  .execute(conn)
  .await
  .map_err(storage)?;
  Ok(())
}

/// Mark an occurrence slot consumed in `scheduling_occurrences` when its
/// protocol was already created synchronously (e.g. occurrence 1 during
/// `scheduleMeeting`), so Glirulus begins cleanly at occurrence 2.
pub(crate) async fn mark_occurrence_consumed_in(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  definition_id: Uuid,
  original_key: DateTime<Utc>,
) -> RepoResult<()> {
  let nominal = ScheduleValue::LocalDateTime(original_key.naive_utc());
  let occ_id = calendar_protocol_occurrence_id(definition_id, original_key);
  let dispatch_id = calendar_protocol_run_id(occ_id, 1);
  sqlx::query(
    "INSERT INTO scheduling_occurrences(id, schedule_id, nominal_json, nominal_due_at, generation, dispatch_id) \
     VALUES ($1, $2, $3, $4, 1, $5) \
     ON CONFLICT (id) DO NOTHING",
  )
  .bind(occ_id)
  .bind(definition_id)
  .bind(serde_json::to_value(nominal).map_err(storage)?)
  .bind(original_key)
  .bind(dispatch_id)
  .execute(&mut **tx)
  .await
  .map_err(storage)?;
  Ok(())
}

/// Refresh the paired `scheduling_schedules` row and next-admission cursor for
/// a native recurring master (or its child override) inside the caller's Tx.
#[tracing::instrument(skip_all, fields(event_id = %event))]
pub(crate) async fn refresh_event_in(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>, event: Uuid) -> RepoResult<()> {
  let root: Option<Uuid> =
    sqlx::query_scalar("SELECT COALESCE(recurrence_parent_id, id) FROM calendar_events WHERE id = $1")
      .bind(event)
      .fetch_optional(&mut **tx)
      .await
      .map_err(storage)?;
  let Some(root) = root else { return Ok(()) };

  // Lock-free fast check before taking row locks so non-scheduled events pay
  // zero extra locking overhead and canonical lock order
  // (`calendar_events -> calendar_protocol_definitions -> scheduling_schedules`)
  // is strictly preserved.
  let has_definition: bool =
    sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM calendar_protocol_definitions WHERE event_id = $1)")
      .bind(root)
      .fetch_one(&mut **tx)
      .await
      .map_err(storage)?;
  if !has_definition {
    return Ok(());
  }
  let Some(source) = reminders::load_source_in(tx, root, false).await? else {
    return Ok(());
  };
  let definition = sqlx::query("SELECT * FROM calendar_protocol_definitions WHERE event_id = $1 FOR UPDATE")
    .bind(root)
    .fetch_optional(&mut **tx)
    .await
    .map_err(storage)?;
  let Some(definition) = definition else {
    return Ok(());
  };
  let definition_id: Uuid = definition.get("id");
  let workspace_id: Uuid = definition.get("workspace_id");
  let confirmed_by: Option<Uuid> = definition.get("confirmed_by");
  let lead_minutes: i32 = definition.get("lead_minutes");
  let definition_created_at: DateTime<Utc> = definition.get("created_at");
  let fingerprint = definition_fingerprint(&source, &definition)?;
  let target = ScheduleTarget::CalendarProtocol {
    definition_id,
    event_id: root,
    source_fingerprint: Some(fingerprint.clone()),
  };
  let old = sqlx::query("SELECT target_json, generation FROM scheduling_schedules WHERE id = $1 FOR UPDATE")
    .bind(definition_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(storage)?;
  let changed = old.as_ref().is_some_and(|old| {
    old.get::<serde_json::Value, _>("target_json")["source_fingerprint"]
      .as_str()
      .is_some_and(|previous| previous != fingerprint)
  });
  if let Some(old) = &old {
    let previous: ScheduleTarget = serde_json::from_value(old.get("target_json")).map_err(storage)?;
    if !matches!(previous, ScheduleTarget::CalendarProtocol { definition_id: owner, event_id: owner_event, .. } if owner == definition_id && owner_event == root)
    {
      return Err(blocked("calendarProtocolScheduleOwnerMismatch"));
    }
  }
  let generation = old
    .as_ref()
    .map_or(1, |old| old.get::<i64, _>("generation") + i64::from(changed));
  let zone = source
    .timing
    .as_ref()
    .map_or_else(|| "UTC".to_string(), |timing| String::from(timing.zone));
  let (lifecycle, paused_at) = match source.timing.as_ref() {
    Some(timing) if timing.lifecycle == ScheduleLifecycle::Paused => {
      ("paused", Some(timing.paused_at.unwrap_or_else(Utc::now)))
    }
    Some(timing) if timing.lifecycle == ScheduleLifecycle::Active => ("active", None),
    _ => ("ended", None),
  };
  sqlx::query(
    "INSERT INTO scheduling_schedules(id, workspace_id, actor_id, admission_zone, target_json, lifecycle, paused_at, generation) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8) \
     ON CONFLICT (id) DO UPDATE SET \
       workspace_id = EXCLUDED.workspace_id, \
       actor_id = EXCLUDED.actor_id, \
       admission_zone = EXCLUDED.admission_zone, \
       target_json = EXCLUDED.target_json, \
       lifecycle = EXCLUDED.lifecycle, \
       paused_at = EXCLUDED.paused_at, \
       generation = EXCLUDED.generation, \
       revision = scheduling_schedules.revision + CASE WHEN $9 THEN 1 ELSE 0 END, \
       updated_at = clock_timestamp()",
  )
  .bind(definition_id)
  .bind(workspace_id)
  .bind(confirmed_by)
  .bind(zone)
  .bind(serde_json::to_value(target).map_err(storage)?)
  .bind(lifecycle)
  .bind(paused_at)
  .bind(generation)
  .bind(changed)
  .execute(&mut **tx)
  .await
  .map_err(storage)?;
  update_cursor_in(tx, &source, definition_id, lead_minutes, definition_created_at).await?;
  Ok(())
}

/// Upsert a `calendar_protocol_definitions` row and refresh its paired
/// `scheduling_schedules` cursor inside the caller's transaction.
pub(crate) async fn upsert_definition_in(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  event_id: Uuid,
  workspace_id: Uuid,
  confirmed_by: Uuid,
  config: &CalendarProtocolScheduleConfig,
  mark_initial_occurrence: Option<DateTime<Utc>>,
) -> RepoResult<CalendarProtocolSchedule> {
  // Canonical lock order: lock master `calendar_events` BEFORE mutating
  // `calendar_protocol_definitions` or `scheduling_schedules`.
  let master: Option<Uuid> = sqlx::query_scalar(
    "SELECT id FROM calendar_events \
      WHERE id = $1 AND workspace_id = $2 AND origin = 'native' AND recurrence_parent_id IS NULL \
      FOR UPDATE",
  )
  .bind(event_id)
  .bind(workspace_id)
  .fetch_optional(&mut **tx)
  .await
  .map_err(storage)?;
  if master.is_none() {
    return Err(RepositoryError::NotFound("calendar_event"));
  }
  if super::calendar::read_in(tx, event_id).await?.is_none() {
    return Err(RepositoryError::Validation(
      "recurring advance protocol schedule requires a recurring event".to_string(),
    ));
  }

  let (source_kind, revision_id, doc_id) = match &config.template_source {
    CalendarProtocolTemplateSource::RegistryRevision { revision_id } => ("registry_revision", Some(*revision_id), None),
    CalendarProtocolTemplateSource::WorkspaceDoc { doc_id } => ("workspace_doc", None, Some(*doc_id)),
  };
  let new_id = Uuid::new_v4();
  let definition_id: Uuid = sqlx::query_scalar(
    "INSERT INTO calendar_protocol_definitions ( \
       id, event_id, workspace_id, confirmed_by, lead_minutes, \
       template_source_kind, template_revision_id, template_doc_id, \
       folder_id, locale, title_pattern, created_at, updated_at \
     ) \
     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, now(), now()) \
     ON CONFLICT (event_id) DO UPDATE SET \
       confirmed_by = EXCLUDED.confirmed_by, \
       lead_minutes = EXCLUDED.lead_minutes, \
       template_source_kind = EXCLUDED.template_source_kind, \
       template_revision_id = EXCLUDED.template_revision_id, \
       template_doc_id = EXCLUDED.template_doc_id, \
       folder_id = EXCLUDED.folder_id, \
       locale = EXCLUDED.locale, \
       title_pattern = EXCLUDED.title_pattern, \
       updated_at = now() \
     RETURNING id",
  )
  .bind(new_id)
  .bind(event_id)
  .bind(workspace_id)
  .bind(confirmed_by)
  .bind(config.lead_minutes)
  .bind(source_kind)
  .bind(revision_id)
  .bind(doc_id)
  .bind(&config.folder_id)
  .bind(&config.locale)
  .bind(&config.title_pattern)
  .fetch_one(&mut **tx)
  .await
  .map_err(storage)?;

  // Ensure paired `scheduling_schedules` row exists BEFORE inserting an initial
  // `scheduling_occurrences` FK row.
  refresh_event_in(tx, event_id).await?;
  if let Some(initial_key) = mark_initial_occurrence {
    mark_occurrence_consumed_in(tx, definition_id, initial_key).await?;
    refresh_event_in(tx, event_id).await?;
  }
  read_schedule_in(tx, event_id)
    .await?
    .ok_or(RepositoryError::NotFound("calendar_protocol_definition"))
}

/// Inherit a recurring protocol definition onto the new tail master created by
/// a `ThisAndFuture` split, transferring any already-admitted future occurrence
/// receipts (`nominal_due_at >= split_at`) so no occurrence is double-created.
pub(crate) async fn inherit_split_in(
  tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
  original_event_id: Uuid,
  tail_event_id: Uuid,
  split_at: DateTime<Utc>,
) -> RepoResult<()> {
  let original_def = sqlx::query("SELECT * FROM calendar_protocol_definitions WHERE event_id = $1 FOR UPDATE")
    .bind(original_event_id)
    .fetch_optional(&mut **tx)
    .await
    .map_err(storage)?;
  let Some(original_def) = original_def else {
    return Ok(());
  };
  let tail_has_recurrence = super::calendar::read_in(tx, tail_event_id).await?.is_some();
  if tail_has_recurrence {
    let old_id: Uuid = original_def.get("id");
    let new_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO calendar_protocol_definitions ( \
         id, event_id, workspace_id, confirmed_by, lead_minutes, \
         template_source_kind, template_revision_id, template_doc_id, \
         folder_id, locale, title_pattern, created_at, updated_at \
       ) \
       VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, now())",
    )
    .bind(new_id)
    .bind(tail_event_id)
    .bind(original_def.get::<Uuid, _>("workspace_id"))
    .bind(original_def.get::<Option<Uuid>, _>("confirmed_by"))
    .bind(original_def.get::<i32, _>("lead_minutes"))
    .bind(original_def.get::<String, _>("template_source_kind"))
    .bind(original_def.get::<Option<Uuid>, _>("template_revision_id"))
    .bind(original_def.get::<Option<Uuid>, _>("template_doc_id"))
    .bind(original_def.get::<Option<String>, _>("folder_id"))
    .bind(original_def.get::<String, _>("locale"))
    .bind(original_def.get::<Option<String>, _>("title_pattern"))
    .bind(original_def.get::<DateTime<Utc>, _>("created_at"))
    .execute(&mut **tx)
    .await
    .map_err(storage)?;

    // Create paired `scheduling_schedules` row for tail before copying consumed slots.
    refresh_event_in(tx, tail_event_id).await?;

    let prior_future_keys: Vec<DateTime<Utc>> = sqlx::query_scalar(
      "SELECT nominal_due_at FROM scheduling_occurrences \
        WHERE schedule_id = $1 AND nominal_due_at >= $2 \
        ORDER BY nominal_due_at LIMIT 10001",
    )
    .bind(old_id)
    .bind(split_at)
    .fetch_all(&mut **tx)
    .await
    .map_err(storage)?;
    for key in prior_future_keys {
      mark_occurrence_consumed_in(tx, new_id, key).await?;
    }
    refresh_event_in(tx, tail_event_id).await?;
  }
  refresh_event_in(tx, original_event_id).await?;
  Ok(())
}

/// Read the `CalendarProtocolSchedule` projection for a native event (joined
/// with `scheduling_schedules` cursor state and optional workspace doc external key).
pub(crate) async fn read_schedule_in(
  conn: &mut PgConnection,
  event_id: Uuid,
) -> RepoResult<Option<CalendarProtocolSchedule>> {
  let row = sqlx::query(
    "SELECT d.id, d.event_id, d.workspace_id, d.confirmed_by, d.lead_minutes, \
            d.template_source_kind, d.template_revision_id, d.template_doc_id, \
            d.folder_id, d.locale, d.title_pattern, d.created_at, d.updated_at, \
            doc.external_id AS template_doc_external_id, \
            s.next_admission_at, s.blocked_reason \
       FROM calendar_protocol_definitions d \
       LEFT JOIN docs doc ON doc.id = d.template_doc_id AND doc.deleted_at IS NULL \
       LEFT JOIN scheduling_schedules s ON s.id = d.id AND s.target_json->>'kind' = 'calendar_protocol' \
      WHERE d.event_id = $1",
  )
  .bind(event_id)
  .fetch_optional(conn)
  .await
  .map_err(storage)?;
  let Some(row) = row else { return Ok(None) };
  let template_source_kind: String = row.try_get("template_source_kind").map_err(storage)?;
  if !matches!(template_source_kind.as_str(), "registry_revision" | "workspace_doc") {
    return Err(blocked("calendarProtocolTemplateSourceInvalid"));
  }
  Ok(Some(CalendarProtocolSchedule {
    id: row.try_get("id").map_err(storage)?,
    event_id: row.try_get("event_id").map_err(storage)?,
    workspace_id: row.try_get("workspace_id").map_err(storage)?,
    confirmed_by: row.try_get("confirmed_by").map_err(storage)?,
    lead_minutes: row.try_get("lead_minutes").map_err(storage)?,
    template_source_kind,
    template_revision_id: row.try_get("template_revision_id").map_err(storage)?,
    template_doc_id: row.try_get("template_doc_id").map_err(storage)?,
    template_doc_external_id: row.try_get("template_doc_external_id").map_err(storage)?,
    folder_id: row.try_get("folder_id").map_err(storage)?,
    locale: row.try_get("locale").map_err(storage)?,
    title_pattern: row.try_get("title_pattern").map_err(storage)?,
    next_admission_at: row.try_get("next_admission_at").map_err(storage)?,
    blocked_reason: row.try_get("blocked_reason").map_err(storage)?,
    created_at: row.try_get("created_at").map_err(storage)?,
    updated_at: row.try_get("updated_at").map_err(storage)?,
  }))
}

async fn verify_template_readable_in(
  conn: &mut PgConnection,
  workspace_id: Uuid,
  template_source_kind: &str,
  template_revision_id: Option<Uuid>,
  template_doc_id: Option<Uuid>,
) -> RepoResult<()> {
  match template_source_kind {
    "workspace_doc" => {
      let doc_id = template_doc_id.ok_or_else(|| blocked("calendarProtocolTemplateUnavailable"))?;
      let readable: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM docs d \
             JOIN document_template_state s ON s.doc_id = d.id \
            WHERE d.id = $1 AND d.workspace_id = $2 \
              AND d.deleted_at IS NULL AND NOT d.blocked AND NOT d.is_workspace_root \
              AND s.state IN ('seeded', 'managed', 'detached') \
         )",
      )
      .bind(doc_id)
      .bind(workspace_id)
      .fetch_one(conn)
      .await
      .map_err(storage)?;
      if !readable {
        return Err(blocked("calendarProtocolTemplateUnavailable"));
      }
      Ok(())
    }
    "registry_revision" => {
      let rev_id = template_revision_id.ok_or_else(|| blocked("calendarProtocolTemplateUnavailable"))?;
      let readable: bool = sqlx::query_scalar(
        "SELECT EXISTS( \
           SELECT 1 FROM template_revisions r \
             JOIN template_catalog_entries c ON c.id = r.template_id \
             JOIN workspace_template_policies p ON p.template_id = c.id AND p.workspace_id = $2 \
            WHERE r.id = $1 \
              AND r.state IN ('published', 'deprecated') \
              AND c.status = 'active' \
              AND c.source = 'bundle' \
              AND p.is_enabled \
              AND (p.selection_mode <> 'pinned_revision' OR p.selected_revision_id = r.id) \
              AND COALESCE(r.manifest_json->>'purpose', 'template') <> 'guide' \
              AND lower(COALESCE(r.manifest_json->>'kind', 'page')) NOT IN ('presentation', 'diagram') \
         )",
      )
      .bind(rev_id)
      .bind(workspace_id)
      .fetch_one(conn)
      .await
      .map_err(storage)?;
      if !readable {
        return Err(blocked("calendarProtocolTemplateUnavailable"));
      }
      Ok(())
    }
    _ => Err(blocked("calendarProtocolTemplateUnavailable")),
  }
}

impl PgSchedulingRepository {
  #[tracing::instrument(skip_all, fields(schedule_id = %id))]
  pub(super) async fn admit_calendar_protocol(
    &self,
    id: Uuid,
    generation: i64,
    revision: i64,
    now: DateTime<Utc>,
  ) -> RepoResult<Option<usize>> {
    let definition_meta = sqlx::query("SELECT event_id FROM calendar_protocol_definitions WHERE id = $1")
      .bind(id)
      .fetch_optional(&self.pool)
      .await
      .map_err(storage)?;
    let Some(definition_meta) = definition_meta else {
      return Ok(None);
    };
    let event_id: Uuid = definition_meta.get("event_id");

    // Register the constant internal Glirulus definition BEFORE opening the
    // PostgreSQL transaction so no row lock is held across initialization.
    let glirulus_def = calendar_protocol::definition().map_err(|_| blocked("calendarProtocolDefinitionUnavailable"))?;
    self
      .runtime
      .register_definition(glirulus_def.clone())
      .await
      .map_err(|_| blocked("calendarProtocolRuntimeUnavailable"))?;

    let mut tx = self.pool.begin().await.map_err(storage)?;
    let Some(source) = reminders::load_source_in(&mut tx, event_id, false).await? else {
      return Ok(None);
    };
    let definition = sqlx::query("SELECT * FROM calendar_protocol_definitions WHERE id = $1 FOR UPDATE")
      .bind(id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(storage)?;
    let Some(definition) = definition else {
      return Ok(None);
    };
    let current = sqlx::query(
      "SELECT * FROM scheduling_schedules \
        WHERE id = $1 AND generation = $2 AND revision = $3 \
          AND lifecycle = 'active' AND next_admission_at <= $4 \
        FOR UPDATE SKIP LOCKED",
    )
    .bind(id)
    .bind(generation)
    .bind(revision)
    .bind(now)
    .fetch_optional(&mut *tx)
    .await
    .map_err(storage)?;
    let Some(current) = current else {
      return Ok(None);
    };

    let target: ScheduleTarget = serde_json::from_value(current.get("target_json")).map_err(storage)?;
    let ScheduleTarget::CalendarProtocol {
      definition_id,
      event_id: target_event_id,
      source_fingerprint,
    } = target
    else {
      return Err(blocked("calendarProtocolScheduleOwnerMismatch"));
    };
    if definition_id != id || target_event_id != source.event.id {
      return Err(blocked("calendarProtocolScheduleOwnerMismatch"));
    }

    let fingerprint = definition_fingerprint(&source, &definition)?;
    if source_fingerprint.as_deref() != Some(fingerprint.as_str()) {
      refresh_event_in(&mut tx, source.event.id).await?;
      tx.commit().await.map_err(storage)?;
      return Ok(None);
    }

    let lead_minutes: i32 = definition.get("lead_minutes");
    let definition_created_at: DateTime<Utc> = definition.get("created_at");
    let workspace_id: Uuid = definition.get("workspace_id");
    let actor = definition
      .get::<Option<Uuid>, _>("confirmed_by")
      .ok_or_else(|| blocked("calendarProtocolActorUnavailable"))?;
    let template_source_kind: String = definition.get("template_source_kind");
    let template_revision_id: Option<Uuid> = definition.get("template_revision_id");
    let template_doc_id: Option<Uuid> = definition.get("template_doc_id");
    let folder_id: Option<String> = definition.get("folder_id");
    let locale: String = definition.get("locale");
    let title_pattern: Option<String> = definition.get("title_pattern");

    // Verify active actor CreateDoc authority & template readability BEFORE
    // consuming any occurrence slot (failures record `blocked_reason`).
    crate::workflow_runtime::effects::lock_runtime_authority(&mut tx, actor, workspace_id, false)
      .await
      .map_err(|err| match err {
        RepositoryError::Validation(_) => blocked("calendarProtocolActorUnauthorized"),
        other => other,
      })?;
    verify_template_readable_in(
      &mut tx,
      workspace_id,
      &template_source_kind,
      template_revision_id,
      template_doc_id,
    )
    .await?;

    let Some(candidate) = candidate_in(&mut tx, &source, id, definition_created_at).await? else {
      update_cursor_in(&mut tx, &source, id, lead_minutes, definition_created_at).await?;
      tx.commit().await.map_err(storage)?;
      return Ok(Some(0));
    };
    let admission_at = candidate.admission_at(lead_minutes)?;
    if admission_at > now {
      update_cursor_in(&mut tx, &source, id, lead_minutes, definition_created_at).await?;
      tx.commit().await.map_err(storage)?;
      return Ok(Some(0));
    }

    let nominal = ScheduleValue::LocalDateTime(candidate.key.naive_utc());
    let occ_id = calendar_protocol_occurrence_id(id, candidate.key);
    let run_id = calendar_protocol_run_id(occ_id, generation);
    let doc_id = calendar_protocol_doc_id(occ_id);

    let accepted = AcceptedAutomationRun {
      run_id,
      workspace_id,
      actor_id: Some(actor),
      automation_id: None,
      trigger: None,
      recurring_task: None,
      calendar_protocol: Some(AcceptedCalendarProtocol {
        definition_id: id,
        event_id: source.event.id,
        target_event_id: candidate.target_event_id,
        occurrence_id: occ_id,
        scheduling_generation: generation,
        original_key: candidate.key,
        actual_starts_at: candidate.starts,
        actual_ends_at: candidate.ends,
        all_day: candidate.all_day,
        doc_id,
        template_source_kind,
        template_revision_id,
        template_doc_id,
        folder_id,
        locale,
        title_pattern,
      }),
      workspace_setup: None,
      confirmed_request: None,
      document_review: None,
      task_handover: None,
      task_maintenance: None,
      personal_rule: None,
      definition: glirulus_def,
    };

    // Once admitted for an occurrence slot, never replace or re-create it.
    let inserted = sqlx::query(
      "INSERT INTO scheduling_occurrences(id, schedule_id, nominal_json, nominal_due_at, generation, dispatch_id) \
       VALUES ($1, $2, $3, $4, $5, $6) \
       ON CONFLICT (id) DO NOTHING",
    )
    .bind(occ_id)
    .bind(id)
    .bind(serde_json::to_value(nominal).map_err(storage)?)
    .bind(candidate.key)
    .bind(generation)
    .bind(run_id)
    .execute(&mut *tx)
    .await
    .map_err(storage)?;
    if inserted.rows_affected() == 0 {
      update_cursor_in(&mut tx, &source, id, lead_minutes, definition_created_at).await?;
      tx.commit().await.map_err(storage)?;
      return Ok(Some(0));
    }

    sqlx::query(
      "INSERT INTO workspace_automation_runs( \
         id, workspace_id, origin_kind, confirmed_actor_id, idempotency_key, \
         status, accepted_json, scheduling_occurrence_id \
       ) \
       VALUES ($1, $2, 'calendar_protocol', $3, $4, 'queued', $5, $6)",
    )
    .bind(run_id)
    .bind(workspace_id)
    .bind(actor)
    .bind(format!("{occ_id}:{generation}"))
    .bind(serde_json::to_value(&accepted).map_err(storage)?)
    .bind(occ_id)
    .execute(&mut *tx)
    .await
    .map_err(storage)?;

    self
      .runtime
      .create_calendar_protocol_snapshot_in(&mut tx, &accepted)
      .await
      .map_err(|_| blocked("calendarProtocolRuntimeUnavailable"))?;

    sqlx::query("UPDATE scheduling_occurrences SET run_id = $2 WHERE id = $1")
      .bind(occ_id)
      .bind(run_id)
      .execute(&mut *tx)
      .await
      .map_err(storage)?;

    update_cursor_in(&mut tx, &source, id, lead_minutes, definition_created_at).await?;
    tx.commit().await.map_err(storage)?;
    Ok(Some(1))
  }
}

/// Rechecked by the Glirulus effect fence in the caller's transaction (twin of
/// `lock_task_effect`).
pub(crate) async fn lock_protocol_effect(tx: &mut PgConnection, run: &AcceptedAutomationRun) -> RepoResult<()> {
  let protocol = calendar_protocol::validate(run).map_err(|_| blocked("invalidCalendarProtocol"))?;
  let acknowledged: bool = sqlx::query_scalar(
    "SELECT EXISTS( \
       SELECT 1 FROM workspace_automation_actions \
        WHERE run_id = $1 AND node_key = 'action:0' AND effect_key = 'apply' \
          AND status = 'succeeded' AND result_json IS NOT NULL \
     )",
  )
  .bind(run.run_id)
  .fetch_one(&mut *tx)
  .await
  .map_err(storage)?;

  // Preserve canonical lock order (`calendar_events -> scheduling_schedules`)
  // and reject occurrences cancelled, EXDATE-excluded, or suppressed after admission.
  if !acknowledged {
    let master_row =
      sqlx::query("SELECT *, origin::text AS origin FROM calendar_events WHERE id = $1 FOR SHARE NOWAIT")
        .bind(protocol.event_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(storage)?
        .ok_or_else(|| blocked("calendarProtocolEventUnavailable"))?;
    let master = crate::calendar::SqlxCalendarRepository::map_event_base(master_row);
    if master.workspace_id != Some(run.workspace_id)
      || master.origin != myoxus_domain::entities::CalendarEventOrigin::Native
      || master.payload["status"]
        .as_str()
        .is_some_and(|status| status.eq_ignore_ascii_case("CANCELLED"))
    {
      return Err(blocked("calendarProtocolOccurrenceCancelled"));
    }
    let Some(timing) = super::calendar::read_in(tx, protocol.event_id).await? else {
      return Err(blocked("calendarProtocolScheduleUnavailable"));
    };
    if timing.suppresses(protocol.original_key) {
      return Err(blocked("calendarProtocolOccurrenceSuppressed"));
    }
    let children = sqlx::query(
      "SELECT *, origin::text AS origin FROM calendar_events \
        WHERE recurrence_parent_id = $1 \
        ORDER BY id LIMIT 10001 \
        FOR SHARE NOWAIT",
    )
    .bind(protocol.event_id)
    .fetch_all(&mut *tx)
    .await
    .map_err(storage)?;
    let mut matched_child = None;
    for child_row in children {
      let child = crate::calendar::SqlxCalendarRepository::map_event_base(child_row);
      if let Some(raw_key) = child.payload["recurrenceId"].as_str()
        && let Ok(parsed) = myoxus_application::calendar::projection::original_key(raw_key)
        && parsed == protocol.original_key
      {
        matched_child = Some(child);
        break;
      }
    }
    if let Some(child) = matched_child {
      if child.payload["status"]
        .as_str()
        .is_some_and(|status| status.eq_ignore_ascii_case("CANCELLED"))
      {
        return Err(blocked("calendarProtocolOccurrenceCancelled"));
      }
    } else {
      let excluded =
        myoxus_application::calendar::projection::original_key_is_excluded(&master, timing.zone, protocol.original_key)
          .map_err(calculation_error)?;
      let instance_cancelled: Option<bool> = sqlx::query_scalar(
        "SELECT is_cancelled FROM calendar_event_instances WHERE event_id = $1 AND instance_start = $2",
      )
      .bind(protocol.event_id)
      .bind(protocol.original_key)
      .fetch_optional(&mut *tx)
      .await
      .map_err(storage)?;
      if excluded || instance_cancelled == Some(true) {
        return Err(blocked("calendarProtocolOccurrenceCancelled"));
      }
    }
  }

  let row = sqlx::query(
    "SELECT s.lifecycle, s.actor_id, s.workspace_id, s.target_json, \
            o.generation AS occurrence_generation, o.dispatch_id, o.nominal_json, o.nominal_due_at \
       FROM scheduling_schedules s \
       JOIN scheduling_occurrences o ON o.schedule_id = s.id \
      WHERE s.id = $1 AND o.id = $2 \
      FOR SHARE OF s, o NOWAIT",
  )
  .bind(protocol.definition_id)
  .bind(protocol.occurrence_id)
  .fetch_optional(&mut *tx)
  .await
  .map_err(storage)?
  .ok_or_else(|| blocked("calendarProtocolScheduleUnavailable"))?;

  let target: ScheduleTarget = serde_json::from_value(row.try_get("target_json").map_err(storage)?).map_err(storage)?;
  let target_matches = matches!(
    target,
    ScheduleTarget::CalendarProtocol {
      definition_id,
      event_id,
      ..
    } if definition_id == protocol.definition_id && event_id == protocol.event_id
  );
  let expected_nominal =
    serde_json::to_value(ScheduleValue::LocalDateTime(protocol.original_key.naive_utc())).map_err(storage)?;
  if (!acknowledged
    && (row.try_get::<Option<Uuid>, _>("actor_id").map_err(storage)? != run.actor_id
      || row.try_get::<String, _>("lifecycle").map_err(storage)? != "active"))
    || !target_matches
    || row.try_get::<Uuid, _>("workspace_id").map_err(storage)? != run.workspace_id
    || row.try_get::<i64, _>("occurrence_generation").map_err(storage)? != protocol.scheduling_generation
    || row.try_get::<Uuid, _>("dispatch_id").map_err(storage)? != run.run_id
    || row.try_get::<serde_json::Value, _>("nominal_json").map_err(storage)? != expected_nominal
    || row.try_get::<DateTime<Utc>, _>("nominal_due_at").map_err(storage)? != protocol.original_key
  {
    return Err(blocked("calendarProtocolScheduleChanged"));
  }
  Ok(())
}
