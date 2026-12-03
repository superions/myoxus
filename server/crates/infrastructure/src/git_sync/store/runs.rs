// SPDX-License-Identifier: AGPL-3.0-or-later
//! Sync run admission, dispatch, conflict, and version-link persistence.

use sqlx::Row;
use tracing::{debug, instrument, trace};
use uuid::Uuid;

use myoxus_application::git_sync::GitSyncLifecyclePolicy;
use myoxus_application::scheduling::cron::CronSchedule;
use myoxus_domain::git_sync::{
  ConflictResolution, ErrorClass, GitSyncConflict, GitSyncFileConflict, GitSyncRun, GitSyncRunSource,
  GitSyncVersionLink, RunStatus, SyncDirection, TriggerMode,
};
use myoxus_domain::scheduling::CronMisfirePolicy;

use super::types::{
  GitSyncCronAdmission, GitSyncResult, GitSyncStoreError, PendingGitSyncDispatch, parse_run_source,
  parse_sync_direction,
};
use super::{SqlxGitSyncStore, conflict_observation};

impl SqlxGitSyncStore {
  // ── Run Operations ───────────────────────────────────────────────────

  /// Insert a new sync run.
  #[instrument(skip(self), fields(run_id = %run.id, status = %run.status))]
  pub async fn create_run(&self, run: &GitSyncRun) -> GitSyncResult<GitSyncRun> {
    let error_class_str = run.error_class.map(|ec| ec.to_string());

    let row = sqlx::query(
      r#"
            INSERT INTO git_sync_runs
                (id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                 commit_before, commit_after, observed_remote_oid,
                 reconciliation_required, reconciliation_reason,
                 docs_created, docs_updated, docs_deleted, conflicts_found,
                 error_message, error_class, job_id)
            VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, $16, $17, $18, $19, $20)
            RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                      commit_before, commit_after, observed_remote_oid,
                      reconciliation_required, reconciliation_reason,
                      docs_created, docs_updated, docs_deleted, conflicts_found,
                      error_message, error_class, job_id
            "#,
    )
    .bind(run.id)
    .bind(run.profile_id)
    .bind(run.direction.to_string())
    .bind(run.trigger_source.to_string())
    .bind(run.scheduled_for)
    .bind(run.status.to_string())
    .bind(run.started_at)
    .bind(run.finished_at)
    .bind(&run.commit_before)
    .bind(&run.commit_after)
    .bind(&run.observed_remote_oid)
    .bind(run.reconciliation_required)
    .bind(&run.reconciliation_reason)
    .bind(run.docs_created)
    .bind(run.docs_updated)
    .bind(run.docs_deleted)
    .bind(run.conflicts_found)
    .bind(&run.error_message)
    .bind(&error_class_str)
    .bind(&run.job_id)
    .fetch_one(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result = Self::map_run_row(row)?;
    debug!(run_id = %result.id, "sync run created");
    Ok(result)
  }

  /// Create a pending manual run unless an unfinished run already exists.
  ///
  /// GraphQL, CLI and later webhook code use this method so trigger ingress
  /// paths share the same dedupe boundary. The runner still owns execution and
  /// final status transitions; this method only creates the queue-visible run
  /// marker when no `Pending`/`Running` run is already active for the profile.
  #[instrument(skip(self), fields(profile_id = %profile_id, direction = %direction))]
  pub async fn create_pending_run_if_absent(
    &self,
    profile_id: Uuid,
    direction: SyncDirection,
    trigger_source: GitSyncRunSource,
  ) -> GitSyncResult<(GitSyncRun, bool)> {
    if trigger_source == GitSyncRunSource::Polling {
      return Err(GitSyncStoreError::Validation(
        "Polling Run admission requires its shared schedule".into(),
      ));
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // Profile lifecycle updates take the same row lock. A trigger can
    // therefore never admit work from configuration that is concurrently
    // being replaced or disabled.
    let profile_exists =
      sqlx::query_scalar::<_, bool>("SELECT enabled FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
        .bind(profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or(GitSyncStoreError::NotFound)?;
    if !profile_exists {
      return Err(GitSyncStoreError::Validation(
        "cannot admit work for a disabled Git-Sync profile".to_string(),
      ));
    }
    let rotation_in_progress = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_token_rotation rotation
         JOIN git_sync_credentials credential ON credential.profile_id = rotation.profile_id
         JOIN git_sync_profiles consumer ON consumer.credential_id = credential.id
         WHERE consumer.id = $1 AND rotation.state = 'Rotating'
        )",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotation_in_progress {
      return Err(GitSyncStoreError::Validation(
        "cannot admit a Git-Sync run while token rotation is active".to_string(),
      ));
    }

    let inserted = sqlx::query(
      r#"
      INSERT INTO git_sync_runs
          (id, profile_id, direction, trigger_source, status, started_at,
           docs_created, docs_updated, docs_deleted, conflicts_found)
      VALUES (gen_random_uuid(), $1, $2, $3, 'Pending', now(), 0, 0, 0, 0)
      ON CONFLICT (profile_id) WHERE status IN ('Pending', 'Running')
      DO NOTHING
      RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                commit_before, commit_after, observed_remote_oid,
                reconciliation_required, reconciliation_reason,
                docs_created, docs_updated, docs_deleted, conflicts_found,
                error_message, error_class, job_id
      "#,
    )
    .bind(profile_id)
    .bind(direction.to_string())
    .bind(trigger_source.to_string())
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    if let Some(row) = inserted {
      let run = Self::map_run_row(row)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      debug!(run_id = %run.id, "pending sync run created");
      return Ok((run, true));
    }

    let row = sqlx::query(
      r#"
      SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
             commit_before, commit_after, observed_remote_oid,
             reconciliation_required, reconciliation_reason,
             docs_created, docs_updated, docs_deleted, conflicts_found,
             error_message, error_class, job_id,
             trigger_source
      FROM git_sync_runs
      WHERE profile_id = $1 AND status IN ('Pending', 'Running')
      ORDER BY CASE status WHEN 'Running' THEN 0 ELSE 1 END, started_at, id
      LIMIT 1
      "#,
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let existing_direction = parse_sync_direction(&row.get::<String, _>("direction"))?;
    let existing_trigger = parse_run_source(&row.get::<String, _>("trigger_source"))?;
    if existing_direction != direction || existing_trigger != trigger_source {
      return Err(GitSyncStoreError::UnfinishedRunConflict {
        existing_direction,
        existing_trigger,
        requested_direction: direction,
        requested_trigger: trigger_source,
      });
    }
    let run = Self::map_run_row(row)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(run_id = %run.id, "unfinished sync run reused");
    Ok((run, false))
  }

  /// Assign a committed history capture to an outgoing run under the profile
  /// lifecycle lock. A conflicting/running source leaves the receipt pending
  /// for the scheduler's next drain pass.
  #[instrument(skip(self, lifecycle_policy), fields(%profile_id, history_id, generation))]
  pub async fn admit_history_capture(
    &self,
    profile_id: Uuid,
    history_id: i64,
    generation: i64,
    lifecycle_policy: &GitSyncLifecyclePolicy,
  ) -> GitSyncResult<Option<GitSyncRun>> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let current_generation: Option<i64> =
      sqlx::query_scalar("SELECT activation_generation FROM git_sync_profiles WHERE id=$1 FOR UPDATE")
        .bind(profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    let Some(current_generation) = current_generation else {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    };
    let profile = Self::profile_in(&mut tx, profile_id).await?;

    let receipt = sqlx::query(
      "SELECT assigned_run_id, discarded_at FROM git_sync_history_capture_receipts
       WHERE profile_id = $1 AND history_id = $2 FOR UPDATE",
    )
    .bind(profile_id)
    .bind(history_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some(receipt) = receipt else {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    };
    if receipt.get::<Option<Uuid>, _>("assigned_run_id").is_some()
      || receipt
        .get::<Option<chrono::DateTime<chrono::Utc>>, _>("discarded_at")
        .is_some()
    {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    }

    let permanently_ineligible = generation != current_generation
      || !profile.enabled
      || profile.trigger_mode != TriggerMode::HistoryCapture
      || profile.sync_direction == SyncDirection::GitToMyoxus;
    if permanently_ineligible {
      sqlx::query(
        "UPDATE git_sync_history_capture_receipts SET discarded_at = now()
         WHERE profile_id = $1 AND history_id = $2 AND assigned_run_id IS NULL",
      )
      .bind(profile_id)
      .bind(history_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    }
    if lifecycle_policy.validate_profile(&profile).is_err()
      || !lifecycle_policy
        .allowed_directions
        .contains(&SyncDirection::MyoxusToGit)
    {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    }
    let rotation_in_progress = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(SELECT 1 FROM git_token_rotation rotation
         JOIN git_sync_credentials credential ON credential.profile_id = rotation.profile_id
         JOIN git_sync_profiles consumer ON consumer.credential_id = credential.id
         WHERE consumer.id = $1 AND rotation.state = 'Rotating')",
    )
    .bind(profile_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if rotation_in_progress {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    }

    let unfinished = sqlx::query(
      "SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
              commit_before, commit_after, observed_remote_oid, reconciliation_required, reconciliation_reason,
              docs_created, docs_updated, docs_deleted, conflicts_found, error_message, error_class, job_id
       FROM git_sync_runs WHERE profile_id = $1 AND status IN ('Pending', 'Running')
       ORDER BY CASE status WHEN 'Running' THEN 0 ELSE 1 END, started_at, id LIMIT 1",
    )
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let run = if let Some(row) = unfinished {
      let existing = Self::map_run_row(row)?;
      if existing.status != RunStatus::Pending
        || existing.trigger_source != GitSyncRunSource::HistoryCapture
        || existing.direction != SyncDirection::MyoxusToGit
      {
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(None);
      }
      existing
    } else {
      let row = sqlx::query(
        "INSERT INTO git_sync_runs
           (id, profile_id, direction, trigger_source, status, started_at,
            docs_created, docs_updated, docs_deleted, conflicts_found)
         VALUES (gen_random_uuid(), $1, 'MyoxusToGit', 'HistoryCapture', 'Pending', now(), 0, 0, 0, 0)
         RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                   commit_before, commit_after, observed_remote_oid, reconciliation_required, reconciliation_reason,
                   docs_created, docs_updated, docs_deleted, conflicts_found, error_message, error_class, job_id",
      )
      .bind(profile_id)
      .fetch_one(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
      Self::map_run_row(row)?
    };

    // Coalesce all receipts that were committed before this run is claimed.
    sqlx::query(
      "UPDATE git_sync_history_capture_receipts
       SET assigned_run_id = $3, assigned_at = now()
       WHERE profile_id = $1 AND activation_generation = $2
         AND assigned_run_id IS NULL AND discarded_at IS NULL",
    )
    .bind(profile_id)
    .bind(current_generation)
    .bind(run.id)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Some(run))
  }

  /// Recover durable capture receipts independently of outbox/Redis delivery.
  pub async fn drain_history_capture_intents(
    &self,
    lifecycle_policy: &GitSyncLifecyclePolicy,
    limit: i64,
  ) -> GitSyncResult<Vec<GitSyncRun>> {
    let candidates: Vec<(Uuid, i64, i64)> = sqlx::query_as(
      "SELECT profile_id, history_id, activation_generation
       FROM git_sync_history_capture_receipts
       WHERE assigned_run_id IS NULL AND discarded_at IS NULL
       ORDER BY created_at, profile_id, history_id LIMIT $1",
    )
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    let mut runs = Vec::new();
    for (profile_id, history_id, generation) in candidates {
      if let Some(run) = self
        .admit_history_capture(profile_id, history_id, generation, lifecycle_policy)
        .await?
        && !runs.iter().any(|existing: &GitSyncRun| existing.id == run.id)
      {
        runs.push(run);
      }
    }
    Ok(runs)
  }

  /// Atomically advance one shared due cursor and admit its native Cron Run.
  ///
  /// The profile row is the durable scheduling lock. Callers may invoke this
  /// concurrently from shared scheduling replicas. Lock the profile before its
  /// shared schedule so native lifecycle/credential writers keep their order.
  #[instrument(skip(self, lifecycle_policy), fields(%now))]
  pub async fn admit_cron_slot(
    &self,
    profile_id: Uuid,
    generation: i64,
    revision: i64,
    now: chrono::DateTime<chrono::Utc>,
    lifecycle_policy: &GitSyncLifecyclePolicy,
  ) -> GitSyncResult<Option<GitSyncCronAdmission>> {
    if !lifecycle_policy.enabled || !lifecycle_policy.auto_sync_allowed {
      return Ok(None);
    }

    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let row = sqlx::query(
      r#"
      SELECT id
      FROM git_sync_profiles
      WHERE id=$1 AND enabled = true
        AND trigger_mode = 'Cron'
      FOR UPDATE SKIP LOCKED
      "#,
    )
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let Some(_row) = row else {
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(None);
    };
    let profile = Self::profile_in(&mut tx, profile_id).await?;
    let timing=sqlx::query("SELECT next_due_at,pending_due_at FROM scheduling_schedules WHERE id=$1 AND generation=$2 AND revision=$3 AND lifecycle='active' AND next_admission_at<=$4 AND target_json->>'kind'='git_cron' AND target_json->>'profile_id'=$1::text FOR UPDATE")
      .bind(profile_id).bind(generation).bind(revision).bind(now).fetch_optional(&mut *tx).await.map_err(Self::map_db_err)?;
    let Some(timing) = timing else { return Ok(None) };
    let expression = profile
      .cron_expression
      .as_deref()
      .ok_or_else(|| GitSyncStoreError::Validation("Cron profile has no expression".into()))?;
    let timezone = profile
      .cron_timezone
      .as_deref()
      .ok_or_else(|| GitSyncStoreError::Validation("Cron profile has no timezone".into()))?;
    let policy = profile
      .cron_misfire_policy
      .ok_or_else(|| GitSyncStoreError::Validation("Cron profile has no misfire policy".into()))?;
    let next = timing
      .get::<Option<chrono::DateTime<chrono::Utc>>, _>("next_due_at")
      .ok_or_else(|| GitSyncStoreError::Validation("enabled Cron profile has no next occurrence".into()))?;
    let schedule =
      CronSchedule::parse(expression, timezone).map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    let policy_denial = lifecycle_policy
      .validate_profile(&profile)
      .err()
      .map(|error| error.message);
    let policy_allowed = policy_denial.is_none();
    let unfinished = sqlx::query_scalar::<_, bool>(
      "SELECT EXISTS(
         SELECT 1 FROM git_sync_runs
         WHERE profile_id = $1 AND status IN ('Pending', 'Running')
        ) OR EXISTS(
          SELECT 1 FROM git_token_rotation rotation
          JOIN git_sync_credentials credential ON credential.profile_id = rotation.profile_id
          JOIN git_sync_profiles consumer ON consumer.credential_id = credential.id
          WHERE consumer.id = $1 AND rotation.state = 'Rotating'
        )",
    )
    .bind(profile.id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let decision = schedule
      .decide_due(
        now,
        next,
        timing.get("pending_due_at"),
        if policy_allowed {
          policy
        } else {
          CronMisfirePolicy::Skip
        },
        unfinished,
      )
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;

    // Retain an overdue RunOnce slot without letting a busy native Run pin the
    // oldest shared batch. This is admission backoff, not a rewritten UTC slot.
    let next_admission = if unfinished && decision.pending_misfire_scheduled_for.is_some_and(|slot| slot <= now) {
      decision.next_scheduled_at.min(now + chrono::Duration::seconds(30))
    } else {
      decision
        .pending_misfire_scheduled_for
        .map_or(decision.next_scheduled_at, |pending| {
          pending.min(decision.next_scheduled_at)
        })
    };
    sqlx::query(
      "UPDATE scheduling_schedules
       SET next_due_at=$2,pending_due_at=$3,next_nominal=$4,next_admission_at=$5,
           revision=revision+1,blocked_reason=NULL,updated_at=clock_timestamp()
       WHERE id = $1",
    )
    .bind(profile.id)
    .bind(decision.next_scheduled_at)
    .bind(decision.pending_misfire_scheduled_for)
    .bind(
      serde_json::to_value(myoxus_domain::scheduling::ScheduleValue::LocalDateTime(
        decision.next_scheduled_at.naive_utc(),
      ))
      .map_err(|_| GitSyncStoreError::Validation("invalid Cron cursor".into()))?,
    )
    .bind(next_admission)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;

    let run = if policy_allowed && let Some(scheduled_for) = decision.run_scheduled_for {
      sqlx::query(
        r#"
        INSERT INTO git_sync_runs
          (id, profile_id, direction, trigger_source, scheduled_for, status,
           started_at, docs_created, docs_updated, docs_deleted, conflicts_found)
        VALUES
          (gen_random_uuid(), $1, $2, 'Cron', $3, 'Pending', $4, 0, 0, 0, 0)
        ON CONFLICT (profile_id, trigger_source, scheduled_for)
          WHERE scheduled_for IS NOT NULL
        DO NOTHING
        RETURNING id, profile_id, direction, trigger_source, scheduled_for,
                  status, started_at, finished_at, commit_before, commit_after,
                  observed_remote_oid, reconciliation_required,
                  reconciliation_reason, docs_created, docs_updated,
                  docs_deleted, conflicts_found, error_message, error_class,
                  job_id
        "#,
      )
      .bind(profile.id)
      .bind(profile.sync_direction.to_string())
      .bind(scheduled_for)
      .bind(now)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .map(Self::map_run_row)
      .transpose()?
    } else {
      None
    };

    if let Some(run) = &run {
      crate::scheduling::git_cron::record_run_in(
        &mut tx,
        profile_id,
        generation,
        run
          .scheduled_for
          .ok_or_else(|| GitSyncStoreError::Validation("Cron slot missing".into()))?,
        run,
      )
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Some(GitSyncCronAdmission {
      profile_id: profile.id,
      run,
      skipped_occurrences: decision.skipped_occurrences,
      pending_misfire_scheduled_for: decision.pending_misfire_scheduled_for,
      policy_denial,
    }))
  }

  /// Shared interval admission keeps native unfinished-Run and rotation
  /// exclusion. The Run activity hook reanchors timing in this transaction;
  /// receiver retries never create a second automatic Run.
  #[instrument(skip_all,fields(%profile_id,%schedule_id))]
  pub async fn admit_polling_slot(
    &self,
    schedule_id: Uuid,
    profile_id: Uuid,
    generation: i64,
    revision: i64,
    now: chrono::DateTime<chrono::Utc>,
    policy: &GitSyncLifecyclePolicy,
  ) -> GitSyncResult<Option<usize>> {
    if !policy.enabled || !policy.auto_sync_allowed {
      return Ok(None);
    }
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let locked = sqlx::query_scalar::<_, Uuid>(
      "SELECT id FROM git_sync_profiles WHERE id=$1 AND enabled AND trigger_mode='Polling' FOR UPDATE SKIP LOCKED",
    )
    .bind(profile_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if locked.is_none() {
      return Ok(None);
    }
    let profile = Self::profile_in(&mut tx, profile_id).await?;
    policy
      .validate_profile(&profile)
      .map_err(|_| GitSyncStoreError::Validation("Polling policy denied".into()))?;
    let due:Option<chrono::DateTime<chrono::Utc>>=sqlx::query_scalar("SELECT next_due_at FROM scheduling_schedules WHERE id=$1 AND target_json->>'kind'='git_polling' AND target_json->>'profile_id'=$2 AND generation=$3 AND revision=$4 AND lifecycle='active' AND next_admission_at<=$5 AND interval_seconds=$6 FOR UPDATE")
      .bind(schedule_id).bind(profile_id.to_string()).bind(generation).bind(revision).bind(now).bind(profile.polling_interval_secs).fetch_optional(&mut *tx).await.map_err(Self::map_db_err)?;
    let Some(due) = due else { return Ok(None) };
    let busy:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM git_sync_runs WHERE profile_id=$1 AND status IN('Pending','Running')) OR EXISTS(SELECT 1 FROM git_token_rotation rotation JOIN git_sync_credentials credential ON credential.profile_id=rotation.profile_id JOIN git_sync_profiles consumer ON consumer.credential_id=credential.id WHERE consumer.id=$1 AND rotation.state='Rotating')")
      .bind(profile_id).fetch_one(&mut *tx).await.map_err(Self::map_db_err)?;
    if busy {
      sqlx::query("UPDATE scheduling_schedules SET next_admission_at=$2,revision=revision+1 WHERE id=$1")
        .bind(schedule_id)
        .bind(now + chrono::Duration::seconds(30))
        .execute(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
      tx.commit().await.map_err(Self::map_db_err)?;
      return Ok(Some(0));
    }
    let row=sqlx::query("INSERT INTO git_sync_runs(id,profile_id,direction,trigger_source,status,started_at) VALUES(gen_random_uuid(),$1,$2,'Polling','Pending',$3) RETURNING *")
      .bind(profile_id).bind(profile.sync_direction.to_string()).bind(now).fetch_one(&mut *tx).await.map_err(Self::map_db_err)?;
    let run = Self::map_run_row(row)?;
    crate::scheduling::git_cron::record_run_in(&mut tx, schedule_id, generation, due, &run)
      .await
      .map_err(|error| GitSyncStoreError::Validation(error.to_string()))?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(Some(1))
  }

  #[instrument(skip(self), fields(run_id = %run_id, job_id))]
  pub async fn persist_dispatch_job_id(&self, run_id: Uuid, job_id: &str) -> GitSyncResult<GitSyncRun> {
    let row = sqlx::query(
      r#"
      UPDATE git_sync_runs
      SET job_id = $2
      WHERE id = $1
        AND status = 'Pending'
        AND (job_id IS NULL OR job_id = $2)
      RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                commit_before, commit_after, observed_remote_oid,
                reconciliation_required, reconciliation_reason,
                docs_created, docs_updated, docs_deleted, conflicts_found,
                error_message, error_class, job_id
      "#,
    )
    .bind(run_id)
    .bind(job_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;
    Self::map_run_row(row)
  }

  #[instrument(skip(self))]
  pub async fn list_pending_dispatches(&self, limit: i64) -> GitSyncResult<Vec<PendingGitSyncDispatch>> {
    let rows = sqlx::query(
      r#"
      SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
             commit_before, commit_after, observed_remote_oid,
             reconciliation_required, reconciliation_reason,
             docs_created, docs_updated, docs_deleted, conflicts_found,
             error_message, error_class, job_id,
             trigger_source
      FROM git_sync_runs
      WHERE status = 'Pending'
      ORDER BY started_at, id
      LIMIT $1
      "#,
    )
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    rows
      .into_iter()
      .map(|row| {
        Ok(PendingGitSyncDispatch {
          run: Self::map_run_row(row)?,
        })
      })
      .collect()
  }

  #[instrument(skip(self), fields(%run_id, %profile_id, %direction, %trigger_source, job_id))]
  pub async fn claim_pending_run(
    &self,
    run_id: Uuid,
    profile_id: Uuid,
    direction: SyncDirection,
    trigger_source: GitSyncRunSource,
    job_id: &str,
  ) -> GitSyncResult<Option<GitSyncRun>> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    // Serialize claim with profile updates and credential rotation. Once this
    // row lock is released as Running, lifecycle mutation will refuse to
    // proceed until the run reaches a terminal state.
    let profile_exists =
      sqlx::query_scalar::<_, bool>("SELECT enabled FROM git_sync_profiles WHERE id = $1 FOR UPDATE")
        .bind(profile_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
    if profile_exists.is_none() {
      tx.rollback().await.map_err(Self::map_db_err)?;
      return Ok(None);
    }

    let row = sqlx::query(
      r#"
      UPDATE git_sync_runs r
      SET status = 'Running',
          started_at = now(),
          finished_at = NULL,
          error_message = NULL,
          error_class = NULL
      FROM git_sync_profiles p
      WHERE r.id = $1
        AND r.profile_id = $2
        AND r.direction = $3
        AND r.trigger_source = $4
        AND r.job_id = $5
        AND r.status = 'Pending'
        AND p.id = r.profile_id
        AND p.enabled = true
        AND (
          (r.trigger_source = 'HistoryCapture'
            AND r.direction = 'MyoxusToGit'
            AND p.sync_direction IN ('MyoxusToGit', 'Bidirectional'))
          OR (r.trigger_source <> 'HistoryCapture' AND p.sync_direction = r.direction)
        )
        AND (
          r.trigger_source = 'Manual'
          OR p.trigger_mode = r.trigger_source
        )
        AND (r.trigger_source <> 'Polling' OR p.polling_interval_secs > 0)
        AND (r.trigger_source <> 'Cron' OR (r.scheduled_for IS NOT NULL
          AND EXISTS(SELECT 1 FROM scheduling_occurrences slot
            WHERE slot.schedule_id=r.profile_id AND slot.dispatch_id=r.id
              AND slot.nominal_due_at=r.scheduled_for)))
      RETURNING r.id, r.profile_id, r.direction, r.trigger_source, r.status, r.started_at,
                r.scheduled_for, r.finished_at, r.commit_before, r.commit_after,
                r.observed_remote_oid, r.reconciliation_required,
                r.reconciliation_reason, r.docs_created, r.docs_updated,
                r.docs_deleted, r.conflicts_found, r.error_message,
                r.error_class, r.job_id
      "#,
    )
    .bind(run_id)
    .bind(profile_id)
    .bind(direction.to_string())
    .bind(trigger_source.to_string())
    .bind(job_id)
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    let run = row.map(Self::map_run_row).transpose()?;
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(run)
  }

  #[instrument(skip(self), fields(%run_id, job_id))]
  pub async fn release_run_for_retry(
    &self,
    run_id: Uuid,
    job_id: &str,
    error_message: &str,
    error_class: ErrorClass,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let result = sqlx::query(
      r#"
      UPDATE git_sync_runs
      SET status = 'Pending',
          finished_at = NULL,
          error_message = $3,
          error_class = $4
      WHERE id = $1
        AND job_id = $2
        AND status = 'Running'
      "#,
    )
    .bind(run_id)
    .bind(job_id)
    .bind(error_message)
    .bind(error_class.to_string())
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() == 1 {
      sqlx::query(
        "UPDATE git_sync_partial_items
         SET status = 'Pending', error_class = NULL, error_message = NULL,
             updated_at = now()
         WHERE last_run_id = $1 AND status = 'Running'",
      )
      .bind(run_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }

  /// Correlate a claimed run with the authenticated remote revision observed
  /// before any working-tree mutation. This is the recovery baseline for a
  /// process that dies between a verified push and SQL finalization.
  #[instrument(skip(self), fields(%run_id, job_id, source_oid))]
  pub async fn record_running_source_oid(&self, run_id: Uuid, job_id: &str, source_oid: &str) -> GitSyncResult<bool> {
    let result = sqlx::query(
      "UPDATE git_sync_runs
       SET commit_before = $3
       WHERE id = $1 AND job_id = $2 AND status = 'Running'",
    )
    .bind(run_id)
    .bind(job_id)
    .bind(source_oid)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }

  /// List old in-flight runs for startup/operations reconciliation. The caller
  /// must still inspect the authenticated remote before choosing the terminal
  /// state.
  #[instrument(skip(self))]
  pub async fn list_stale_running_runs(
    &self,
    older_than: chrono::DateTime<chrono::Utc>,
    limit: i64,
  ) -> GitSyncResult<Vec<GitSyncRun>> {
    let rows = sqlx::query(
      "SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
              commit_before, commit_after, observed_remote_oid,
              reconciliation_required, reconciliation_reason,
              docs_created, docs_updated, docs_deleted, conflicts_found,
              error_message, error_class, job_id
       FROM git_sync_runs
       WHERE status = 'Running' AND started_at < $1
       ORDER BY started_at, id
       LIMIT $2",
    )
    .bind(older_than)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    rows.into_iter().map(Self::map_run_row).collect()
  }

  /// Terminalize a stale run only when the authenticated remote still equals
  /// its recorded source revision. A moved remote must use
  /// `mark_reconciliation_required` instead.
  #[instrument(skip(self, reason), fields(%run_id, %profile_id, job_id, observed_remote_oid))]
  pub async fn fail_stale_running_run_without_remote_change(
    &self,
    run_id: Uuid,
    profile_id: Uuid,
    job_id: &str,
    observed_remote_oid: &str,
    reason: &str,
  ) -> GitSyncResult<bool> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let result = sqlx::query(
      "UPDATE git_sync_runs
       SET status = 'Failed', finished_at = now(), commit_after = NULL,
           observed_remote_oid = $4, reconciliation_required = false,
           reconciliation_reason = NULL, error_message = $5,
           error_class = 'InternalError'
       WHERE id = $1 AND profile_id = $2 AND status = 'Running'
         AND job_id = $3 AND commit_before = $4",
    )
    .bind(run_id)
    .bind(profile_id)
    .bind(job_id)
    .bind(observed_remote_oid)
    .bind(reason)
    .execute(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if result.rows_affected() == 1 {
      sqlx::query(
        "UPDATE git_sync_partial_items
         SET status = 'Pending', error_class = NULL, error_message = NULL,
             updated_at = now()
         WHERE last_run_id = $1 AND status = 'Running'",
      )
      .bind(run_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }

  #[instrument(skip(self), fields(%run_id, job_id))]
  pub async fn fail_pending_run_after_retry_exhaustion(
    &self,
    run_id: Uuid,
    job_id: &str,
    error_message: &str,
  ) -> GitSyncResult<bool> {
    let result = sqlx::query(
      r#"
      UPDATE git_sync_runs
      SET status = 'Failed',
          finished_at = now(),
          error_message = $3,
          error_class = 'InternalError'
      WHERE id = $1
        AND job_id = $2
        AND status = 'Pending'
      "#,
    )
    .bind(run_id)
    .bind(job_id)
    .bind(error_message)
    .execute(&self.pool)
    .await
    .map_err(Self::map_db_err)?;
    Ok(result.rows_affected() == 1)
  }

  /// Update a run's mutable fields (status, counters, error info, timestamps).
  #[instrument(skip(self), fields(run_id = %run.id, status = %run.status))]
  pub async fn update_run(&self, run: &GitSyncRun) -> GitSyncResult<GitSyncRun> {
    let error_class_str = run.error_class.map(|ec| ec.to_string());
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;

    let row = sqlx::query(
      r#"
            UPDATE git_sync_runs
            SET status = $2, finished_at = $3, commit_after = $4,
                docs_created = $5, docs_updated = $6, docs_deleted = $7,
                conflicts_found = $8, error_message = $9, error_class = $10,
                observed_remote_oid = $11, reconciliation_required = $12,
                reconciliation_reason = $13
            WHERE id = $1 AND profile_id = $14 AND status = 'Running'
              AND job_id = $15
            RETURNING id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                      commit_before, commit_after, observed_remote_oid,
                      reconciliation_required, reconciliation_reason,
                      docs_created, docs_updated, docs_deleted, conflicts_found,
                      error_message, error_class, job_id
            "#,
    )
    .bind(run.id)
    .bind(run.status.to_string())
    .bind(run.finished_at)
    .bind(&run.commit_after)
    .bind(run.docs_created)
    .bind(run.docs_updated)
    .bind(run.docs_deleted)
    .bind(run.conflicts_found)
    .bind(&run.error_message)
    .bind(&error_class_str)
    .bind(&run.observed_remote_oid)
    .bind(run.reconciliation_required)
    .bind(&run.reconciliation_reason)
    .bind(run.profile_id)
    .bind(run.job_id.as_deref().unwrap_or(""))
    .fetch_optional(&mut *tx)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_run_row(row)?;
    if matches!(run.status, RunStatus::Failed | RunStatus::Cancelled) {
      sqlx::query(
        "UPDATE git_sync_partial_items
         SET status = 'Pending', error_class = NULL, error_message = NULL,
             updated_at = now()
         WHERE last_run_id = $1 AND status = 'Running'",
      )
      .bind(run.id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(run_id = %result.id, status = %result.status, "sync run updated");
    Ok(result)
  }

  /// Fetch a single run by its ID (P38-E-02).
  #[instrument(skip(self))]
  pub async fn get_run(&self, run_id: Uuid) -> GitSyncResult<GitSyncRun> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                   commit_before, commit_after, observed_remote_oid,
                   reconciliation_required, reconciliation_reason,
                   docs_created, docs_updated, docs_deleted, conflicts_found,
                   error_message, error_class, job_id
            FROM git_sync_runs
            WHERE id = $1
            "#,
    )
    .bind(run_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_run_row(row)?;
    trace!(run_id = %result.id, "run fetched by id");
    Ok(result)
  }

  /// Fetch recent runs for a profile, ordered by start time descending.
  #[instrument(skip(self))]
  pub async fn get_runs_by_profile(&self, profile_id: Uuid, limit: i64) -> GitSyncResult<Vec<GitSyncRun>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, direction, trigger_source, scheduled_for, status, started_at, finished_at,
                   commit_before, commit_after, observed_remote_oid,
                   reconciliation_required, reconciliation_reason,
                   docs_created, docs_updated, docs_deleted, conflicts_found,
                   error_message, error_class, job_id
            FROM git_sync_runs
            WHERE profile_id = $1
            ORDER BY started_at DESC
            LIMIT $2
            "#,
    )
    .bind(profile_id)
    .bind(limit)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let result: GitSyncResult<Vec<GitSyncRun>> = rows.into_iter().map(Self::map_run_row).collect();
    let runs = result?;
    trace!(count = runs.len(), "runs fetched by profile");
    Ok(runs)
  }

  // ── Conflict Operations ──────────────────────────────────────────────

  /// Reuse identical open input, or supersede it with a fresh decision ID.
  #[instrument(skip(self,conflict), fields(conflict_id = %conflict.id, conflict_type = %conflict.conflict_type))]
  pub async fn create_conflict(&self, conflict: &GitSyncConflict) -> GitSyncResult<GitSyncConflict> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let (result, created) = conflict_observation::document(&mut tx, conflict).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %result.id,created, "conflict observed");
    Ok(result)
  }

  /// Fetch conflicts for a profile, optionally including resolved ones.
  #[instrument(skip(self))]
  pub async fn get_conflicts_by_profile(
    &self,
    profile_id: Uuid,
    include_resolved: bool,
  ) -> GitSyncResult<Vec<GitSyncConflict>> {
    let sql = if include_resolved {
      r#"
            SELECT id, profile_id, binding_id, doc_id, repo_path, conflict_type,
                   resolution, base_content, myoxus_content, git_content,
                   created_at, resolved_at, resolved_by
            FROM git_sync_conflicts
            WHERE profile_id = $1
            ORDER BY created_at DESC
            "#
    } else {
      r#"
            SELECT id, profile_id, binding_id, doc_id, repo_path, conflict_type,
                   resolution, base_content, myoxus_content, git_content,
                   created_at, resolved_at, resolved_by
            FROM git_sync_conflicts
            WHERE profile_id = $1 AND resolution = 'Open'
            ORDER BY created_at DESC
            "#
    };

    let rows = sqlx::query(sql)
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    let result: GitSyncResult<Vec<GitSyncConflict>> = rows.into_iter().map(Self::map_conflict_row).collect();
    let conflicts = result?;
    trace!(count = conflicts.len(), "conflicts fetched by profile");
    Ok(conflicts)
  }

  /// Fetch a single conflict by its ID.
  #[instrument(skip(self))]
  pub async fn get_conflict(&self, conflict_id: Uuid) -> GitSyncResult<GitSyncConflict> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, binding_id, doc_id, repo_path, conflict_type,
                   resolution, base_content, myoxus_content, git_content,
                   created_at, resolved_at, resolved_by
            FROM git_sync_conflicts
            WHERE id = $1
            "#,
    )
    .bind(conflict_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_conflict_row(row)?;
    trace!(conflict_id = %result.id, "conflict fetched by id");
    Ok(result)
  }

  /// Resolve a conflict by updating its resolution, resolver, and timestamp.
  #[instrument(skip(self))]
  pub async fn resolve_conflict(
    &self,
    conflict_id: Uuid,
    resolution: ConflictResolution,
    resolved_by: Uuid,
  ) -> GitSyncResult<GitSyncConflict> {
    let row = sqlx::query(
      r#"
            UPDATE git_sync_conflicts
            SET resolution = $2, resolved_by = $3, resolved_at = now()
            WHERE id = $1 AND resolution = 'Open'
            RETURNING id, profile_id, binding_id, doc_id, repo_path, conflict_type,
                      resolution, base_content, myoxus_content, git_content,
                      created_at, resolved_at, resolved_by
            "#,
    )
    .bind(conflict_id)
    .bind(resolution.to_string())
    .bind(resolved_by)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_conflict_row(row)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "conflict resolved");
    Ok(result)
  }

  // ── File Conflict Operations ────────────────────────────────────────

  /// Reuse identical open input; changed hashes/ownership supersede its ID.
  #[instrument(skip(self,conflict), fields(conflict_id = %conflict.id))]
  pub async fn create_file_conflict(&self, conflict: &GitSyncFileConflict) -> GitSyncResult<()> {
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    let (observed, created) = conflict_observation::file(&mut tx, conflict).await?;
    tx.commit().await.map_err(Self::map_db_err)?;
    debug!(conflict_id = %observed.id,created, "file conflict observed");
    Ok(())
  }

  /// Immutable conflict IDs may have been superseded since an API read. Check
  /// durable decision state before any content/baseline or remote side effect.
  pub async fn conflict_is_open(&self, id: Uuid, file: bool) -> GitSyncResult<bool> {
    let sql = if file {
      "SELECT EXISTS(SELECT 1 FROM git_sync_file_conflicts WHERE id=$1 AND resolution='Open')"
    } else {
      "SELECT EXISTS(SELECT 1 FROM git_sync_conflicts WHERE id=$1 AND resolution='Open')"
    };
    sqlx::query_scalar(sql)
      .bind(id)
      .fetch_one(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// A completed run's workspace watermark does not acknowledge conflicted
  /// local content. Those documents still need an actual current projection.
  pub async fn open_conflict_document_ids(&self, profile_id: Uuid) -> GitSyncResult<Vec<Uuid>> {
    sqlx::query_scalar("SELECT doc_id FROM git_sync_conflicts WHERE profile_id=$1 AND resolution='Open'")
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)
  }

  /// Fetch file conflicts for a profile.
  ///
  /// File conflicts are intentionally separate from document conflicts because
  /// they identify blob/binding state and do not expose mergeable text bodies.
  #[instrument(skip(self))]
  pub async fn get_file_conflicts_by_profile(
    &self,
    profile_id: Uuid,
    resolved: bool,
  ) -> GitSyncResult<Vec<GitSyncFileConflict>> {
    let sql = if resolved {
      r#"
            SELECT id, profile_id, run_id, binding_id, blob_key, repo_path,
                   conflict_type, resolution, git_hash, myoxus_hash,
                   baseline_hash, created_at, resolved_at, resolved_by
            FROM git_sync_file_conflicts
            WHERE profile_id = $1 AND resolution <> 'Open'
            ORDER BY created_at DESC
            "#
    } else {
      r#"
            SELECT id, profile_id, run_id, binding_id, blob_key, repo_path,
                   conflict_type, resolution, git_hash, myoxus_hash,
                   baseline_hash, created_at, resolved_at, resolved_by
            FROM git_sync_file_conflicts
            WHERE profile_id = $1 AND resolution = 'Open'
            ORDER BY created_at DESC
            "#
    };

    let rows = sqlx::query(sql)
      .bind(profile_id)
      .fetch_all(&self.pool)
      .await
      .map_err(Self::map_db_err)?;

    rows.into_iter().map(Self::map_file_conflict_row).collect()
  }

  /// Fetch a single file conflict by its ID.
  #[instrument(skip(self))]
  pub async fn get_file_conflict(&self, conflict_id: Uuid) -> GitSyncResult<GitSyncFileConflict> {
    let row = sqlx::query(
      r#"
            SELECT id, profile_id, run_id, binding_id, blob_key, repo_path,
                   conflict_type, resolution, git_hash, myoxus_hash,
                   baseline_hash, created_at, resolved_at, resolved_by
            FROM git_sync_file_conflicts
            WHERE id = $1
            "#,
    )
    .bind(conflict_id)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    Self::map_file_conflict_row(row)
  }

  /// Resolve a file conflict by updating its marker.
  ///
  /// The `resolution = 'Open'` guard keeps conflict resolution idempotent and
  /// prevents late GraphQL/Admin retries from overwriting the first resolver.
  #[instrument(skip(self))]
  pub async fn resolve_file_conflict(
    &self,
    conflict_id: Uuid,
    resolution: ConflictResolution,
    resolved_by: Uuid,
  ) -> GitSyncResult<GitSyncFileConflict> {
    let row = sqlx::query(
      r#"
            UPDATE git_sync_file_conflicts
            SET resolution = $2, resolved_by = $3, resolved_at = now()
            WHERE id = $1 AND resolution = 'Open'
            RETURNING id, profile_id, run_id, binding_id, blob_key, repo_path,
                      conflict_type, resolution, git_hash, myoxus_hash,
                      baseline_hash, created_at, resolved_at, resolved_by
            "#,
    )
    .bind(conflict_id)
    .bind(resolution.to_string())
    .bind(resolved_by)
    .fetch_optional(&self.pool)
    .await
    .map_err(Self::map_db_err)?
    .ok_or(GitSyncStoreError::NotFound)?;

    let result = Self::map_file_conflict_row(row)?;
    debug!(conflict_id = %result.id, resolution = %result.resolution, "file conflict resolved");
    Ok(result)
  }

  // ── Version Link Operations ─────────────────────────────────────────

  /// Insert multiple version links in a single batch for efficiency.
  ///
  /// Uses a multi-row INSERT to minimise round-trips. An empty slice is a no-op.
  #[instrument(skip(self, links), fields(count = links.len()))]
  pub async fn insert_version_links_batch(&self, links: &[GitSyncVersionLink]) -> GitSyncResult<()> {
    if links.is_empty() {
      trace!("insert_version_links_batch called with empty slice, no-op");
      return Ok(());
    }

    // MED-05: Chunk into batches of 1000 to avoid unbounded INSERT statements.
    const BATCH_SIZE: usize = 1000;
    for chunk in links.chunks(BATCH_SIZE) {
      self.insert_version_links_chunk(chunk).await?;
    }

    debug!(count = links.len(), "version links batch inserted");
    Ok(())
  }

  /// Insert a single chunk of version links (internal helper).
  async fn insert_version_links_chunk(&self, chunk: &[GitSyncVersionLink]) -> GitSyncResult<()> {
    // Build a multi-row VALUES clause.  Each row has 10 parameters.
    // SQLx positional parameters: $1..$10 for row 0, $11..$20 for row 1, etc.
    let mut sql = String::from(
      "INSERT INTO git_sync_version_links \
       (id, profile_id, run_id, sync_object_kind, sync_object_id, \
        direction, git_commit_oid, myoxus_history_id, repo_path, content_hash) VALUES ",
    );

    for (i, _) in chunk.iter().enumerate() {
      if i > 0 {
        sql.push_str(", ");
      }
      let base = i * 10;
      sql.push_str(&format!(
        "(${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${}, ${})",
        base + 1,
        base + 2,
        base + 3,
        base + 4,
        base + 5,
        base + 6,
        base + 7,
        base + 8,
        base + 9,
        base + 10,
      ));
    }

    let mut query = sqlx::query(sqlx::AssertSqlSafe(sql.as_str()));
    for link in chunk {
      query = query
        .bind(link.id)
        .bind(link.profile_id)
        .bind(link.run_id)
        .bind(&link.sync_object_kind)
        .bind(&link.sync_object_id)
        .bind(&link.direction)
        .bind(&link.git_commit_oid)
        .bind(link.myoxus_history_id)
        .bind(&link.repo_path)
        .bind(&link.content_hash);
    }

    query.execute(&self.pool).await.map_err(Self::map_db_err)?;
    Ok(())
  }

  /// Fetch all version links for a given run, ordered by creation time.
  #[instrument(skip(self))]
  pub async fn get_version_links_by_run(&self, run_id: Uuid) -> GitSyncResult<Vec<GitSyncVersionLink>> {
    let rows = sqlx::query(
      r#"
            SELECT id, profile_id, run_id, sync_object_kind, sync_object_id,
                   direction, git_commit_oid, myoxus_history_id, repo_path,
                   content_hash, created_at
            FROM git_sync_version_links
            WHERE run_id = $1
            ORDER BY created_at ASC
            "#,
    )
    .bind(run_id)
    .fetch_all(&self.pool)
    .await
    .map_err(Self::map_db_err)?;

    let links: Vec<GitSyncVersionLink> = rows
      .into_iter()
      .map(|row| GitSyncVersionLink {
        id: row.get("id"),
        profile_id: row.get("profile_id"),
        run_id: row.get("run_id"),
        sync_object_kind: row.get("sync_object_kind"),
        sync_object_id: row.get("sync_object_id"),
        direction: row.get("direction"),
        git_commit_oid: row.get("git_commit_oid"),
        myoxus_history_id: row.get("myoxus_history_id"),
        repo_path: row.get("repo_path"),
        content_hash: row.get("content_hash"),
        created_at: row.get("created_at"),
      })
      .collect();

    trace!(count = links.len(), %run_id, "version links fetched by run");
    Ok(links)
  }
}
