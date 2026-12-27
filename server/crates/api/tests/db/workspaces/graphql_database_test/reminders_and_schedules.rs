// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database row reminder lifecycle, Redis dispatch, and schedule window tests.

use super::*;

#[test]
fn database_row_reminders_are_personal_and_follow_cell_lifecycle() {
  helpers::block_on_large_stack("database-row-reminders", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-reminder-owner").await;
    let (member_id, member_session) = helpers::seed_user(&pool, &auth_store, "database-reminder-member").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let body=AssertUnwindSafe(async{
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace_id)
    .bind(member_id)
    .execute(&pool)
    .await
    .expect("seed reminder collaborator");

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } } }",
        "variables": { "input": {
          "workspaceId": workspace_id.to_string(),
          "title": "Personal reminders",
          "initialViewKind": "Table"
        }}
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");
    let field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseFieldInput!) { createDatabaseField(input: $input) { id } }",
        "variables": { "input": {
          "databaseId": database_id,
          "name": "Due",
          "fieldType": "DateTime",
          "config": { "dateTime": { "defaultTimeZone": "UTC", "allowReminders": true } }
        }}
      }),
    )
    .await;
    let field_id = gql_data(&field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("field id");
    let start = (Utc::now() + chrono::Duration::days(2)).to_rfc3339();
    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
        "variables": { "input": {
          "databaseId": database_id,
          "title": "Private target",
          "cells": [{
            "fieldId": field_id,
            "value": { "dateTime": {
              "start": start,
              "allDay": false,
              "timeZone": "UTC"
            }}
          }]
        }}
      }),
    )
    .await;
    let row_id = gql_data(&row, &["createDatabaseRow"])["row"]["id"]
      .as_str()
      .expect("row id");

    let set = |session, offset_minutes| {
      helpers::gql(
        &app,
        session,
        json!({
          "query": "mutation($input: SetDatabaseRowReminderInput!) { setDatabaseRowReminder(input: $input) { id offsetMinutes scheduleRevision } }",
          "variables": { "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": field_id,
            "offsetMinutes": offset_minutes
          }}
        }),
      )
    };
    let owner_reminder = set(owner_session, 10).await;
    let owner_reminder_id = gql_data(&owner_reminder, &["setDatabaseRowReminder"])["id"]
      .as_str()
      .expect("owner reminder id");
    let owner_repeat = set(owner_session, 10).await;
    assert_eq!(
      gql_data(&owner_repeat, &["setDatabaseRowReminder"])["id"],
      owner_reminder_id,
      "same personal offset must update one durable reminder"
    );
    let member_reminder = set(member_session, 30).await;
    gql_data(&member_reminder, &["setDatabaseRowReminder"]);

    for (session, expected_offset) in [(owner_session, 10), (member_session, 30)] {
      let listed = helpers::gql(
        &app,
        session,
        json!({
          "query": "query($workspaceId: String!, $databaseId: ID!, $rowId: ID!, $fieldId: ID!) { workspace(id: $workspaceId) { databaseRowReminders(databaseId: $databaseId, rowId: $rowId, fieldId: $fieldId) { offsetMinutes } } }",
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": field_id
          }
        }),
      )
      .await;
      assert_eq!(
        gql_data(&listed, &["workspace", "databaseRowReminders"]),
        &json!([{ "offsetMinutes": expected_offset }])
      );
    }

    let cross_user_delete = helpers::gql(
      &app,
      member_session,
      json!({
        "query": "mutation($input: DeleteDatabaseRowReminderInput!) { deleteDatabaseRowReminder(input: $input) }",
        "variables": { "input": {
          "databaseId": database_id,
          "reminderId": owner_reminder_id
        }}
      }),
    )
    .await;
    assert_eq!(
      cross_user_delete["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_REMINDER_NOT_FOUND"
    );

    let owner_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DeleteDatabaseRowReminderInput!) { deleteDatabaseRowReminder(input: $input) }",
        "variables": { "input": {
          "databaseId": database_id,
          "reminderId": owner_reminder_id
        }}
      }),
    )
    .await;
    assert_eq!(gql_data(&owner_delete, &["deleteDatabaseRowReminder"]), true);
    gql_data(&set(owner_session, 10).await, &["setDatabaseRowReminder"]);

    let past = set(owner_session, 3_000).await;
    assert_eq!(past["errors"][0]["extensions"]["code"], "MIX_DATABASE_REMINDER_PAST");
    for offset in [20, 30, 40, 50] {
      gql_data(&set(owner_session, offset).await, &["setDatabaseRowReminder"]);
    }
    let over_limit = set(owner_session, 60).await;
    assert_eq!(
      over_limit["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_REMINDER_LIMIT"
    );

    let disabled_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseFieldInput!) { createDatabaseField(input: $input) { id } }",
        "variables": { "input": {
          "databaseId": database_id,
          "name": "Private disabled date",
          "fieldType": "DateTime",
          "config": { "dateTime": { "defaultTimeZone": "UTC", "allowReminders": false } }
        }}
      }),
    )
    .await;
    let disabled_field_id = gql_data(&disabled_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("disabled DateTime field id");
    let disabled = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: SetDatabaseRowReminderInput!) { setDatabaseRowReminder(input: $input) { id } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": disabled_field_id,
          "offsetMinutes": 10
        }}
      }),
    )
    .await;
    assert_eq!(
      disabled["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_REMINDER_DISABLED"
    );

    let deep_link_target = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!, $rowId: ID!) { workspace(id: $workspaceId) { databaseRow(databaseId: $databaseId, rowId: $rowId) { row { id title } } } }",
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "rowId": row_id
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&deep_link_target, &["workspace", "databaseRow", "row"])["title"],
      "Private target"
    );

    let revisions_before: Vec<(Uuid, i64, chrono::DateTime<Utc>)> = sqlx::query_as(
      "SELECT r.id,s.generation,s.next_due_at FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.row_id=$1 AND r.status IN('scheduled','claimed') ORDER BY r.id",
    )
    .bind(Uuid::parse_str(row_id).expect("row UUID"))
    .fetch_all(&pool)
    .await
    .expect("reminder generations before stale Cell edit");
    let stale_cell = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { editRevision } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": field_id,
          "value": { "dateTime": {
            "start": (Utc::now() + chrono::Duration::days(3)).to_rfc3339(),
            "allDay": false,
            "timeZone": "UTC"
          }},
          "expectedEditRevision": 999,
          "force": false
        }}
      }),
    )
    .await;
    assert_eq!(
      stale_cell["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_CELL_CONFLICT"
    );
    let revisions_after: Vec<(Uuid, i64, chrono::DateTime<Utc>)> = sqlx::query_as(
      "SELECT r.id,s.generation,s.next_due_at FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.row_id=$1 AND r.status IN('scheduled','claimed') ORDER BY r.id",
    )
    .bind(Uuid::parse_str(row_id).expect("row UUID"))
    .fetch_all(&pool)
    .await
    .expect("reminder generations after stale Cell edit");
    assert_eq!(
      revisions_after, revisions_before,
      "a stale Cell write must not reschedule reminders"
    );

    let immediate_due = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { editRevision } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": field_id,
          "value": { "dateTime": {
            "start": (Utc::now() + chrono::Duration::minutes(5)).to_rfc3339(),
            "allDay": false,
            "timeZone": "UTC"
          }}
        }}
      }),
    )
    .await;
    gql_data(&immediate_due, &["updateDatabaseCellValue"]);
    let due_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.row_id=$1 AND r.status='scheduled' AND s.next_due_at<=now()",
    )
    .bind(Uuid::parse_str(row_id).expect("row UUID"))
    .fetch_one(&pool)
    .await
    .expect("immediately due reminders after DateTime edit");
    assert_eq!(
      due_count, 6,
      "moving the DateTime inside every offset makes each personal reminder due"
    );

    let cleared = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: ClearDatabaseCellValueInput!) { clearDatabaseCellValue(input: $input) { hasValue } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": field_id
        }}
      }),
    )
    .await;
    assert_eq!(gql_data(&cleared, &["clearDatabaseCellValue"])["hasValue"], false);
    let cancelled: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM database_row_reminders WHERE row_id = $1 AND status = 'cancelled'")
        .bind(Uuid::parse_str(row_id).expect("row UUID"))
        .fetch_one(&pool)
        .await
        .expect("cancelled reminder count");
    assert_eq!(
      cancelled, 7,
      "clearing the DateTime Cell cancels every user's live reminder"
    );

    let restored = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { editRevision } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": field_id,
          "value": { "dateTime": {
            "start": (Utc::now() + chrono::Duration::days(2)).to_rfc3339(),
            "allDay": false,
            "timeZone": "UTC"
          }}
        }}
      }),
    )
    .await;
    gql_data(&restored, &["updateDatabaseCellValue"]);
    gql_data(&set(owner_session, 10).await, &["setDatabaseRowReminder"]);
    let disable_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseFieldInput!) { updateDatabaseField(input: $input) { id config { dateTime { allowReminders } } } }",
        "variables": { "input": {
          "databaseId": database_id,
          "fieldId": field_id,
          "config": { "dateTime": { "defaultTimeZone": "UTC", "allowReminders": false } }
        }}
      }),
    )
    .await;
    assert_eq!(
      gql_data(&disable_field, &["updateDatabaseField"])["config"]["dateTime"]["allowReminders"],
      false
    );
    let live_after_disable: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM database_row_reminders WHERE field_id = $1 AND status IN ('scheduled', 'claimed')",
    )
    .bind(Uuid::parse_str(field_id).expect("field UUID"))
    .fetch_one(&pool)
    .await
    .expect("live reminders after field disable");
    assert_eq!(
      live_after_disable, 0,
      "field disable cancels pending personal reminders transactionally"
    );
    }).catch_unwind().await;
    helpers::cleanup_users(&pool, &[owner_id, member_id]).await;
    if let Err(panic) = body {
      resume_unwind(panic)
    }
  });
}

#[test]
fn database_reminder_dispatch_uses_redis_and_rejects_stale_generations() {
  helpers::block_on_large_stack("database-reminder-dispatch", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
    let stale_user_ids: Vec<Uuid> =
      sqlx::query_scalar("SELECT id FROM users WHERE email LIKE 'database-reminder-dispatch-%@example.test'")
        .fetch_all(&pool)
        .await
        .expect("find stale dispatch-test users");
    helpers::cleanup_users(&pool, &stale_user_ids).await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-reminder-dispatch-owner").await;
    let (member_id, _) = helpers::seed_user(&pool, &auth_store, "database-reminder-dispatch-member").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6380".to_string());
    let prefix = format!("pdb15-reminder-{}", Uuid::new_v4());
    let body = AssertUnwindSafe(async {
    execute_catalog_pinned_content_fixture(&pool, sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace_id)
    .bind(member_id)
    )
    .await
    .expect("dispatch collaborator membership");
    let scheduled_for = Utc::now() + chrono::Duration::hours(2);
    let created_database = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } } }",
        "variables": { "input": {
          "workspaceId": workspace_id.to_string(),
          "title": "Dispatch DB",
          "initialViewKind": "Table"
        }}
      }),
    )
    .await;
    let database_id = Uuid::parse_str(
      gql_data(&created_database, &["createDatabase"])["database"]["id"]
        .as_str()
        .expect("dispatch database id"),
    )
    .expect("dispatch database UUID");
    let created_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseFieldInput!) { createDatabaseField(input: $input) { id config { dateTime { defaultTimeZone allowReminders } } } }",
        "variables": { "input": {
          "databaseId": database_id.to_string(),
          "name": "Due",
          "fieldType": "DateTime",
          "config": { "dateTime": { "defaultTimeZone": "UTC", "allowReminders": true } }
        }}
      }),
    )
    .await;
    let field_id = Uuid::parse_str(
      gql_data(&created_field, &["createDatabaseField"])["id"]
        .as_str()
        .expect("dispatch field id"),
    )
    .expect("dispatch field UUID");
    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
        "variables": { "input": {
          "databaseId": database_id.to_string(),
          "title": "Dispatch target",
          "cells": [{
            "fieldId": field_id.to_string(),
            "value": { "dateTime": {
              "start": scheduled_for,
              "end": null,
              "allDay": false,
              "timeZone": "UTC"
            }}
          }]
        }}
      }),
    )
    .await;
    let row_id = Uuid::parse_str(
      gql_data(&created_row, &["createDatabaseRow"])["row"]["id"]
        .as_str()
        .expect("dispatch row id"),
    )
    .expect("dispatch row UUID");

    let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
    let queue = RedisQueue::new(&redis_url, prefix.clone()).expect("isolated reminder Redis queue");
    let scheduler=reminder_scheduler(&pool,repo.clone());
    let service = Arc::new(DatabaseServices::new(
      repo.clone(),
      DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
      Arc::new(PermissionService::new(auth_store.clone())),
      DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
      myoxus_application::database::DatabaseServiceDependencies::disabled()
        .with_job_queue(Arc::new(DatabaseRedisQueue { queue: queue.clone() })),
    ));
    let mut reminder = service
      .reminders.set_database_row_reminder(owner_id, database_id, row_id, field_id, 10)
      .await
      .expect("set reminder through canonical Application path");
    let due_trigger = chrono::DateTime::parse_from_rfc3339("2000-01-01T00:00:00Z")
      .expect("fixed due trigger")
      .with_timezone(&Utc);
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE scheduling_schedules SET next_due_at=$2,next_admission_at=$2,next_nominal=jsonb_build_object('kind','local_date_time','value',to_char($2::timestamptz AT TIME ZONE 'UTC','YYYY-MM-DD\"T\"HH24:MI:SS.US')) WHERE id=$1")
      .bind(reminder.id)
      .bind(due_trigger)
      )
      .await
      .expect("advance reminder to deterministic due instant");
    reminder.trigger_at = due_trigger;

    assert_eq!(admit_and_handoff_reminders(&scheduler,&pool,&queue,workspace_id).await,1);
    let job = queue
      .dequeue("notification", 1)
      .await
      .expect("dequeue notification job")
      .expect("notification job exists");
    assert_eq!(job.name, "notification.sendDatabaseRowReminder");
    assert_eq!(job.data["notificationType"], "database_row_reminder");
    assert_eq!(
      job.data["idempotencyKey"],
      format!(
        "database.row.reminder:{}:{}",
        reminder.id,
        reminder.trigger_at.timestamp()
      )
    );
    let envelope: DatabaseRowReminderDispatchEnvelope =
      serde_json::from_value(job.data["dispatch"].clone()).expect("typed dispatch envelope");
    assert!(
      service
        .reminders.validate_database_row_reminder_dispatch(&envelope)
        .await
        .expect("validate current dispatch")
        .is_some()
    );
    let notification_service = state.notification().clone();
    let first_notification = myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
      &notification_service,
      None,
      Some(service.reminders.as_ref()),
      &job.data,
    )
    .await
    .expect("consume current reminder dispatch")
    .expect("current reminder creates a notification");
    let retried_notification = myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
      &notification_service,
      None,
      Some(service.reminders.as_ref()),
      &job.data,
    )
    .await
    .expect("retry current reminder dispatch")
    .expect("idempotent retry returns the persisted notification");
    assert_eq!(retried_notification.id, first_notification.id);
    let notifications = notification_service
      .list_notifications(
        owner_id,
        NotificationListRequest {
          first: Some(10),
          include_read: Some(true),
          ..Default::default()
        },
      )
      .await
      .expect("list persisted reminder notification");
    assert_eq!(
      notifications.total_count, 1,
      "stable idempotency key prevents duplicates"
    );
    assert_eq!(notifications.edges[0].node.notification_type, "database_row_reminder");
    assert_eq!(notifications.edges[0].node.payload["rowTitle"], "Dispatch target");
    assert!(notifications.edges[0].node.payload.get("scheduleRevision").is_none());
    assert!(notifications.edges[0].node.payload.get("reminderId").is_none());

    let invalid_envelope = myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
      &notification_service,
      None,
      None,
      &json!({"dispatch":{"reminderId":"PRIVATE ENVELOPE SECRET"}}),
    )
    .await;
    assert!(
      matches!(invalid_envelope,Err(JobError::Permanent(ref message)) if message=="invalid database reminder dispatch envelope")
    );
    // A corrupt legacy value may appear in PostgreSQL's decoder error. The
    // worker keeps retry classification without copying that value into status.
    let valid_date: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2")
        .bind(row_id)
        .bind(field_id)
        .fetch_one(&pool)
        .await
        .unwrap();
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=jsonb_set(value_json,'{start}',to_jsonb($3::text)) WHERE row_id=$1 AND field_id=$2")
        .bind(row_id).bind(field_id).bind("PRIVATE REMINDER DATE SECRET")).await.unwrap();
    let corrupt = myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
      &notification_service,
      None,
      Some(service.reminders.as_ref()),
      &job.data,
    )
    .await;
    let corrupt_feed=helpers::gql(&app,owner_session,json!({"query":"query{currentUser{notifications(pagination:{first:10},filter:{types:[DatabaseRowReminder],includeRead:true}){totalCount edges{node{id body}}}}}"})).await;
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
      .bind(row_id)
      .bind(field_id)
      .bind(valid_date)
      )
      .await
      .unwrap();
    assert!(
      matches!(corrupt,Err(JobError::Retryable(ref message)) if message=="database reminder eligibility lookup failed")
    );
    assert!(corrupt_feed.get("errors").is_none(), "{corrupt_feed}");
    assert!(
      !corrupt_feed.to_string().contains("PRIVATE"),
      "public decoder errors must not copy stored values"
    );
    let corrupt_feed = &corrupt_feed["data"]["currentUser"]["notifications"];
    assert_eq!(corrupt_feed["totalCount"], 1);
    let node = &corrupt_feed["edges"][0]["node"];
    assert_eq!(node["id"], first_notification.id.to_string());
    assert_eq!(node["body"]["state"], "Unavailable");
    for key in [
      "rowTitle",
      "fieldName",
      "scheduledFor",
      "allDay",
      "timeZone",
      "targetKind",
    ] {
      assert!(node["body"][key].is_null());
    }

    repo
      .upsert_database_row_reminder(DatabaseRowReminder {
        id: Uuid::new_v4(),
        workspace_id,
        database_id,
        row_id,
        field_id,
        user_id: owner_id,
        offset_minutes: 20,
        trigger_at: due_trigger + chrono::Duration::minutes(1),
        status: DatabaseRowReminderStatus::Scheduled,
        schedule_revision: 1,
        fired_at: None,
        cancelled_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
      .await
      .expect("paused notification reminder fixture");
    assert_eq!(admit_and_handoff_reminders(&scheduler,&pool,&queue,workspace_id).await,1);
    let paused_job = queue
      .dequeue("notification", 1)
      .await
      .expect("dequeue paused notification job")
      .expect("paused notification job exists");
    let paused_envelope: DatabaseRowReminderDispatchEnvelope =
      serde_json::from_value(paused_job.data["dispatch"].clone()).expect("paused dispatch envelope");

    service
      .editing.update_cell_value(
        owner_id,
        database_id,
        row_id,
        field_id,
        DatabaseCellValueData::DateTime(DatabaseDateTimeValue {
          start: scheduled_for + chrono::Duration::days(1),
          end: None,
          all_day: false,
          time_zone: "UTC".to_string(),
        }),
      )
      .await
      .expect("reschedule DateTime after notification enqueue");
    assert!(
      service
        .reminders.validate_database_row_reminder_dispatch(&paused_envelope)
        .await
        .expect("validate stale dispatch")
        .is_none(),
      "a DateTime edit after enqueue must invalidate the old Redis generation"
    );
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
      None,
        Some(service.reminders.as_ref()),
        &paused_job.data,
      )
      .await
      .expect("consume stale reminder dispatch")
      .is_none(),
      "the notification handler must acknowledge a stale generation without publishing"
    );
    assert_eq!(
      notification_service
        .list_notifications(
          owner_id,
          NotificationListRequest {
            first: Some(10),
            include_read: Some(true),
            ..Default::default()
          },
        )
        .await
        .expect("list after stale dispatch")
        .total_count,
      1,
      "rescheduling while the notification consumer is paused must not create a stale notification"
    );

    let retry = repo
      .upsert_database_row_reminder(DatabaseRowReminder {
        id: Uuid::new_v4(),
        workspace_id,
        database_id,
        row_id,
        field_id,
        user_id: owner_id,
        offset_minutes: 30,
        trigger_at: due_trigger + chrono::Duration::minutes(2),
        status: DatabaseRowReminderStatus::Scheduled,
        schedule_revision: 1,
        fired_at: None,
        cancelled_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
      .await
      .expect("retry reminder fixture");
    scheduler.dispatch_due(Utc::now(),50).await.expect("admit during queue outage");
    let unavailable_queue=RedisQueue::new("redis://127.0.0.1:1",format!("{prefix}-unavailable")).unwrap();
    assert!(matches!(handoff_reminders(&pool,&unavailable_queue,workspace_id).await,Err(JobError::Retryable(_))),"queue failure retains a committed handoff");
    let retry_state: String = sqlx::query_scalar("SELECT status FROM database_row_reminders WHERE id = $1")
      .bind(retry.id)
      .fetch_one(&pool)
      .await
      .expect("retry reminder status");
    assert_eq!(retry_state,"fired","native receipt describes durable admission, not Redis availability");
    assert_eq!(handoff_reminders(&pool,&queue,workspace_id).await.unwrap(),1,"retry hands off the same committed generation");
    let retry_job=queue.dequeue("notification",1).await.unwrap().unwrap();
    assert_eq!(retry_job.data["dispatch"]["reminderId"],json!(retry.id));
    assert!(
      repo
        .cancel_database_row_reminder_generation(retry.id,retry.schedule_revision,Utc::now())
        .await
        .expect("cancel retry fixture")
    );

    let inaccessible = repo
      .upsert_database_row_reminder(DatabaseRowReminder {
        id: Uuid::new_v4(),
        workspace_id,
        database_id,
        row_id,
        field_id,
        user_id: member_id,
        offset_minutes: 45,
        trigger_at: due_trigger + chrono::Duration::minutes(3),
        status: DatabaseRowReminderStatus::Scheduled,
        schedule_revision: 1,
        fired_at: None,
        cancelled_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
      .await
      .expect("membership-loss reminder fixture");
    assert_eq!(
      admit_and_handoff_reminders(&scheduler,&pool,&queue,workspace_id).await,
      1
    );
    let inaccessible_job = queue
      .dequeue("notification", 1)
      .await
      .expect("dequeue membership-loss job")
      .expect("membership-loss job exists");
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2")
      .bind(workspace_id)
      .bind(member_id)
      )
      .await
      .expect("remove reminder recipient membership");
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
      None,
        Some(service.reminders.as_ref()),
        &inaccessible_job.data,
      )
      .await
      .expect("consume inaccessible reminder dispatch")
      .is_none()
    );
    let inaccessible_status: String = sqlx::query_scalar("SELECT status FROM database_row_reminders WHERE id = $1")
      .bind(inaccessible.id)
      .fetch_one(&pool)
      .await
      .expect("inaccessible reminder status");
    assert_eq!(inaccessible_status, "cancelled");
    assert_eq!(notification_service.unread_count(member_id).await.unwrap(), 0);

    let clear_target = repo
      .upsert_database_row_reminder(DatabaseRowReminder {
        id: Uuid::new_v4(),
        workspace_id,
        database_id,
        row_id,
        field_id,
        user_id: owner_id,
        offset_minutes: 70,
        trigger_at: due_trigger + chrono::Duration::minutes(4),
        status: DatabaseRowReminderStatus::Scheduled,
        schedule_revision: 1,
        fired_at: None,
        cancelled_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
      .await
      .expect("clear-after-enqueue reminder fixture");
    assert_eq!(
      admit_and_handoff_reminders(&scheduler,&pool,&queue,workspace_id).await,
      1
    );
    let clear_job = queue
      .dequeue("notification", 1)
      .await
      .expect("dequeue clear-after-enqueue job")
      .expect("clear-after-enqueue job exists");
    service
      .editing.clear_cell_value(owner_id, database_id, row_id, field_id)
      .await
      .expect("clear DateTime while notification consumer is paused");
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
      None,
        Some(service.reminders.as_ref()),
        &clear_job.data,
      )
      .await
      .expect("consume cleared reminder dispatch")
      .is_none()
    );
    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT status FROM database_row_reminders WHERE id = $1")
        .bind(clear_target.id)
        .fetch_one(&pool)
        .await
        .expect("cleared reminder status"),
      "cancelled"
    );

    service
      .editing.update_cell_value(
        owner_id,
        database_id,
        row_id,
        field_id,
        DatabaseCellValueData::DateTime(DatabaseDateTimeValue {
          start: Utc::now() + chrono::Duration::days(1),
          end: None,
          all_day: false,
          time_zone: "UTC".to_string(),
        }),
      )
      .await
      .expect("restore DateTime for delete-after-enqueue case");
    let delete_target = repo
      .upsert_database_row_reminder(DatabaseRowReminder {
        id: Uuid::new_v4(),
        workspace_id,
        database_id,
        row_id,
        field_id,
        user_id: owner_id,
        offset_minutes: 80,
        trigger_at: due_trigger + chrono::Duration::minutes(5),
        status: DatabaseRowReminderStatus::Scheduled,
        schedule_revision: 1,
        fired_at: None,
        cancelled_at: None,
        created_at: Utc::now(),
        updated_at: Utc::now(),
      })
      .await
      .expect("delete-after-enqueue reminder fixture");
    assert_eq!(
      admit_and_handoff_reminders(&scheduler,&pool,&queue,workspace_id).await,
      1
    );
    let delete_job = queue
      .dequeue("notification", 1)
      .await
      .expect("dequeue delete-after-enqueue job")
      .expect("delete-after-enqueue job exists");
    service
      .editing.delete_row(owner_id, database_id, row_id)
      .await
      .expect("delete Row while notification consumer is paused");
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
      None,
        Some(service.reminders.as_ref()),
        &delete_job.data,
      )
      .await
      .expect("consume deleted reminder dispatch")
      .is_none()
    );
    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT status FROM database_row_reminders WHERE id = $1")
        .bind(delete_target.id)
        .fetch_one(&pool)
        .await
        .expect("deleted reminder status"),
      "cancelled"
    );

    // Task reminders retain enabled DateTime semantics, but their current
    // canonical status gates both scheduling and already queued generations.
    use myoxus_domain::database::{DatabaseEditPrecondition, DatabaseStatusGroup};
    let project = helpers::gql(&app, owner_session, json!({
        "query":"mutation($i:CreateProjectInput!){createProject(input:$i){database{id} fieldRoles{roleKey fieldId}}}",
        "variables":{"i":{"workspaceId":workspace_id,"title":"Open Task reminders","structurePreset":"TasksOnly","priorityPreset":"ThreeStep","complexityPreset":"ThreeStep"}}
      })).await;
    let project = gql_data(&project, &["createProject"]);
    let task_database: Uuid = project["database"]["id"].as_str().unwrap().parse().unwrap();
    let status: Uuid = project["fieldRoles"]
      .as_array()
      .unwrap()
      .iter()
      .find(|role| role["roleKey"] == "task.status")
      .unwrap()["fieldId"]
      .as_str()
      .unwrap()
      .parse()
      .unwrap();
    // The installed Start role is a reminder-enabled DateTime outside task.dueDate.
    let custom: Uuid = project["fieldRoles"].as_array().unwrap().iter()
      .find(|role|role["roleKey"] == "task.startDate").unwrap()["fieldId"].as_str().unwrap().parse().unwrap();
    let all_day = DatabaseDateTimeValue {
      start: Utc::now() + chrono::Duration::days(3),
      end: None,
      all_day: true,
      time_zone: "Europe/Berlin".into(),
    };
    let task = service
      .editing
      .create_row(
        owner_id,
        task_database,
        Some("Personal Task reminder".into()),
        vec![(custom, DatabaseCellValueData::DateTime(all_day.clone()))],
      )
      .await
      .unwrap();
    let task = task.row.id;
    let record = repo.get_database(task_database).await.unwrap().unwrap();
    let mut status_config = record
      .fields
      .iter()
      .find(|field| field.id == status)
      .unwrap()
      .config
      .clone();
    let DatabaseFieldConfig::Status(ref mut options) = status_config else {
      panic!("Status config")
    };
    let open = options.default_option_id.clone();
    let complete = options
      .options
      .iter()
      .find(|option| option.group == DatabaseStatusGroup::Complete)
      .unwrap()
      .id
      .clone();
    let all_day_reminder = service
      .reminders
      .set_database_row_reminder(owner_id, task_database, task, custom, 60)
      .await
      .unwrap();
    assert_eq!(
      all_day_reminder.trigger_at,
      myoxus_domain::database::database_row_reminder_trigger_at(&all_day, 60).unwrap(),
      "non-UTC date-only baseline remains canonical"
    );
    service
      .reminders
      .delete_database_row_reminder(owner_id, task_database, all_day_reminder.id)
      .await
      .unwrap();

    #[allow(clippy::too_many_arguments)]
    async fn queue_task_reminder(
      service: &DatabaseServices,
      scheduler:&myoxus_infrastructure::scheduling::PgSchedulingRepository,
      pool: &PgPool,
      queue: &RedisQueue,
      workspace:Uuid,
      owner: Uuid,
      database: Uuid,
      row: Uuid,
      field: Uuid,
    ) -> (DatabaseRowReminder, Job) {
      let reminder = service
        .reminders
        .set_database_row_reminder(owner, database, row, field, 10)
        .await
        .unwrap();
      sqlx::query("UPDATE scheduling_schedules SET next_due_at='2000-01-01T00:00:00Z',next_admission_at='2000-01-01T00:00:00Z',next_nominal='{\"kind\":\"local_date_time\",\"value\":\"2000-01-01T00:00:00\"}'::jsonb WHERE id=$1")
        .bind(reminder.id)
        .execute(pool)
        .await
        .unwrap();
      assert_eq!(
        admit_and_handoff_reminders(scheduler,pool,queue,workspace).await,
        1
      );
      let job = queue.dequeue("notification", 1).await.unwrap().unwrap();
      assert_eq!(job.data["dispatch"]["reminderId"], json!(reminder.id));
      (reminder, job)
    }
    for (mode, closed) in [
      ("single", complete.clone()),
      ("bulk", complete.clone()),
      ("patch", complete.clone()),
      ("trash", open.clone()),
    ] {
      let (reminder, job) = queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, owner_id, task_database, task, custom).await;
      let pending = service
        .reminders
        .set_database_row_reminder(owner_id, task_database, task, custom, 20)
        .await
        .unwrap();
      let before: Value =
        sqlx::query_scalar("SELECT jsonb_build_object('native',to_jsonb(r),'timing',to_jsonb(s)) FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.id=$1")
          .bind(reminder.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      let cells_before: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(cell) ORDER BY field_id) FROM workspace_database_cell_values cell WHERE row_id=$1",
      )
      .bind(task)
      .fetch_one(&pool)
      .await
      .unwrap();
      // Late workspace admission fails after native cancellation. Both the
      // canonical status/revisions and the queued reminder must roll back.
      assert!(
        repo
          .update_cell_value(
            task,
            status,
            DatabaseCellValueData::Status(complete.clone()),
            owner_id,
            DatabaseEditPrecondition::default().in_workspace(Uuid::new_v4()),
            None
          )
          .await
          .is_err()
      );
      assert_eq!(
        sqlx::query_scalar::<_, Value>("SELECT jsonb_build_object('native',to_jsonb(r),'timing',to_jsonb(s)) FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.id=$1")
          .bind(reminder.id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        before
      );
      assert_eq!(
        sqlx::query_scalar::<_, Value>(
          "SELECT jsonb_agg(to_jsonb(cell) ORDER BY field_id) FROM workspace_database_cell_values cell WHERE row_id=$1"
        )
        .bind(task)
        .fetch_one(&pool)
        .await
        .unwrap(),
        cells_before
      );
      assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM database_row_reminders WHERE id=$1")
          .bind(pending.id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        "scheduled",
        "late rollback retains pending schedule too"
      );
      match mode {
        "single" => {
          repo
            .update_cell_value(
              task,
              status,
              DatabaseCellValueData::Status(closed),
              owner_id,
              Default::default(),
              None,
            )
            .await
            .unwrap();
        }
        "bulk" => {
          let outcomes = repo
            .bulk_set_cell_value(
              &[task],
              status,
              DatabaseCellValueData::Status(closed),
              owner_id,
              &HashMap::new(),
              true,
              vec![],
              Default::default(),
            )
            .await
            .unwrap();
          assert!(outcomes.into_iter().all(|outcome| outcome.is_ok()));
        }
        "patch" => {
          let outcomes = repo
            .bulk_apply_cell_patches(
              task_database,
              &[(task, status, Some(DatabaseCellValueData::Status(closed)))],
              owner_id,
              &HashMap::new(),
              true,
              vec![],
              Default::default(),
            )
            .await
            .unwrap();
          assert!(outcomes.into_iter().all(|outcome| outcome.is_ok()));
        }
        "trash" => {
          repo
            .bulk_delete_rows(&[task], owner_id, &HashMap::new(), true, Default::default())
            .await
            .unwrap()
            .into_iter()
            .for_each(|outcome| {
              outcome.unwrap();
            });
        }
        _ => unreachable!(),
      }
      assert_eq!(
        sqlx::query_scalar::<_, String>("SELECT status FROM database_row_reminders WHERE id=$1")
          .bind(pending.id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        "cancelled",
        "Closed/Trash cancels pending and queued together"
      );
      let cancelled: (String, i64) =
        sqlx::query_as("SELECT r.status,s.generation FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.id=$1")
          .bind(reminder.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_eq!(cancelled.0, "cancelled");
      assert!(cancelled.1 > reminder.schedule_revision);
      assert!(
        myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
          &notification_service,
          None,
          Some(service.reminders.as_ref()),
          &job.data
        )
        .await
        .unwrap()
        .is_none()
      );
      assert!(
        service
          .reminders
          .set_database_row_reminder(owner_id, task_database, task, custom, 20)
          .await
          .is_err(),
        "Closed/Trash cannot schedule"
      );
      if mode == "trash" {
        repo
          .bulk_restore_rows(&[task], owner_id, &HashMap::new(), true, Default::default())
          .await
          .unwrap()
          .into_iter()
          .for_each(|outcome| {
            outcome.unwrap();
          });
      }
      repo
        .update_cell_value(
          task,
          status,
          DatabaseCellValueData::Status(open.clone()),
          owner_id,
          Default::default(),
          None,
        )
        .await
        .unwrap();
      assert!(
        myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
          &notification_service,
          None,
          Some(service.reminders.as_ref()),
          &job.data
        )
        .await
        .unwrap()
        .is_none(),
        "reopen cannot resurrect a cancelled queued generation"
      );
      assert!(
        repo
          .list_database_row_reminders(task_database, task, custom, owner_id)
          .await
          .unwrap()
          .is_empty()
      );
    }
    // Root restore cannot revive a queued generation cancelled by Trash.
    {
      let lifecycle = "database-trash";
      let (reminder, job) = queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, owner_id, task_database, task, custom).await;
      {
        repo
          .trash_database(task_database, owner_id, Default::default())
          .await
          .unwrap();
        repo
          .restore_database(task_database, owner_id, Default::default())
          .await
          .unwrap();
      }
      let cancelled: (String, i64) =
        sqlx::query_as("SELECT r.status,s.generation FROM database_row_reminders r JOIN scheduling_schedules s ON s.id=r.id WHERE r.id=$1")
          .bind(reminder.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_eq!(cancelled.0, "cancelled", "{lifecycle}");
      assert!(cancelled.1 > reminder.schedule_revision, "{lifecycle}");
      assert!(
        myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
          &notification_service,
          None,
          Some(service.reminders.as_ref()),
          &job.data,
        )
        .await
        .unwrap()
        .is_none(),
        "{lifecycle}: restoring capability must not revive queued work"
      );
      let explicit = service
        .reminders
        .set_database_row_reminder(owner_id, task_database, task, custom, 10)
        .await
        .unwrap();
      assert_ne!(
        explicit.id, reminder.id,
        "explicit scheduling after recovery owns new work"
      );
      service
        .reminders
        .delete_database_row_reminder(owner_id, task_database, explicit.id)
        .await
        .unwrap();
    }

     let (old, old_job) = queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, owner_id, task_database, task, custom).await;
    let next_date = DatabaseDateTimeValue {
      start: all_day.start + chrono::Duration::days(1),
      ..all_day.clone()
    };
    service
      .editing
      .update_cell_value(
        owner_id,
        task_database,
        task,
        custom,
        DatabaseCellValueData::DateTime(next_date.clone()),
      )
      .await
      .unwrap();
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
        None,
        Some(service.reminders.as_ref()),
        &old_job.data
      )
      .await
      .unwrap()
      .is_none()
    );
    let fresh = service
      .reminders
      .set_database_row_reminder(owner_id, task_database, task, custom, 10)
      .await
      .unwrap();
    assert_ne!(
      fresh.id, old.id,
      "explicit new schedule owns a fresh generation after fired cancellation"
    );
    let mut stale = fresh.clone();
    stale.offset_minutes = 25;
    stale.trigger_at = myoxus_domain::database::database_row_reminder_trigger_at(&all_day, 25).unwrap();
    assert!(
      matches!(
        repo.upsert_database_row_reminder(stale).await,
        Err(myoxus_domain::repositories::RepositoryError::Conflict(
          "database reminder schedule revision"
        ))
      ),
      "a stale DateTime pre-read cannot schedule against the newer canonical date"
    );
    service
      .reminders
      .delete_database_row_reminder(owner_id, task_database, fresh.id)
      .await
      .unwrap();
    // The app's pre-read may race a status commit. Hold the actual source Row,
    // observe the native setter waiting on it, then publish Closed. No sleep,
    // retry or extra pool lease can substitute for the observed lock edge.
    let candidate = service
      .reminders
      .set_database_row_reminder(owner_id, task_database, task, custom, 25)
      .await
      .unwrap();
    service
      .reminders
      .delete_database_row_reminder(owner_id, task_database, candidate.id)
      .await
      .unwrap();
    let mut candidate = DatabaseRowReminder {
      id: Uuid::new_v4(),
      ..candidate
    };
    candidate.trigger_at = myoxus_domain::database::database_row_reminder_trigger_at(&next_date, 25).unwrap();
    let mut barrier = pool.begin().await.unwrap();
    pin_catalog_content_fixture(&mut barrier).await.unwrap();
    let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
      .fetch_one(&mut *barrier)
      .await
      .unwrap();
    sqlx::query("SELECT id FROM workspace_database_rows WHERE id=$1 FOR UPDATE")
      .bind(task)
      .fetch_one(&mut *barrier)
      .await
      .unwrap();
    sqlx::query("UPDATE workspace_database_cell_values SET value_json=$2 WHERE row_id=$1 AND field_id=$3")
      .bind(task)
      .bind(json!(complete))
      .bind(status)
      .execute(&mut *barrier)
      .await
      .unwrap();
    use sqlx::Connection;
    let mut observer = sqlx::PgConnection::connect_with(pool.connect_options().as_ref())
      .await
      .unwrap();
    let setter = repo.upsert_database_row_reminder(candidate);
    tokio::pin!(setter);
    tokio::time::timeout(std::time::Duration::from_secs(5),async {
        loop {
          tokio::select! {
            result=&mut setter => panic!("native setter bypassed held Row admission: {result:?}"),
            observed=sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE wait_event_type='Lock' AND $1=ANY(pg_blocking_pids(pid)) AND query LIKE '%workspace_database_rows%FOR UPDATE%')").bind(barrier_pid).fetch_one(&mut observer) => {
              if observed.unwrap() { break; }
            }
          }
          tokio::task::yield_now().await;
        }
      }).await.expect("native reminder setter reaches held source Row");
    barrier.commit().await.unwrap();
    assert!(
      matches!(setter.await,Err(myoxus_domain::repositories::RepositoryError::Validation(ref message)) if message=="database reminder Task is not open")
    );
    observer.close().await.unwrap();
    repo
      .update_cell_value(
        task,
        status,
        DatabaseCellValueData::Status(open.clone()),
        owner_id,
        Default::default(),
        None,
      )
      .await
      .unwrap();

    // Simulate a queued generation created before the completion guard existed:
    // no mutation-side cancellation can substitute for dispatch authorization.
    let (_, legacy_closed_job) =
      queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, owner_id, task_database, task, custom).await;
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$2 WHERE row_id=$1 AND field_id=$3")
      .bind(task)
      .bind(json!(complete))
      .bind(status)
      )
      .await
      .unwrap();
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
        None,
        Some(service.reminders.as_ref()),
        &legacy_closed_job.data
      )
      .await
      .unwrap()
      .is_none(),
      "legacy Closed generation must fail the current status check"
    );
    repo
      .update_cell_value(
        task,
        status,
        DatabaseCellValueData::Status(open.clone()),
        owner_id,
        Default::default(),
        None,
      )
      .await
      .unwrap();

    let (_, disabled_job) = queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, owner_id, task_database, task, custom).await;
    let owner_inbox_before = notification_service.unread_count(owner_id).await.unwrap();
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE users SET status='disabled' WHERE id=$1")
      .bind(owner_id)
      )
      .await
      .unwrap();
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
        None,
        Some(service.reminders.as_ref()),
        &disabled_job.data
      )
      .await
      .unwrap()
      .is_none()
    );
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE users SET status='active' WHERE id=$1")
      .bind(owner_id)
      )
      .await
      .unwrap();
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
        None,
        Some(service.reminders.as_ref()),
        &disabled_job.data
      )
      .await
      .unwrap()
      .is_none(),
      "active account restore cannot revive dropped generation"
    );
    assert_eq!(
      notification_service.unread_count(owner_id).await.unwrap(),
      owner_inbox_before
    );
    helpers::add_workspace_member(&pool, workspace_id, member_id).await;
    let (_, revoked_job) = queue_task_reminder(&service,&scheduler, &pool, &queue,workspace_id, member_id, task_database, task, custom).await;
    execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id=$1 AND user_id=$2")
      .bind(workspace_id)
      .bind(member_id)
      )
      .await
      .unwrap();
    assert!(
      myoxus_api::database_reminder_notification::dispatch_database_row_reminder_notification(
        &notification_service,
        None,
        Some(service.reminders.as_ref()),
        &revoked_job.data
      )
      .await
      .unwrap()
      .is_none()
    );
    assert_eq!(notification_service.unread_count(member_id).await.unwrap(), 0);

    assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1 AND role_key='task.status'").bind(task_database)).await.is_err());
    assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET config_json='{}'::jsonb WHERE id=$1").bind(custom)).await.is_err());
    let current=service.reminders.set_database_row_reminder(owner_id,task_database,task,custom,30).await.expect("protected Start role remains usable");
    service.reminders.delete_database_row_reminder(owner_id,task_database,current.id).await.unwrap();
    })
    .catch_unwind()
    .await;

    let redis_client = redis::Client::open(redis_url).expect("reminder Redis cleanup client");
    let mut redis = redis_client
      .get_multiplexed_async_connection()
      .await
      .expect("reminder Redis cleanup connection");
    let keys: Vec<String> = redis.keys(format!("{prefix}:*")).await.expect("reminder Redis keys");
    if !keys.is_empty() {
      let _: usize = redis.del(keys).await.expect("delete reminder Redis keys");
    }

    sqlx::query(
      "DELETE FROM outbox_events WHERE event_type='database_reminder_due' AND payload->'dispatch'->>'workspaceId'=$1",
    )
    .bind(workspace_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup reminder handoffs");
    helpers::cleanup_users(&pool, &[owner_id, member_id]).await;
    if let Err(panic) = body {
      resume_unwind(panic);
    }
  });
}

#[test]
fn database_schedule_window_pushes_inclusive_overlap_and_pagination_to_postgres() {
  helpers::block_on_large_stack("database-schedule-window", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-schedule-window-owner").await;
    let body = AssertUnwindSafe(async {
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } fields { id fieldType } } }",
        "variables": { "input": {
          "workspaceId": workspace_id.to_string(),
          "title": "Schedule overlap",
          "initialViewKind": "Table"
        }}
      }),
    )
    .await;
    let database_id = Uuid::parse_str(
      gql_data(&created, &["createDatabase"])["database"]["id"]
        .as_str()
        .expect("database id"),
    )
    .expect("database UUID");
    let title_field_id = gql_data(&created, &["createDatabase", "fields"])
      .as_array()
      .expect("initial fields")
      .iter()
      .find(|field| field["fieldType"] == "Title")
      .and_then(|field| field["id"].as_str())
      .expect("Title field id")
      .to_string();
    let field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseFieldInput!) { createDatabaseField(input: $input) { id } }",
        "variables": { "input": {
          "databaseId": database_id.to_string(),
          "name": "Window",
          "fieldType": "DateTime",
          "config": { "dateTime": { "defaultTimeZone": "UTC", "allowReminders": false } }
        }}
      }),
    )
    .await;
    let field_id = Uuid::parse_str(
      gql_data(&field, &["createDatabaseField"])["id"]
        .as_str()
        .expect("field id"),
    )
    .expect("field UUID");
    let composed_query_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseViewInput!) { createDatabaseView(input: $input) { id } }",
        "variables": { "input": {
          "databaseId": database_id.to_string(),
          "name": "Boundary schedule query",
          "viewKind": "Table",
          "config": { "table": {
            "titleFieldId": title_field_id,
            "visibleFieldIds": [title_field_id, field_id.to_string()],
            "searchFieldIds": [title_field_id],
            "sort": [{ "fieldId": title_field_id, "direction": "Desc" }],
            "filter": [{ "fieldId": title_field_id, "operator": "Contains", "value": { "text": "boundary" } }]
          }}
        }}
      }),
    )
    .await;
    let composed_query_view_id = gql_data(&composed_query_view, &["createDatabaseView"])["id"]
      .as_str()
      .expect("composed query view id");

    let notes_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseFieldInput!) { createDatabaseField(input: $input) { id } }",
        "variables": { "input": { "databaseId": database_id.to_string(), "name": "Search notes", "fieldType": "Text" } }
      }),
    )
    .await;
    let notes_field_id = gql_data(&notes_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("notes field id");
    let gantt_view = helpers::gql(&app, owner_session, json!({
      "query": "mutation($input: CreateDatabaseViewInput!) { createDatabaseView(input: $input) { id } }",
      "variables": { "input": { "databaseId": database_id.to_string(), "name": "Gantt search before paging", "viewKind": "Gantt", "config": { "gantt": {
        "titleFieldId": title_field_id, "startFieldId": field_id.to_string(), "visibleFieldIds": [title_field_id, notes_field_id],
        "sort": [{ "fieldId": title_field_id, "direction": "Desc" }],
        "group": { "fieldId": field_id.to_string(), "showEmptyGroups": true }
      }}}}
    })).await;
    let gantt_view_id = gql_data(&gantt_view, &["createDatabaseView"])["id"]
      .as_str()
      .expect("Gantt view id");

    let fixtures = [
      (
        "left-boundary",
        "2026-07-09T20:00:00Z",
        Some("2026-07-10T00:00:00Z"),
        false,
      ),
      (
        "right-boundary",
        "2026-07-10T23:59:59Z",
        Some("2026-07-11T08:00:00Z"),
        false,
      ),
      (
        "encompassing",
        "2026-07-01T00:00:00Z",
        Some("2026-07-20T00:00:00Z"),
        false,
      ),
      ("point", "2026-07-10T12:00:00Z", None, false),
      ("all-day", "2026-07-10T00:00:00Z", None, true),
      ("outside", "2026-07-11T12:00:00Z", None, false),
      ("timezone-normalized", "2026-07-09T22:00:00Z", None, false),
    ];
    for (position, (title, start, end, all_day)) in fixtures.into_iter().enumerate() {
      let row_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO workspace_database_rows (id, database_id, title, position, created_by, updated_by) VALUES ($1, $2, $3, $4, $5, $5)",
      )
      .bind(row_id)
      .bind(database_id)
      .bind(title)
      .bind(position as i32)
      .bind(owner_id)
      .execute(&pool)
      .await
      .expect("schedule Row fixture");
      sqlx::query(
        "INSERT INTO workspace_database_cell_values (row_id, field_id, database_id, value_json, updated_by) VALUES ($1, $2, $3, $4, $5)",
      )
      .bind(row_id)
      .bind(field_id)
      .bind(database_id)
      .bind(json!({
        "start": start,
        "end": end,
        "allDay": all_day,
        "timeZone": if title == "timezone-normalized" { "Europe/Berlin" } else { "UTC" }
      }))
      .bind(owner_id)
      .execute(&pool)
      .await
      .expect("schedule Cell fixture");
      if title == "point" || title == "outside" {
        let note = helpers::gql(&app, owner_session, json!({
          "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
          "variables": { "input": { "databaseId": database_id.to_string(), "rowId": row_id.to_string(), "fieldId": notes_field_id, "value": { "text": "boundary" } } }
        })).await;
        gql_data(&note, &["updateDatabaseCellValue"]);
      }
    }

    let query_window = |first: i64, offset: Option<i64>, after: Option<&str>, start: &str, end: &str| {
      helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "query($workspaceId: String!, $databaseId: ID!, $first: Int, $offset: Int, $after: String, $scheduleWindow: DatabaseScheduleWindowInput) { workspace(id: $workspaceId) { databaseRows(databaseId: $databaseId, first: $first, offset: $offset, after: $after, scheduleWindow: $scheduleWindow) { totalCount endCursor rows { row { title } } } } }",
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id.to_string(),
            "first": first,
            "offset": offset,
            "after": after,
            "scheduleWindow": { "fieldId": field_id.to_string(), "start": start, "end": end }
          }
        }),
      )
    };
    let first_page = query_window(2, None, None, "2026-07-10T00:00:00Z", "2026-07-10T23:59:59Z").await;
    let first_page = gql_data(&first_page, &["workspace", "databaseRows"]);
    assert_eq!(first_page["totalCount"], 5);
    assert_eq!(first_page["rows"].as_array().expect("first schedule page").len(), 2);
    let first_cursor = first_page["endCursor"]
      .as_str()
      .expect("schedule page returns a stable cursor");
    let first_titles = first_page["rows"]
      .as_array()
      .expect("first schedule rows")
      .iter()
      .map(|row| row["row"]["title"].as_str().expect("first schedule title"))
      .collect::<BTreeSet<_>>();
    let second_page = query_window(
      10,
      None,
      Some(first_cursor),
      "2026-07-10T00:00:00Z",
      "2026-07-10T23:59:59Z",
    )
    .await;
    let second_rows = gql_data(&second_page, &["workspace", "databaseRows"])["rows"]
      .as_array()
      .expect("second schedule page");
    assert_eq!(second_rows.len(), 3);
    assert!(
      second_rows
        .iter()
        .all(|row| { !first_titles.contains(row["row"]["title"].as_str().expect("second schedule title"),) })
    );

    let normalized = query_window(20, Some(0), None, "2026-07-09T22:00:00Z", "2026-07-09T22:00:00Z").await;
    let normalized_titles = gql_data(&normalized, &["workspace", "databaseRows", "rows"])
      .as_array()
      .expect("normalized rows")
      .iter()
      .map(|row| row["row"]["title"].as_str().expect("normalized title"))
      .collect::<Vec<_>>();
    assert!(normalized_titles.contains(&"timezone-normalized"));
    assert!(!normalized_titles.contains(&"outside"));

    let composed = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $scheduleWindow: DatabaseScheduleWindowInput!, $search: String!) { workspace(id: $workspaceId) { databaseRows(databaseId: $databaseId, viewId: $viewId, scheduleWindow: $scheduleWindow, search: $search) { totalCount rows { row { title } } } } }",
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id.to_string(),
          "viewId": composed_query_view_id,
          "scheduleWindow": {
            "fieldId": field_id.to_string(),
            "start": "2026-07-10T00:00:00Z",
            "end": "2026-07-10T23:59:59Z"
          },
          "search": "boundary"
        }
      }),
    )
    .await;
    let composed = gql_data(&composed, &["workspace", "databaseRows"]);
    assert_eq!(composed["totalCount"], 2);
    assert_eq!(composed["rows"][0]["row"]["title"], "right-boundary");
    assert_eq!(composed["rows"][1]["row"]["title"], "left-boundary");

    let gantt_page = |first: i64, after: Option<&str>| {
      helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "query($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $first: Int, $after: String, $scheduleWindow: DatabaseScheduleWindowInput!, $search: String!) { workspace(id: $workspaceId) { databaseRows(databaseId: $databaseId, viewId: $viewId, first: $first, after: $after, scheduleWindow: $scheduleWindow, search: $search) { totalCount endCursor rows { row { title } groupKeys } } databaseRowGroups(databaseId: $databaseId, viewId: $viewId, scheduleWindow: $scheduleWindow, search: $search) { key rowCount } } }",
          "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id.to_string(), "viewId": gantt_view_id, "first": first, "after": after,
            "scheduleWindow": { "fieldId": field_id.to_string(), "start": "2026-07-10T00:00:00Z", "end": "2026-07-10T23:59:59Z" }, "search": "boundary" }
        }),
      )
    };
    let gantt_first = gantt_page(1, None).await;
    let first = gql_data(&gantt_first, &["workspace", "databaseRows"]);
    assert_eq!(
      first["totalCount"], 3,
      "Title OR visible searchable metadata must filter before paging and exclude out-of-window matches"
    );
    assert_eq!(first["rows"][0]["row"]["title"], "right-boundary");
    let gantt_rest = gantt_page(10, Some(first["endCursor"].as_str().expect("filtered cursor"))).await;
    let rest = gql_data(&gantt_rest, &["workspace", "databaseRows"]);
    assert_eq!(rest["rows"].as_array().map(Vec::len), Some(2));
    assert_eq!(rest["rows"][0]["row"]["title"], "point");
    assert_eq!(rest["rows"][1]["row"]["title"], "left-boundary");
    let groups = gql_data(&gantt_first, &["workspace", "databaseRowGroups"])
      .as_array()
      .expect("Gantt summaries");
    assert_eq!(
      groups
        .iter()
        .map(|group| group["rowCount"].as_i64().expect("group count"))
        .sum::<i64>(),
      3
    );
    for row in first["rows"]
      .as_array()
      .expect("first filtered rows")
      .iter()
      .chain(rest["rows"].as_array().expect("remaining filtered rows"))
    {
      assert!(
        row["groupKeys"]
          .as_array()
          .expect("server membership")
          .iter()
          .all(|key| groups
            .iter()
            .any(|group| &group["key"] == key && group["rowCount"].as_i64().expect("matching count") > 0))
      );
    }
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner_id], body).await;
  });
}
