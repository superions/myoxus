// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database atomic bulk cell, delete/restore, position, and idempotency tests (PDB-26).

use super::*;

// ────────────────────────────────────────────────────────────────────────────
// P-DB-26: bulk operations and transaction safety
// ────────────────────────────────────────────────────────────────────────────

#[test]
fn pdb26_bulk_set_cell_value_commits_atomically_and_reports_per_row_diagnostics() {
  // P-DB-26: a bulk cell-set mutation must commit all-or-nothing and
  // return per-row success/diagnostics. We seed 10 rows plus a Text
  // field, run a bulk set on 8 of them, and assert (a) every targeted
  // row reflects the new value, (b) the two un-targeted rows are
  // untouched, (c) every requested row appears in the diagnostic stream.
  helpers::block_on_large_stack("pdb26-bulk-set-cell", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-set-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateBulkDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 bulk set",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let data = gql_data(&created, &["createDatabase"]);
    let database_id = data["database"]["id"].as_str().expect("database id").to_string();

    // Add a writable Text field; Title is reserved for the row document.
    let field_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateNotesField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Notes",
            "fieldType": "Text"
          }
        }
      }),
    )
    .await;
    let notes_field_id = gql_data(&field_resp, &["createDatabaseField"])["id"]
      .as_str()
      .expect("notes field id")
      .to_string();

    let mut row_ids: Vec<String> = Vec::with_capacity(10);
    for idx in 0..10 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateBulkRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("bulk-row-{idx:02}")
            }
          }
        }),
      )
      .await;
      assert!(resp.get("errors").is_none(), "row create #{idx} must succeed: {resp:#}");
      row_ids.push(
        gql_data(&resp, &["createDatabaseRow", "row"])["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    let targeted: Vec<String> = row_ids.iter().take(8).cloned().collect();
    let targeted_json: Vec<Value> = targeted
      .iter()
      .map(|row_id| json!({ "rowId": row_id, "value": { "text": "bulk-applied" } }))
      .collect();

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkSet($input: BulkSetDatabaseCellValueInput!) {
          bulkSetDatabaseCellValue(input: $input) {
            total
            successCount
            failureCount
            transactionCommitted
            succeeded
            failed { rowId success errorCode errorMessage }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "fieldId": notes_field_id,
            "rows": targeted_json
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk set must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkSetDatabaseCellValue"]);
    assert_eq!(result["total"], 8);
    assert_eq!(result["successCount"], 8);
    assert_eq!(result["failureCount"], 0);
    assert_eq!(result["transactionCommitted"], true);
    assert_eq!(result["succeeded"].as_array().expect("succeeded").len(), 8);
    assert_eq!(result["failed"].as_array().expect("failed").len(), 0);

    // Every targeted row now has the bulk-applied notes value.
    let r = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ListAll($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 50) {
              rows {
                row { id title }
                cells { fieldId value { kind text } }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let rows = gql_data(&r, &["workspace", "databaseRows", "rows"])
      .as_array()
      .expect("rows");
    assert_eq!(rows.len(), 10);
    for row in rows {
      let row_id = row["row"]["id"].as_str().expect("row id");
      let cells = row["cells"].as_array().expect("cells");
      let notes_cell = cells.iter().find(|c| c["fieldId"] == notes_field_id);
      if targeted.contains(&row_id.to_string()) {
        let cell = notes_cell.expect("notes cell must exist on targeted row");
        assert_eq!(cell["value"]["text"], "bulk-applied");
      } else {
        assert!(notes_cell.is_none(), "untargeted row {row_id} must have no notes cell");
      }
    }

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_bulk_set_cell_value_rolls_back_when_one_row_targets_unknown_field() {
  // P-DB-26: when one row's cell write would target a non-existent field,
  // the entire batch must roll back. We attempt a multi-field bulk patch
  // with one valid and one unknown field id; the service must reject the
  // whole batch up front (pre-validation) so no row is touched.
  helpers::block_on_large_stack("pdb26-bulk-rollback", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-rb-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateBulkRbDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 bulk rollback",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let data = gql_data(&created, &["createDatabase"]);
    let database_id = data["database"]["id"].as_str().expect("database id").to_string();

    // Add a writable Text field; the bogus id below is then a peer
    // field that does not belong to this database.
    let field_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateNotesField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Notes",
            "fieldType": "Text"
          }
        }
      }),
    )
    .await;
    let notes_field_id = gql_data(&field_resp, &["createDatabaseField"])["id"]
      .as_str()
      .expect("notes field id")
      .to_string();

    let row_a_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
        "variables": { "input": { "databaseId": database_id, "title": "row-a" } }
      }),
    )
    .await;
    let row_a = gql_data(&row_a_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row a id")
      .to_string();
    let row_b_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
        "variables": { "input": { "databaseId": database_id, "title": "row-b" } }
      }),
    )
    .await;
    let row_b = gql_data(&row_b_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row b id")
      .to_string();

    // Pre-seed row_a with a notes value so we can detect the rollback.
    let _ = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation Set($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { value { kind text } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_a,
            "fieldId": notes_field_id,
            "value": { "text": "row-a-original" }
          }
        }
      }),
    )
    .await;

    let bogus_field_id = Uuid::new_v4().to_string();
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkApply($input: BulkApplyDatabaseCellPatchesInput!) {
          bulkApplyDatabaseCellPatches(input: $input) {
            total successCount failureCount transactionCommitted
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "patches": [
              {
                "rowId": row_a,
                "cells": [
                  { "fieldId": notes_field_id, "value": { "text": "first-row-ok" } }
                ]
              },
              {
                "rowId": row_b,
                "cells": [
                  { "fieldId": bogus_field_id, "value": { "text": "ghost-write" } }
                ]
              }
            ]
          }
        }
      }),
    )
    .await;
    assert!(
      resp.get("errors").is_some(),
      "bulk apply with unknown field must error, got: {resp:#}"
    );

    // row_a must still carry its pre-seeded notes value because the
    // whole batch rolled back. row_b's notes field never received any
    // value, and that must still hold.
    let r = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ListAll($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 10) {
              rows { row { id } cells { fieldId value { kind text } } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let rows = gql_data(&r, &["workspace", "databaseRows", "rows"])
      .as_array()
      .expect("rows");
    let row_a_record = rows
      .iter()
      .find(|r| r["row"]["id"] == row_a)
      .expect("row_a must still exist");
    let cells = row_a_record["cells"].as_array().expect("cells");
    let notes_cell = cells
      .iter()
      .find(|c| c["fieldId"] == notes_field_id)
      .expect("notes cell must still exist on row_a");
    assert_eq!(
      notes_cell["value"]["text"], "row-a-original",
      "row_a notes value must remain unchanged after rollback"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_bulk_delete_and_restore_round_trip_with_per_row_diagnostics() {
  // P-DB-26 (reopen 2026-07-08): bulk delete is real soft-delete; bulk
  // restore is real restore. The pair is exercised end-to-end through
  // the GraphQL surface so the per-row diagnostics and the
  // listing-then-restoring sequence all hold together.
  //
  // The old assertion (`successCount == 0` on restore) was the
  // wrong-direction guard: it locked in the no-op behaviour the
  // previous schema enforced. The canonical schema has
  // `workspace_database_rows.deleted_at` and `bulkRestoreDatabaseRows`
  // must actually flip it back to NULL, so the post-restore listing
  // re-surfaces the rows.
  helpers::block_on_large_stack("pdb26-bulk-delete-restore", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-dr-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDrDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 delete+restore",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("database id")
      .to_string();

    let mut row_ids: Vec<String> = Vec::with_capacity(4);
    for idx in 0..4 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
          "variables": { "input": { "databaseId": database_id, "title": format!("row-{idx}") } }
        }),
      )
      .await;
      row_ids.push(
        gql_data(&resp, &["createDatabaseRow", "row"])["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    // Bulk delete 3 known + 1 unknown row. The unknown row appears in
    // the failed diagnostic stream, the others are soft-deleted in one
    // transaction.
    let bogus = Uuid::new_v4().to_string();
    let mut delete_ids = row_ids.iter().take(3).cloned().collect::<Vec<_>>();
    delete_ids.push(bogus.clone());
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkDelete($input: BulkDeleteDatabaseRowsInput!) {
          bulkDeleteDatabaseRows(input: $input) {
            total successCount failureCount transactionCommitted
            succeeded
            failed { rowId success errorCode errorMessage }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowIds": delete_ids
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk delete must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkDeleteDatabaseRows"]);
    assert_eq!(result["total"], 4);
    assert_eq!(result["successCount"], 3);
    assert_eq!(result["failureCount"], 1);
    let failed = result["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 1);
    assert_eq!(failed[0]["rowId"], bogus);
    assert_eq!(failed[0]["success"], false);
    assert!(failed[0]["errorCode"].is_string());

    // The remaining row (the one we did not delete) is still visible,
    // the soft-deleted ones are not.
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Remaining($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 10) {
              totalCount
              rows { row { id title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let page = gql_data(&resp, &["workspace", "databaseRows"]);
    assert_eq!(page["totalCount"], 1, "soft-deleted rows must be hidden: {page:#}");
    let remaining = page["rows"].as_array().expect("rows");
    assert_eq!(remaining[0]["row"]["id"], row_ids[3]);

    // Confirm directly at the SQL layer that the rows are soft-deleted
    // (deleted_at IS NOT NULL) and that the new job provenance column
    // is null (these rows were not created by a bulk import).
    let soft_deleted: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_rows
        WHERE id = ANY($1) AND deleted_at IS NOT NULL",
    )
    .bind(
      row_ids
        .iter()
        .take(3)
        .map(|s| Uuid::parse_str(s).expect("row uuid"))
        .collect::<Vec<_>>(),
    )
    .fetch_one(&pool)
    .await
    .expect("count soft-deleted rows");
    assert_eq!(soft_deleted, 3, "bulk delete must set deleted_at on every target row");

    // Bulk restore against the three soft-deleted rows must surface
    // them again. The diagnostic stream reports no failures.
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkRestore($input: BulkRestoreDatabaseRowsInput!) {
          bulkRestoreDatabaseRows(input: $input) {
            total successCount failureCount
            failed { rowId success errorCode }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowIds": row_ids.iter().take(3).cloned().collect::<Vec<_>>()
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk restore must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkRestoreDatabaseRows"]);
    assert_eq!(result["total"], 3);
    assert_eq!(result["successCount"], 3, "restore must flip deleted_at back to NULL");
    assert_eq!(result["failureCount"], 0);
    let failed = result["failed"].as_array().expect("failed");
    assert_eq!(failed.len(), 0);

    // The listing re-surfaces the previously soft-deleted rows.
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Restored($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 10) {
              totalCount
              rows { row { id title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let page = gql_data(&resp, &["workspace", "databaseRows"]);
    assert_eq!(
      page["totalCount"], 4,
      "restored rows must be visible in the listing again: {page:#}"
    );
    let alive: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_rows
        WHERE id = ANY($1) AND deleted_at IS NULL",
    )
    .bind(
      row_ids
        .iter()
        .take(3)
        .map(|s| Uuid::parse_str(s).expect("row uuid"))
        .collect::<Vec<_>>(),
    )
    .fetch_one(&pool)
    .await
    .expect("count restored rows");
    assert_eq!(alive, 3, "every restored row must have deleted_at = NULL");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_csv_partial_failure_returns_per_row_diagnostics() {
  // P-DB-26 (reopen 2026-07-08): a CSV with two well-formed rows and
  // one row whose amount overflows the configured cell-value limit
  // must surface the failing row in `failedRows` instead of
  // short-circuiting on the first error and aborting the import. The
  // two well-formed rows must still land in the resulting database.
  helpers::block_on_large_stack("pdb26-csv-partial-failure", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-csv-partial-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let permission_store: Arc<dyn AuthStore> = auth_store.clone();
    let repo = Arc::new(PgDatabaseRepository::new(
      pool.clone(),
      crate::helpers::database_starter_catalog(),
    ));
    let service = DatabaseServices::new(
      repo.clone(),
      DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
      Arc::new(PermissionService::new(permission_store)),
      DatabaseLimits::default(),
      Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      )),
      crate::helpers::database_starter_catalog(),
      myoxus_application::database::DatabaseServiceDependencies::disabled(),
    );

    // First seed a database_import_jobs row directly so we can drive
    // `run_bulk_import_job` without a Redis queue. The CSV import
    // path stamps `created_by_job_id` on every row it creates; that
    // provenance is what compensation will use to undo the import on
    // cancel.
    let job_id = Uuid::new_v4();
    sqlx::query(
      r#"
        INSERT INTO database_import_jobs
          (id, workspace_id, actor_id, kind, idempotency_key, status,
           payload_summary_json, created_at)
        VALUES ($1, $2, $3, 'bulk_import', $4, 'queued', '{}'::jsonb, NOW())
      "#,
    )
    .bind(job_id)
    .bind(workspace_id)
    .bind(owner_id)
    .bind(format!("pdb26-partial-{}", job_id))
    .execute(&pool)
    .await
    .expect("seed database_import_jobs row");

    // Three rows: A and B are valid; C's amount column contains a
    // value the Number validator rejects (text in a numeric column).
    let csv = b"Title,Amount\r\nAlpha,12.5\r\nBravo,7.25\r\nCharlie,not-a-number\r\n";
    let result = service
      .import_export
      .run_bulk_import_job(
        job_id,
        owner_id,
        "P-DB-26 partial import".to_string(),
        csv.to_vec(),
        DatabaseCsvImportOptions {
          dialect: Default::default(),
          first_row_is_header: Some(true),
          mapping: Vec::new(),
        },
      )
      .await
      .expect("bulk import job runs");

    assert_eq!(result["status"], "succeeded");
    let created = result["createdRowCount"].as_i64().expect("created row count");
    assert_eq!(created, 2, "two well-formed rows must land: {result:#}");
    let failed = result["failedRows"].as_array().expect("failed rows array");
    assert_eq!(failed.len(), 1, "exactly one row must surface as failed: {result:#}");
    assert!(failed[0]["rowId"].is_string(), "failed row must carry a stable row id");
    assert!(
      failed[0]["errorCode"].is_string(),
      "failed row must carry an error code"
    );
    assert!(
      failed[0]["errorMessage"].is_string(),
      "failed row must carry a human-readable error message"
    );

    // The database the import created must hold exactly the two valid
    // rows; the rejected row never persisted.
    let database_id = result["database"]["database"]["id"].as_str().expect("database id");
    let listing = sqlx::query_scalar::<_, i64>(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_rows
        WHERE database_id = $1 AND deleted_at IS NULL",
    )
    .bind(Uuid::parse_str(database_id).expect("database uuid"))
    .fetch_one(&pool)
    .await
    .expect("count live rows");
    assert_eq!(listing, 2, "only the two well-formed rows must persist");

    // The job row is now `succeeded` with the result_json recorded.
    let job_status: String = sqlx::query_scalar("SELECT status FROM database_import_jobs WHERE id = $1")
      .bind(job_id)
      .fetch_one(&pool)
      .await
      .expect("job status");
    assert_eq!(job_status, "succeeded");

    // Cleanup the GraphQL-owned database (and the rest of the
    // workspace rows).
    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_cancelled_bulk_import_compensates_rows_and_database() {
  // P-DB-26 (reopen 2026-07-08): when the operator requests
  // cancellation before the worker finishes, the import must leave no
  // half-imported rows in the database. Compensation deletes the rows
  // the job tagged via `created_by_job_id` and drops the database the
  // import created, then the job row is marked `cancelled`.
  helpers::block_on_large_stack("pdb26-cancel-compensation", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-cancel-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let permission_store: Arc<dyn AuthStore> = auth_store.clone();
    let repo = Arc::new(PgDatabaseRepository::new(
      pool.clone(),
      crate::helpers::database_starter_catalog(),
    ));
    let service = DatabaseServices::new(
      repo.clone(),
      DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
      Arc::new(PermissionService::new(permission_store)),
      DatabaseLimits::default(),
      Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      )),
      crate::helpers::database_starter_catalog(),
      myoxus_application::database::DatabaseServiceDependencies::disabled(),
    );

    let job_id = Uuid::new_v4();
    execute_catalog_pinned_content_fixture(
      &pool,
      sqlx::query(
        r#"
        INSERT INTO database_import_jobs
          (id, workspace_id, actor_id, kind, idempotency_key, status,
           payload_summary_json, created_at)
        VALUES ($1, $2, $3, 'bulk_import', $4, 'queued', '{}'::jsonb, NOW())
      "#,
      )
      .bind(job_id)
      .bind(workspace_id)
      .bind(owner_id)
      .bind(format!("pdb26-cancel-{}", job_id)),
    )
    .await
    .expect("seed database_import_jobs row");

    // Operator-driven cancellation before the worker even runs.
    let requested = service
      .import_export
      .request_bulk_operation_cancellation(owner_id, workspace_id, job_id)
      .await
      .expect("request cancellation");
    assert!(requested.cancellation_requested_at.is_some());

    // Worker now runs; the import path sees the cancellation marker,
    // deletes any rows it created (none on this run), drops the
    // database the import was about to fill, and reports
    // MIX_DATABASE_IMPORT_CANCELLED.
    let csv = b"Title,Amount\r\nAlpha,1.0\r\n";
    let result = service
      .import_export
      .run_bulk_import_job(
        job_id,
        owner_id,
        "P-DB-26 cancelled".to_string(),
        csv.to_vec(),
        DatabaseCsvImportOptions {
          dialect: Default::default(),
          first_row_is_header: Some(true),
          mapping: Vec::new(),
        },
      )
      .await
      .expect("worker resolves cancellation cleanly");

    assert_eq!(result["status"], "cancelled");

    // No database should have survived the cancellation.
    let live_databases: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL",
    )
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("count live databases");
    assert_eq!(live_databases, 0, "cancelled import must drop the created database");

    // No rows must have survived either.
    let live_rows: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM workspace_database_rows WHERE created_by_job_id = $1")
        .bind(job_id)
        .fetch_one(&pool)
        .await
        .expect("count rows tagged by the cancelled job");
    assert_eq!(live_rows, 0, "no row tagged with the cancelled job may remain");

    // The job row is now in the `cancelled` state with timestamps
    // recorded so the runbook can audit what happened.
    let job_status: String = sqlx::query_scalar("SELECT status FROM database_import_jobs WHERE id = $1")
      .bind(job_id)
      .fetch_one(&pool)
      .await
      .expect("job status");
    assert_eq!(job_status, "cancelled");
    let cancelled_at: Option<chrono::DateTime<chrono::Utc>> =
      sqlx::query_scalar("SELECT cancelled_at FROM database_import_jobs WHERE id = $1")
        .bind(job_id)
        .fetch_one(&pool)
        .await
        .expect("cancelled_at");
    assert!(cancelled_at.is_some(), "cancelled_at must be stamped on the job row");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_idempotent_bulk_import_returns_existing_result_on_duplicate_key() {
  // P-DB-26 (reopen 2026-07-08): the partial unique index on
  // (workspace_id, idempotency_key) blocks two concurrent live jobs
  // from sharing a key, but a `succeeded` job must also short-circuit
  // re-runs of the same idempotency key so callers can safely retry
  // network failures without producing duplicate rows.
  helpers::block_on_large_stack("pdb26-idempotent-bulk-import", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-idem-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://127.0.0.1:6380".to_string());
    let prefix = format!("pdb26-idem-{}", Uuid::new_v4());
    let body = AssertUnwindSafe(async {
      let queue = RedisQueue::new(&redis_url, prefix.clone()).expect("isolated Database Redis queue");
      let permission_store: Arc<dyn AuthStore> = auth_store.clone();
      let repo = Arc::new(PgDatabaseRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let service = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permission_store)),
        DatabaseLimits::default(),
        Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(
          pool.clone(),
          crate::helpers::database_starter_catalog(),
        )),
        crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled()
          .with_job_queue(Arc::new(DatabaseRedisQueue { queue: queue.clone() })),
      );

      let idempotency_key = prefix.clone();
      let csv = b"Title,Amount\r\nAlpha,3.5\r\nBravo,9.0\r\n";
      let admitted = service
        .import_export
        .enqueue_bulk_import_job(
          owner_id,
          workspace_id,
          idempotency_key.clone(),
          json!({}),
          "P-DB-26 idempotent".to_string(),
          csv,
          DatabaseCsvImportOptions {
            dialect: Default::default(),
            first_row_is_header: Some(true),
            mapping: Vec::new(),
          },
        )
        .await
        .expect("enqueue native CSV import");
      let job_id = admitted.id;
      let job = queue
        .dequeue("database", 1)
        .await
        .expect("dequeue native CSV import")
        .expect("queued import envelope");
      let handler = myoxus_api::database_worker::DatabaseQueueHandler::new(
        service.projection.clone(),
        service.import_export.clone(),
      );
      let first = handler.process(&job).await.expect("first run").expect("import result");
      assert_eq!(first["status"], "succeeded");
      let first_database_id = first["database"]["database"]["id"]
        .as_str()
        .expect("database id")
        .to_string();

      // Second call with the same job id must short-circuit and return
      // the prior summary untouched. No second database, no duplicate
      // rows.
      let second = handler.process(&job).await.expect("second run").expect("import result");
      assert_eq!(second["status"], "succeeded");
      assert_eq!(
        second["database"]["database"]["id"].as_str(),
        Some(first_database_id.as_str()),
        "idempotent retry must return the original database, not a new one"
      );
      assert_eq!(
        second["createdRowCount"].as_i64(),
        Some(2),
        "idempotent retry must not duplicate the row count"
      );

      // SQL ground truth: exactly one database and exactly two live
      // rows exist for the workspace.
      let database_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL",
      )
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count databases");
      assert_eq!(
        database_count, 1,
        "idempotent retry must not create a parallel database"
      );
      let row_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*)::BIGINT FROM workspace_database_rows WHERE created_by_job_id = $1 AND deleted_at IS NULL",
      )
      .bind(job_id)
      .fetch_one(&pool)
      .await
      .expect("count rows");
      assert_eq!(row_count, 2, "idempotent retry must not duplicate rows");

      // Attempting to enqueue a fresh job with the same idempotency key
      // while the previous run is still live must hand back the existing
      // record rather than create a parallel run.
      let live = service
        .import_export
        .enqueue_bulk_import_job(
          owner_id,
          workspace_id,
          idempotency_key.clone(),
          json!({}),
          "P-DB-26 idempotent replay".to_string(),
          csv,
          DatabaseCsvImportOptions {
            dialect: Default::default(),
            first_row_is_header: Some(true),
            mapping: Vec::new(),
          },
        )
        .await
        .expect("enqueue returns retained live job");
      assert_eq!(live.id, job_id);
      assert_eq!(live.status, DatabaseImportJobStatus::Succeeded);
    })
    .catch_unwind()
    .await;
    let redis_cleanup: redis::RedisResult<()> = async {
      let redis_client = redis::Client::open(redis_url)?;
      let mut redis = redis_client.get_multiplexed_async_connection().await?;
      let keys: Vec<String> = redis.keys(format!("{prefix}:*")).await?;
      if !keys.is_empty() {
        let _: usize = redis.del(keys).await?;
      }
      Ok(())
    }
    .await;
    helpers::cleanup_users(&pool, &[owner_id]).await;
    redis_cleanup.expect("delete isolated Database Redis fixture");
    if let Err(panic) = body {
      resume_unwind(panic);
    }
  });
}

#[test]
fn pdb26_retry_after_failure_resumes_with_same_idempotency_key() {
  // P-DB-26 (reopen 2026-07-08): a failed import leaves the job row
  // outside the live uniqueness window (the partial unique index
  // excludes `failed`), so a retry using the same idempotency key
  // must be allowed and must not duplicate the rows the original run
  // did create. We seed a failed job row directly (the migration's
  // partial unique index permits this) and then call the worker a
  // second time with fresh content.
  helpers::block_on_large_stack("pdb26-retry-after-failure", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-retry-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let permission_store: Arc<dyn AuthStore> = auth_store.clone();
    let repo = Arc::new(PgDatabaseRepository::new(
      pool.clone(),
      crate::helpers::database_starter_catalog(),
    ));
    let service = DatabaseServices::new(
      repo.clone(),
      DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
      Arc::new(PermissionService::new(permission_store)),
      DatabaseLimits::default(),
      Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      )),
      crate::helpers::database_starter_catalog(),
      myoxus_application::database::DatabaseServiceDependencies::disabled(),
    );

    // Seed a failed job row directly so the live-uniqueness window
    // permits a fresh run with the same key.
    let job_id = Uuid::new_v4();
    let idempotency_key = format!("pdb26-retry-{}", job_id);
    sqlx::query(
      r#"
        INSERT INTO database_import_jobs
          (id, workspace_id, actor_id, kind, idempotency_key, status,
           attempt_count, last_error_code, last_error_message,
           payload_summary_json, created_at, finished_at)
        VALUES ($1, $2, $3, 'bulk_import', $4, 'failed', 1,
                'MIX_DATABASE_PREVIEW_FAILED',
                'synthetic first-run failure',
                '{"retry": true}'::jsonb,
                NOW(), NOW())
      "#,
    )
    .bind(job_id)
    .bind(workspace_id)
    .bind(owner_id)
    .bind(&idempotency_key)
    .execute(&pool)
    .await
    .expect("seed failed database_import_jobs row");

    // Retry the worker with a well-formed CSV. It must succeed and
    // reset the job to `succeeded` (with the failure history wiped).
    let csv = b"Title,Amount\r\nAlpha,3.5\r\n";
    let summary = service
      .import_export
      .run_bulk_import_job(
        job_id,
        owner_id,
        "P-DB-26 retry after failure".to_string(),
        csv.to_vec(),
        DatabaseCsvImportOptions {
          dialect: Default::default(),
          first_row_is_header: Some(true),
          mapping: Vec::new(),
        },
      )
      .await
      .expect("retry run");
    assert_eq!(summary["status"], "succeeded");

    // SQL ground truth: status is now succeeded, the attempt counter
    // incremented past 1 (the failed run), the prior error columns
    // were cleared, and one row exists for the job.
    let row: (String, i32, Option<String>, Option<String>) = sqlx::query_as(
      "SELECT status, attempt_count, last_error_code, last_error_message
         FROM database_import_jobs WHERE id = $1",
    )
    .bind(job_id)
    .fetch_one(&pool)
    .await
    .expect("fetch updated job");
    assert_eq!(row.0, "succeeded");
    assert!(row.1 >= 2, "attempt_count must increment on retry, got {}", row.1);
    assert!(row.2.is_none(), "last_error_code must clear on success");
    assert!(row.3.is_none(), "last_error_message must clear on success");

    let row_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_rows
        WHERE created_by_job_id = $1 AND deleted_at IS NULL",
    )
    .bind(job_id)
    .fetch_one(&pool)
    .await
    .expect("count rows tagged by the retried job");
    assert_eq!(row_count, 1, "retry must persist exactly one row, not duplicate");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_bulk_update_row_positions_reorders_atomically() {
  // P-DB-26: bulk reorder must rewrite `position` for every targeted row
  // in a single transaction. We seed 4 rows, then ask the resolver to
  // reverse their order; the listing afterwards must reflect the new
  // sequence.
  helpers::block_on_large_stack("pdb26-bulk-reorder", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-reorder-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateReorderDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 reorder",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("database id")
      .to_string();

    let mut row_ids: Vec<String> = Vec::with_capacity(4);
    for idx in 0..4 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id position } } }",
          "variables": { "input": { "databaseId": database_id, "title": format!("row-{idx}") } }
        }),
      )
      .await;
      row_ids.push(
        gql_data(&resp, &["createDatabaseRow", "row"])["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    // Reverse positions: row 3 → 0, row 2 → 1, row 1 → 2, row 0 → 3.
    let updates: Vec<Value> = row_ids
      .iter()
      .rev()
      .enumerate()
      .map(|(new_pos, row_id)| json!({ "rowId": row_id, "position": new_pos as i32 }))
      .collect();

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkReorder($input: BulkUpdateDatabaseRowPositionsInput!) {
          bulkUpdateDatabaseRowPositions(input: $input) {
            total successCount failureCount transactionCommitted
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "updates": updates
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk reorder must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkUpdateDatabaseRowPositions"]);
    assert_eq!(result["total"], 4);
    assert_eq!(result["successCount"], 4);
    assert_eq!(result["transactionCommitted"], true);

    // The first row in the listing is now row_ids[3] (was last, now first).
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query List($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 10) {
              rows { row { id position title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let rows = gql_data(&resp, &["workspace", "databaseRows", "rows"])
      .as_array()
      .expect("rows");
    assert_eq!(rows.len(), 4);
    // After reverse: order is row_ids[3], row_ids[2], row_ids[1], row_ids[0].
    assert_eq!(rows[0]["row"]["id"], row_ids[3]);
    assert_eq!(rows[3]["row"]["id"], row_ids[0]);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_bulk_clear_cell_value_empties_targeted_cells() {
  // P-DB-26: bulk clear must wipe every targeted cell in one transaction.
  helpers::block_on_large_stack("pdb26-bulk-clear", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-clear-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateClearDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 clear",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("database id")
      .to_string();

    // Add a Text field that we can populate and clear.
    let field_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateTextField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Notes",
            "fieldType": "Text"
          }
        }
      }),
    )
    .await;
    let text_field_id = gql_data(&field_resp, &["createDatabaseField"])["id"]
      .as_str()
      .expect("text field id")
      .to_string();

    // Seed 3 rows with text values.
    let mut row_ids: Vec<String> = Vec::with_capacity(3);
    for idx in 0..3 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("clear-row-{idx}"),
              "cells": [{ "fieldId": text_field_id, "value": { "text": format!("value-{idx}") } }]
            }
          }
        }),
      )
      .await;
      row_ids.push(
        gql_data(&resp, &["createDatabaseRow", "row"])["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkClear($input: BulkClearDatabaseCellValueInput!) {
          bulkClearDatabaseCellValue(input: $input) {
            total successCount failureCount
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "fieldId": text_field_id,
            "rowIds": row_ids
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk clear must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkClearDatabaseCellValue"]);
    assert_eq!(result["total"], 3);
    assert_eq!(result["successCount"], 3);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb26_bulk_apply_cell_patches_applies_multi_field_writes_atomically() {
  // Set and Clear share one revision-guarded transaction; a stale endpoint
  // must preserve every value and revision, including preceding valid writes.
  helpers::block_on_large_stack("pdb26-bulk-patches", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-patches-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-patches-outsider").await;
    let body = AssertUnwindSafe(async {
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePatchesDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 patches",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("database id")
      .to_string();

    let notes_field_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateNotes($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": { "databaseId": database_id, "name": "Notes", "fieldType": "Text" }
        }
      }),
    )
    .await;
    let notes_field_id = gql_data(&notes_field_resp, &["createDatabaseField"])["id"]
      .as_str()
      .expect("notes field id")
      .to_string();

    let tags_field_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateTags($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": { "databaseId": database_id, "name": "Tags", "fieldType": "Text" }
        }
      }),
    )
    .await;
    let tags_field_id = gql_data(&tags_field_resp, &["createDatabaseField"])["id"]
      .as_str()
      .expect("tags field id")
      .to_string();

    let mut row_ids: Vec<String> = Vec::with_capacity(2);
    for idx in 0..2 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation Create($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id } } }",
          "variables": { "input": { "databaseId": database_id, "title": format!("orig-{idx}") } }
        }),
      )
      .await;
      row_ids.push(
        gql_data(&resp, &["createDatabaseRow", "row"])["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    let patches = json!([
      {
        "rowId": row_ids[0],
        "cells": [
          { "fieldId": notes_field_id, "value": { "text": "patched-note-a" } },
          { "fieldId": tags_field_id, "value": { "text": "patched-tag-a" } }
        ]
      },
      {
        "rowId": row_ids[1],
        "cells": [
          { "fieldId": notes_field_id, "value": { "text": "patched-note-b" } },
          { "fieldId": tags_field_id, "value": { "text": "patched-tag-b" } }
        ]
      }
    ]);

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkApply($input: BulkApplyDatabaseCellPatchesInput!) {
          bulkApplyDatabaseCellPatches(input: $input) {
            total successCount failureCount transactionCommitted
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "patches": patches
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "bulk apply must succeed: {resp:#}");
    let result = gql_data(&resp, &["bulkApplyDatabaseCellPatches"]);
    assert_eq!(result["total"], 2);
    assert_eq!(result["successCount"], 2);
    assert_eq!(result["transactionCommitted"], true);

    let read_cells = || {
      sqlx::query_as::<_, (Uuid, Uuid, Option<Value>, i64)>(
        "SELECT row_id, field_id, value_json, edit_revision FROM workspace_database_cell_values WHERE database_id = $1 ORDER BY row_id, field_id",
      ).bind(Uuid::parse_str(&database_id).expect("database UUID")).fetch_all(&pool)
    };
    let before = read_cells().await.expect("persisted bulk cells");
    for (row_id, note, tag) in [
      (&row_ids[0], "patched-note-a", "patched-tag-a"),
      (&row_ids[1], "patched-note-b", "patched-tag-b"),
    ] {
      for (field_id, value) in [(&notes_field_id, note), (&tags_field_id, tag)] {
        assert!(
          before.iter().any(|(row, field, stored, revision)| {
            row.to_string() == *row_id
              && field.to_string() == *field_id
              && *stored == Some(json!(value))
              && *revision == 1
          }),
          "bulk must persist every Cell, not just return success counts"
        );
      }
    }
    let apply = |session, revision| {
      helpers::gql(
        &app,
        session,
        json!({
          "query": "mutation($input: BulkApplyDatabaseCellPatchesInput!) { bulkApplyDatabaseCellPatches(input: $input) { transactionCommitted successCount } }",
          "variables": { "input": { "databaseId": database_id, "force": false, "patches": [{
            "rowId": row_ids[0], "cells": [
              { "fieldId": notes_field_id, "expectedEditRevision": 1, "value": { "text": "atomic replacement" } },
              { "fieldId": tags_field_id, "expectedEditRevision": revision, "clear": true }
            ]
          }] }}
        }),
      )
    };
    let stale = apply(owner_session, 99).await;
    let latest = assert_database_conflict(&stale, "MIX_DATABASE_BULK_CONFLICT");
    assert_eq!(latest["targets"].as_array().map(Vec::len), Some(2));
    assert!(
      latest["targets"]
        .as_array()
        .expect("guarded targets")
        .iter()
        .any(|target| target["rowId"] == row_ids[0]
          && target["fieldId"] == tags_field_id
          && target["expectedEditRevision"] == 99)
    );
    assert_eq!(
      read_cells().await.expect("cells after stale bulk"),
      before,
      "stale Clear must roll back the valid Set as well"
    );
    let denied = apply(outsider_session, 1).await;
    assert!(
      denied.get("errors").is_some(),
      "unauthorized bulk must fail: {denied:#}"
    );
    assert_eq!(read_cells().await.expect("cells after denied bulk"), before);
    let accepted = apply(owner_session, 1).await;
    assert_eq!(
      gql_data(&accepted, &["bulkApplyDatabaseCellPatches"])["transactionCommitted"],
      true
    );
    let after = read_cells().await.expect("cells after accepted Set/Clear");
    assert!(
      after
        .iter()
        .any(|(row, field, stored, revision)| row.to_string() == row_ids[0]
          && field.to_string() == notes_field_id
          && *stored == Some(json!("atomic replacement"))
          && *revision == 2)
    );
    assert!(
      after
        .iter()
        .any(|(row, field, stored, revision)| row.to_string() == row_ids[0]
          && field.to_string() == tags_field_id
          && stored.is_none()
          && *revision == 2)
    );
    assert_eq!(
      after
        .iter()
        .filter(|(row, _, _, _)| row.to_string() == row_ids[1])
        .collect::<Vec<_>>(),
      before
        .iter()
        .filter(|(row, _, _, _)| row.to_string() == row_ids[1])
        .collect::<Vec<_>>()
    );
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner_id, outsider_id], body).await;
  });
}

#[test]
fn pdb26_bulk_set_rejects_oversized_batch_with_limit_error() {
  // P-DB-26: the service must reject batches larger than
  // DATABASE_BULK_MAX_ROWS_PER_OPERATION before issuing any SQL.
  helpers::block_on_large_stack("pdb26-bulk-limit", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb26-bulk-limit-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateLimitDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-26 limit",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let data = gql_data(&created, &["createDatabase"]);
    let database_id = data["database"]["id"].as_str().expect("database id").to_string();
    let title_field_id = data["fields"]
      .as_array()
      .expect("fields")
      .iter()
      .find(|f| f["fieldType"] == "Title")
      .and_then(|f| f["id"].as_str())
      .expect("title field id")
      .to_string();

    let oversized = myoxus_domain::database::DATABASE_BULK_MAX_ROWS_PER_OPERATION + 1;
    let rows: Vec<Value> = (0..oversized)
      .map(|_| {
        json!({
          "rowId": Uuid::new_v4().to_string(),
          "value": { "text": "x" }
        })
      })
      .collect();

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation BulkSet($input: BulkSetDatabaseCellValueInput!) {
          bulkSetDatabaseCellValue(input: $input) { total }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "fieldId": title_field_id,
            "rows": rows
          }
        }
      }),
    )
    .await;
    assert!(
      resp.get("errors").is_some(),
      "oversized batch must be rejected, got: {resp:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}
