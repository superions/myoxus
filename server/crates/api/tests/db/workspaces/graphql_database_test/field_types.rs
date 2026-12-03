// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database field-type roundtrip tests (duration, status, users, percent, currency, date-time, files, unique-id).

use super::*;

#[test]
fn database_graphql_duration_field_roundtrips_config_cells_and_validation() {
  helpers::block_on_large_stack("database-duration-field-graphql", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-duration-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Duration contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_record = gql_data(&created, &["createDatabase"]);
    let database_id = created_record["database"]["id"].as_str().expect("database id");

    let duration_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDurationField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config {
              kind
              duration { displayUnit minMinutes maxMinutes }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Effort",
            "fieldType": "Duration",
            "config": {
              "duration": {
                "displayUnit": "Hours",
                "minMinutes": 0,
                "maxMinutes": 480
              }
            },
            "required": false
          }
        }
      }),
    )
    .await;
    let duration_field = gql_data(&duration_field, &["createDatabaseField"]);
    let duration_field_id = duration_field["id"].as_str().expect("duration field id");
    assert_eq!(duration_field["fieldType"], "Duration");
    assert_eq!(duration_field["config"]["duration"]["displayUnit"], "Hours");
    assert_eq!(duration_field["config"]["duration"]["minMinutes"], 0);
    assert_eq!(duration_field["config"]["duration"]["maxMinutes"], 480);

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDurationRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              fieldType
              value { kind duration { minutes } }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Implement Duration",
            "cells": [
              { "fieldId": duration_field_id, "value": { "duration": { "minutes": 90 } } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["fieldType"], "Duration");
    assert_eq!(row["cells"][0]["value"]["kind"], "Duration");
    assert_eq!(row["cells"][0]["value"]["duration"]["minutes"], 90);

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidDuration($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": duration_field_id,
            "value": { "duration": { "minutes": -1 } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("duration validation error code"),
      "MIX_DATABASE_DURATION_INVALID"
    );

    let listed = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query DurationRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                cells {
                  fieldId
                  value { kind duration { minutes } }
                }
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
    let rows = &gql_data(&listed, &["workspace"])["databaseRows"]["rows"];
    assert_eq!(rows[0]["cells"][0]["value"]["duration"]["minutes"], 90);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_graphql_status_field_roundtrips_semantics_and_import_export() {
  helpers::block_on_large_stack("database-status-field-graphql", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-status-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let kanban = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateKanbanDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields {
              id
              name
              fieldType
              config {
                kind
                select { options { id name } }
                status { defaultOptionId options { id name position colorRole group } }
              }
            }
            views { viewKind config { kind kanban { groupFieldId } } }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Kanban status contract",
            "initialViewKind": "Kanban"
          }
        }
      }),
    )
    .await;
    let kanban_record = gql_data(&kanban, &["createDatabase"]);
    let initial_status = kanban_record["fields"]
      .as_array()
      .expect("kanban fields")
      .iter()
      .find(|field| field["name"] == "Status")
      .expect("initial Kanban status field");
    assert_eq!(initial_status["fieldType"], "Status");
    assert!(initial_status["config"]["select"].is_null());
    assert_eq!(initial_status["config"]["status"]["defaultOptionId"], "status.todo");
    assert_eq!(initial_status["config"]["status"]["options"][0]["group"], "NotStarted");
    assert_eq!(
      kanban_record["views"][0]["config"]["kanban"]["groupFieldId"], initial_status["id"],
      "initial Kanban grouping must use the semantic Status field"
    );

    let database_id = kanban_record["database"]["id"].as_str().expect("database id");
    let status_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateStatusField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            name
            fieldType
            config {
              kind
              select { options { id name } }
              status { defaultOptionId options { id name position colorRole group } }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Workflow",
            "fieldType": "Status",
            "config": {
              "status": {
                "defaultOptionId": "todo",
                "options": [
                  {
                    "id": "todo",
                    "name": "Todo",
                    "position": 0,
                    "colorRole": "database.status.todo",
                    "group": "NotStarted"
                  },
                  {
                    "id": "doing",
                    "name": "Doing",
                    "position": 1,
                    "colorRole": "database.status.inProgress",
                    "group": "Active"
                  },
                  {
                    "id": "done",
                    "name": "Done",
                    "position": 2,
                    "colorRole": "database.status.done",
                    "group": "Complete"
                  }
                ]
              }
            },
            "required": false
          }
        }
      }),
    )
    .await;
    let status_field = gql_data(&status_field, &["createDatabaseField"]);
    let status_field_id = status_field["id"].as_str().expect("status field id");
    assert_eq!(status_field["fieldType"], "Status");
    assert_eq!(status_field["config"]["kind"], "Status");
    assert!(status_field["config"]["select"].is_null());
    assert_eq!(status_field["config"]["status"]["options"][1]["group"], "Active");

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateStatusRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              fieldType
              value { kind select status }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Implement status",
            "cells": [
              { "fieldId": status_field_id, "value": { "status": "doing" } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["fieldType"], "Status");
    assert_eq!(row["cells"][0]["value"]["kind"], "Status");
    assert_eq!(row["cells"][0]["value"]["status"], "doing");
    assert!(row["cells"][0]["value"]["select"].is_null());

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidStatus($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": status_field_id,
            "value": { "status": "missing-status-option" }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("status validation error code"),
      "MIX_DATABASE_CELL_VALUE_INVALID"
    );

    let csv_content = b"Task,Status\nAlpha,Todo\nBeta,Doing\nGamma,Done\n";
    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewStatusCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields {
              name
              fieldType
              config { kind status { defaultOptionId options { id name position colorRole group } } }
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Status CSV"
          }
        }
      }),
      "status.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(
      preview["errors"].as_array().expect("preview errors").len(),
      0,
      "status CSV preview errors: {preview:#}"
    );
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Status");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "Status");
    assert_eq!(
      preview["inferredFields"][1]["config"]["status"]["defaultOptionId"],
      "status.csv.todo"
    );
    assert_eq!(
      preview["inferredFields"][1]["config"]["status"]["options"][2]["group"],
      "Complete"
    );

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportStatusCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { id name fieldType config { kind status { defaultOptionId options { id name group } } } }
              rowCount
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Status CSV"
          }
        }
      }),
      "status.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    assert_eq!(imported["database"]["rowCount"], 3);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_status_field = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "Status")
      .expect("imported status field");
    let imported_status_field_id = imported_status_field["id"].as_str().expect("imported status field id");
    assert!(
      imported_status_field["config"]["status"]["options"]
        .as_array()
        .expect("imported status options")
        .iter()
        .any(|option| option["id"] == "status.csv.doing" && option["group"] == "Active"),
      "imported status options must preserve CSV-derived ids and groups: {imported_status_field:#}"
    );

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedStatusRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells { fieldId value { kind status select } }
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let beta = rows.iter().find(|row| row["row"]["title"] == "Beta").expect("Beta row");
    let beta_status = beta["cells"]
      .as_array()
      .expect("Beta cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_status_field_id)
      .expect("Beta status cell");
    assert_eq!(beta_status["value"]["kind"], "Status");
    assert_eq!(beta_status["value"]["status"], "status.csv.doing");
    assert!(beta_status["value"]["select"].is_null());

    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains("status.csv.done"),
      "CSV export must preserve Status option ids, not only labels: {csv_export:?}"
    );

    let json_export = workspace["databaseJsonExport"]["content"]
      .as_str()
      .expect("JSON export");
    assert_eq!(workspace["databaseJsonExport"]["contentType"], "application/json");
    let snapshot: Value = serde_json::from_str(json_export).expect("status JSON snapshot");
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| {
          field["fieldType"] == "status"
            && field["config"]["kind"] == "status"
            && field["config"]["options"][2]["group"] == "complete"
        }),
      "JSON snapshot must preserve Status field schema: {snapshot:#}"
    );
    assert!(
      snapshot["database"]["rows"]
        .as_array()
        .expect("snapshot rows")
        .iter()
        .flat_map(|row| row["cells"].as_array().into_iter().flatten())
        .any(|cell| {
          cell["fieldType"] == "status"
            && cell["value"]["kind"] == "domain"
            && cell["value"]["value"]["kind"] == "status"
            && cell["value"]["value"]["value"] == "status.csv.doing"
        }),
      "JSON snapshot must preserve Status option ids: {snapshot:#}"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportStatusJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { fields { name fieldType config { kind status { defaultOptionId options { id name group } } } } rowCount }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "status.database.json",
      json_export.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_eq!(
      imported_json["warnings"]
        .as_array()
        .expect("JSON import warnings")
        .len(),
      0
    );
    assert_eq!(imported_json["database"]["rowCount"], 3);
    assert!(
      imported_json["database"]["fields"]
        .as_array()
        .expect("JSON imported fields")
        .iter()
        .any(|field| {
          field["name"] == "Status"
            && field["fieldType"] == "Status"
            && field["config"]["status"]["options"][2]["group"] == "Complete"
        }),
      "JSON import must recreate Status fields: {imported_json:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_graphql_users_field_roundtrips_config_cells_and_membership_validation() {
  helpers::block_on_large_stack("database-users-field-graphql", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-users-owner").await;
    let (member_id, _) = helpers::seed_user(&pool, &auth_store, "database-users-member").await;
    let (outsider_id, _) = helpers::seed_user(&pool, &auth_store, "database-users-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace_id)
    .bind(member_id)
    .execute(&pool)
    .await
    .expect("insert accepted workspace member");

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Users contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let users_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateUsersField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config { kind users { minCount maxCount } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Assignees",
            "fieldType": "Users",
            "config": { "users": { "minCount": 1, "maxCount": 2 } },
            "required": false
          }
        }
      }),
    )
    .await;
    let users_field = gql_data(&users_field, &["createDatabaseField"]);
    let users_field_id = users_field["id"].as_str().expect("users field id");
    assert_eq!(users_field["fieldType"], "Users");
    assert_eq!(users_field["config"]["users"]["minCount"], 1);
    assert_eq!(users_field["config"]["users"]["maxCount"], 2);

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateUsersRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells { fieldId fieldType value { kind users user } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Assigned task",
            "cells": [
              { "fieldId": users_field_id, "value": { "users": [owner_id.to_string(), member_id.to_string()] } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["fieldType"], "Users");
    assert_eq!(row["cells"][0]["value"]["kind"], "Users");
    assert_eq!(
      row["cells"][0]["value"]["users"]
        .as_array()
        .expect("users value")
        .iter()
        .map(|value| value.as_str().expect("user id").to_string())
        .collect::<Vec<_>>(),
      vec![owner_id.to_string(), member_id.to_string()]
    );
    assert!(row["cells"][0]["value"]["user"].is_null());

    for (name, users) in [
      ("duplicate users", vec![owner_id, owner_id]),
      ("non-member user", vec![outsider_id]),
      ("empty users", Vec::new()),
    ] {
      let invalid = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation InvalidUsers($input: UpdateDatabaseCellValueInput!) {
            updateDatabaseCellValue(input: $input) { fieldId }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "rowId": row_id,
              "fieldId": users_field_id,
              "value": { "users": users.iter().map(Uuid::to_string).collect::<Vec<_>>() }
            }
          }
        }),
      )
      .await;
      assert_eq!(
        invalid["errors"][0]["extensions"]["code"]
          .as_str()
          .unwrap_or_else(|| panic!("{name} must return database validation code: {invalid:#}")),
        "MIX_DATABASE_CELL_VALUE_INVALID",
        "{name} must be rejected"
      );
    }

    helpers::cleanup_users(&pool, &[owner_id, member_id, outsider_id]).await;
  });
}

#[test]
fn database_percent_field_type_roundtrips_graphql_csv_and_json() {
  helpers::block_on_large_stack("database-percent-field-type", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-percent-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id title }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Percent Contract",
            "initialViewKind": "Table"
          }
        }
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
        "query": r#"
        mutation CreatePercentField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config { kind percent { minValue maxValue } number { format } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Progress",
            "fieldType": "Percent",
            "config": { "percent": { "minValue": 0, "maxValue": 100 } },
            "required": false
          }
        }
      }),
    )
    .await;
    let field = gql_data(&field, &["createDatabaseField"]);
    let percent_field_id = field["id"].as_str().expect("percent field id");
    assert_eq!(field["fieldType"], "Percent");
    assert_eq!(field["config"]["kind"], "Percent");
    assert_eq!(field["config"]["percent"]["minValue"], 0.0);
    assert_eq!(field["config"]["percent"]["maxValue"], 100.0);
    assert!(
      field["config"]["number"].is_null(),
      "Percent must not be represented as a Number format"
    );

    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePercentRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells { fieldId value { kind percent number } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Task A",
            "cells": [
              { "fieldId": percent_field_id, "value": { "percent": 42.5 } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["value"]["kind"], "Percent");
    assert_eq!(row["cells"][0]["value"]["percent"], 42.5);
    assert!(row["cells"][0]["value"]["number"].is_null());

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidPercent($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": percent_field_id,
            "value": { "percent": 101 }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_PERCENT_RANGE_INVALID"
    );

    let csv_content = b"Task,Progress\nAlpha,42%\nBeta,0.42\n";
    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewPercentCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields { name fieldType config { kind percent { minValue maxValue } } }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Percent CSV"
          }
        }
      }),
      "percent.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Percent");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "Percent");

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportPercentCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database { database { id title } fields { id name fieldType config { kind percent { minValue maxValue } } } rowCount }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Percent CSV"
          }
        }
      }),
      "percent.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_percent_field_id = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "Percent")
      .and_then(|field| field["id"].as_str())
      .expect("imported percent field id");

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedPercentRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows { row { title } cells { fieldId value { kind percent number } } }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let alpha = rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .expect("Alpha row");
    let alpha_percent = alpha["cells"]
      .as_array()
      .expect("Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_percent_field_id)
      .expect("Alpha percent cell");
    assert_eq!(alpha_percent["value"]["kind"], "Percent");
    assert_eq!(alpha_percent["value"]["percent"], 42.0);
    assert!(alpha_percent["value"]["number"].is_null());
    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains("42%"),
      "CSV export must preserve percent type inference by exporting percent units with %: {csv_export:?}"
    );

    let json_export = workspace["databaseJsonExport"]["content"]
      .as_str()
      .expect("JSON export");
    assert_eq!(workspace["databaseJsonExport"]["contentType"], "application/json");
    let snapshot: Value = serde_json::from_str(json_export).expect("percent JSON snapshot");
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| field["fieldType"] == "percent" && field["config"]["kind"] == "percent"),
      "JSON snapshot must preserve Percent field schema: {snapshot:#}"
    );
    assert!(
      snapshot["database"]["rows"]
        .as_array()
        .expect("snapshot rows")
        .iter()
        .flat_map(|row| row["cells"].as_array().into_iter().flatten())
        .any(|cell| {
          cell["fieldType"] == "percent"
            && cell["value"]["kind"] == "domain"
            && cell["value"]["value"]["kind"] == "percent"
            && cell["value"]["value"]["value"] == 42.0
        }),
      "JSON snapshot must preserve Percent cell values: {snapshot:#}"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportPercentJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { fields { name fieldType config { kind percent { minValue maxValue } } } rowCount }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "percent.database.json",
      json_export.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_eq!(
      imported_json["warnings"]
        .as_array()
        .expect("JSON import warnings")
        .len(),
      0
    );
    assert_eq!(imported_json["database"]["rowCount"], 2);
    assert!(
      imported_json["database"]["fields"]
        .as_array()
        .expect("JSON imported fields")
        .iter()
        .any(|field| field["name"] == "Progress" && field["fieldType"] == "Percent"),
      "JSON import must recreate Percent fields: {imported_json:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_currency_field_type_roundtrips_graphql_csv_and_json() {
  helpers::block_on_large_stack("database-currency-field-type", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-currency-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id title }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Currency Contract",
            "initialViewKind": "Table"
          }
        }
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
        "query": r#"
        mutation CreateCurrencyField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config {
              kind
              currency { defaultCurrency allowCurrencyOverride minValue maxValue }
              number { format }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Budget",
            "fieldType": "Currency",
            "config": {
              "currency": {
                "defaultCurrency": "EUR",
                "allowCurrencyOverride": false,
                "minValue": 0,
                "maxValue": 1000
              }
            },
            "required": false
          }
        }
      }),
    )
    .await;
    let field = gql_data(&field, &["createDatabaseField"]);
    let currency_field_id = field["id"].as_str().expect("currency field id");
    assert_eq!(field["fieldType"], "Currency");
    assert_eq!(field["config"]["kind"], "Currency");
    assert_eq!(field["config"]["currency"]["defaultCurrency"], "EUR");
    assert_eq!(field["config"]["currency"]["allowCurrencyOverride"], false);
    assert_eq!(field["config"]["currency"]["minValue"], 0.0);
    assert_eq!(field["config"]["currency"]["maxValue"], 1000.0);
    assert!(
      field["config"]["number"].is_null(),
      "Currency must not be represented as a Number format"
    );

    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateCurrencyRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              value {
                kind
                currency { amount currencyCode }
                number
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Task A",
            "cells": [
              {
                "fieldId": currency_field_id,
                "value": { "currency": { "amount": 42.5, "currencyCode": "EUR" } }
              }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["value"]["kind"], "Currency");
    assert_eq!(row["cells"][0]["value"]["currency"]["amount"], 42.5);
    assert_eq!(row["cells"][0]["value"]["currency"]["currencyCode"], "EUR");
    assert!(row["cells"][0]["value"]["number"].is_null());

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidCurrency($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": currency_field_id,
            "value": { "currency": { "amount": 43, "currencyCode": "USD" } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_CURRENCY_INVALID"
    );

    let csv_content = b"Task,Budget\nAlpha,42 EUR\nBeta,GBP 12.5\n";
    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewCurrencyCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields {
              name
              fieldType
              config { kind currency { defaultCurrency allowCurrencyOverride minValue maxValue } }
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Currency CSV"
          }
        }
      }),
      "currency.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Currency");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "Currency");
    assert_eq!(
      preview["inferredFields"][1]["config"]["currency"]["defaultCurrency"],
      "EUR"
    );

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportCurrencyCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { id name fieldType config { kind currency { defaultCurrency allowCurrencyOverride minValue maxValue } } }
              rowCount
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Currency CSV"
          }
        }
      }),
      "currency.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_currency_field_id = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "Currency")
      .and_then(|field| field["id"].as_str())
      .expect("imported currency field id");

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedCurrencyRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells { fieldId value { kind currency { amount currencyCode } number } }
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let alpha = rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .expect("Alpha row");
    let alpha_currency = alpha["cells"]
      .as_array()
      .expect("Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_currency_field_id)
      .expect("Alpha currency cell");
    assert_eq!(alpha_currency["value"]["kind"], "Currency");
    assert_eq!(alpha_currency["value"]["currency"]["amount"], 42.0);
    assert_eq!(alpha_currency["value"]["currency"]["currencyCode"], "EUR");
    assert!(alpha_currency["value"]["number"].is_null());

    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains("42 EUR"),
      "CSV export must preserve currency amount and code: {csv_export:?}"
    );
    assert!(
      csv_export.contains("12.5 GBP"),
      "CSV export must preserve mixed imported currency codes: {csv_export:?}"
    );

    let json_export = workspace["databaseJsonExport"]["content"]
      .as_str()
      .expect("JSON export");
    assert_eq!(workspace["databaseJsonExport"]["contentType"], "application/json");
    let snapshot: Value = serde_json::from_str(json_export).expect("currency JSON snapshot");
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| field["fieldType"] == "currency" && field["config"]["kind"] == "currency"),
      "JSON snapshot must preserve Currency field schema: {snapshot:#}"
    );
    assert!(
      snapshot["database"]["rows"]
        .as_array()
        .expect("snapshot rows")
        .iter()
        .flat_map(|row| row["cells"].as_array().into_iter().flatten())
        .any(|cell| {
          cell["fieldType"] == "currency"
            && cell["value"]["kind"] == "domain"
            && cell["value"]["value"]["kind"] == "currency"
            && cell["value"]["value"]["value"]["amount"] == 42.0
            && cell["value"]["value"]["value"]["currencyCode"] == "EUR"
        }),
      "JSON snapshot must preserve Currency cell values: {snapshot:#}"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportCurrencyJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { fields { name fieldType config { kind currency { defaultCurrency allowCurrencyOverride minValue maxValue } } } rowCount }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "currency.database.json",
      json_export.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_eq!(
      imported_json["warnings"]
        .as_array()
        .expect("JSON import warnings")
        .len(),
      0
    );
    assert_eq!(imported_json["database"]["rowCount"], 2);
    assert!(
      imported_json["database"]["fields"]
        .as_array()
        .expect("JSON imported fields")
        .iter()
        .any(|field| field["name"] == "Budget" && field["fieldType"] == "Currency"),
      "JSON import must recreate Currency fields: {imported_json:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_duration_field_type_roundtrips_graphql_csv_and_json() {
  helpers::block_on_large_stack("database-duration-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-duration-roundtrip-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let csv_content = b"Task,Effort\nAlpha,90 min\nBeta,2h\n";

    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewDurationCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields { name fieldType config { kind duration { displayUnit minMinutes maxMinutes } } }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Duration CSV"
          }
        }
      }),
      "duration.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Duration");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "Duration");
    assert_eq!(
      preview["inferredFields"][1]["config"]["duration"]["displayUnit"],
      "Minutes"
    );

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportDurationCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { id name fieldType config { kind duration { displayUnit minMinutes maxMinutes } } }
              rowCount
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Duration CSV"
          }
        }
      }),
      "duration.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_duration_field_id = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "Duration")
      .and_then(|field| field["id"].as_str())
      .expect("imported duration field id");

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedDurationRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells { fieldId value { kind duration { minutes } number } }
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let alpha = rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .expect("Alpha row");
    let alpha_duration = alpha["cells"]
      .as_array()
      .expect("Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_duration_field_id)
      .expect("Alpha duration cell");
    assert_eq!(alpha_duration["value"]["kind"], "Duration");
    assert_eq!(alpha_duration["value"]["duration"]["minutes"], 90);
    assert!(alpha_duration["value"]["number"].is_null());

    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains("90 min"),
      "CSV export must preserve canonical duration minutes: {csv_export:?}"
    );
    assert!(
      csv_export.contains("120 min"),
      "CSV export must normalize hour input to canonical minutes: {csv_export:?}"
    );

    let json_export = workspace["databaseJsonExport"]["content"]
      .as_str()
      .expect("JSON export");
    assert_eq!(workspace["databaseJsonExport"]["contentType"], "application/json");
    let snapshot: Value = serde_json::from_str(json_export).expect("duration JSON snapshot");
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| field["fieldType"] == "duration" && field["config"]["kind"] == "duration"),
      "JSON snapshot must preserve Duration field schema: {snapshot:#}"
    );
    assert!(
      snapshot["database"]["rows"]
        .as_array()
        .expect("snapshot rows")
        .iter()
        .flat_map(|row| row["cells"].as_array().into_iter().flatten())
        .any(|cell| {
          cell["fieldType"] == "duration"
            && cell["value"]["kind"] == "domain"
            && cell["value"]["value"]["kind"] == "duration"
            && cell["value"]["value"]["value"]["minutes"] == 90
        }),
      "JSON snapshot must preserve Duration cell values: {snapshot:#}"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportDurationJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { fields { name fieldType config { kind duration { displayUnit minMinutes maxMinutes } } } rowCount }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "duration.database.json",
      json_export.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_eq!(
      imported_json["warnings"]
        .as_array()
        .expect("JSON import warnings")
        .len(),
      0
    );
    assert_eq!(imported_json["database"]["rowCount"], 2);
    assert!(
      imported_json["database"]["fields"]
        .as_array()
        .expect("JSON imported fields")
        .iter()
        .any(|field| field["name"] == "Effort" && field["fieldType"] == "Duration"),
      "JSON import must recreate Duration fields: {imported_json:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_date_time_field_roundtrips_graphql_and_csv() {
  helpers::block_on_large_stack("database-date-time-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-date-time-roundtrip-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDateTimeDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "DateTime contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let date_time_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDateTimeField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config { kind dateTime { defaultTimeZone allowReminders } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Starts at",
            "fieldType": "DateTime",
            "config": {
              "dateTime": {
                "defaultTimeZone": "Europe/Berlin",
                "allowReminders": true
              }
            }
          }
        }
      }),
    )
    .await;
    let date_time_field = gql_data(&date_time_field, &["createDatabaseField"]);
    let date_time_field_id = date_time_field["id"].as_str().expect("DateTime field id");
    assert_eq!(date_time_field["fieldType"], "DateTime");
    assert_eq!(
      date_time_field["config"]["dateTime"]["defaultTimeZone"],
      "Europe/Berlin"
    );
    assert_eq!(date_time_field["config"]["dateTime"]["allowReminders"], true);

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDateTimeRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              fieldType
              value {
                kind
                dateTime { start end allDay timeZone }
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Kickoff",
            "cells": [
              {
                "fieldId": date_time_field_id,
                "value": {
                  "dateTime": {
                    "start": "2026-07-06T09:00:00Z",
                    "end": "2026-07-06T10:00:00Z",
                    "allDay": false,
                    "timeZone": "Europe/Berlin"
                  }
                }
              }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["fieldType"], "DateTime");
    assert_eq!(row["cells"][0]["value"]["kind"], "DateTime");
    assert_eq!(
      row["cells"][0]["value"]["dateTime"]["start"],
      "2026-07-06T09:00:00+00:00"
    );
    assert_eq!(row["cells"][0]["value"]["dateTime"]["timeZone"], "Europe/Berlin");
    assert!(
      row["cells"][0]["value"]["dateTime"].get("reminders").is_none(),
      "personal reminders must never be projected as shared Cell content"
    );

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidDateTime($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": date_time_field_id,
            "value": {
              "dateTime": {
                "start": "2026-07-06T10:00:00Z",
                "end": "2026-07-06T09:00:00Z",
                "allDay": false,
                "timeZone": "Europe/Berlin"
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("DateTime validation error code"),
      "MIX_DATABASE_DATE_TIME_INVALID"
    );

    let csv_content = b"Task,Due At\nAlpha,2026-07-07T08:30:00Z\nBeta,2026-07-08T11:45:00Z/2026-07-08T12:15:00Z\n";
    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewDateTimeCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields { name fieldType config { kind dateTime { defaultTimeZone allowReminders } } }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "DateTime CSV"
          }
        }
      }),
      "date-time.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(
      preview["errors"].as_array().expect("preview errors").len(),
      0,
      "DateTime CSV preview errors: {preview:#}"
    );
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "DateTime");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "DateTime");
    assert_eq!(
      preview["inferredFields"][1]["config"]["dateTime"]["defaultTimeZone"],
      "UTC"
    );

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportDateTimeCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { id name fieldType config { kind dateTime { defaultTimeZone allowReminders } } }
              rowCount
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "DateTime CSV"
          }
        }
      }),
      "date-time.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    assert_eq!(imported["database"]["rowCount"], 2);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_date_time_field = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "DateTime")
      .expect("imported DateTime field");
    let imported_date_time_field_id = imported_date_time_field["id"]
      .as_str()
      .expect("imported DateTime field id");

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedDateTimeRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells { fieldId value { kind dateTime { start end allDay timeZone } date { start } } }
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let beta = rows.iter().find(|row| row["row"]["title"] == "Beta").expect("Beta row");
    let beta_date_time = beta["cells"]
      .as_array()
      .expect("Beta cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_date_time_field_id)
      .expect("Beta DateTime cell");
    assert_eq!(beta_date_time["value"]["kind"], "DateTime");
    assert_eq!(
      beta_date_time["value"]["dateTime"]["start"],
      "2026-07-08T11:45:00+00:00"
    );
    assert_eq!(beta_date_time["value"]["dateTime"]["end"], "2026-07-08T12:15:00+00:00");
    assert!(beta_date_time["value"]["date"].is_null());

    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains("2026-07-08T11:45:00+00:00/2026-07-08T12:15:00+00:00"),
      "CSV export must preserve DateTime range instants: {csv_export:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_files_field_roundtrips_graphql_blob_references() {
  helpers::block_on_large_stack("database-files-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-files-roundtrip-owner").await;
    let (reader_id, reader_session) = helpers::seed_user(&pool, &auth_store, "database-files-roundtrip-reader").await;
    let (outsider_id, outsider_session) =
      helpers::seed_user(&pool, &auth_store, "database-files-roundtrip-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, reader_id).await;
    let blob_key = format!("database-files/{}.png", Uuid::new_v4());
    helpers::upload_blob(&app, owner_session, workspace_id, &blob_key, "image/png", &[7_u8; 512]).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFilesDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Files contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let files_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFilesField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config {
              kind
              files { allowedMimeCategories maxItemCount maxItemSize previewPolicy }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Attachments",
            "fieldType": "Files",
            "config": {
              "files": {
                "allowedMimeCategories": ["Image"],
                "maxItemCount": 2,
                "maxItemSize": 1024,
                "previewPolicy": "Auto"
              }
            }
          }
        }
      }),
    )
    .await;
    let files_field = gql_data(&files_field, &["createDatabaseField"]);
    let files_field_id = files_field["id"].as_str().expect("Files field id");
    assert_eq!(files_field["fieldType"], "Files");
    assert_eq!(files_field["config"]["files"]["allowedMimeCategories"][0], "Image");
    assert_eq!(files_field["config"]["files"]["previewPolicy"], "Auto");

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFilesRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              fieldType
              value {
                kind
                files { files { blobKey name mime size caption cover } }
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Asset row",
            "cells": [
              {
                "fieldId": files_field_id,
                "value": {
                  "files": {
                    "files": [
                      {
                        "blobKey": blob_key,
                        "name": "cover.png",
                        "mime": "image/png",
                        "size": 512,
                        "caption": "Cover",
                        "cover": true
                      }
                    ]
                  }
                }
              }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert_eq!(row["cells"][0]["fieldType"], "Files");
    assert_eq!(row["cells"][0]["value"]["kind"], "Files");
    assert_eq!(row["cells"][0]["value"]["files"]["files"][0]["blobKey"], blob_key);
    assert_eq!(row["cells"][0]["value"]["files"]["files"][0]["mime"], "image/png");
    assert_eq!(row["cells"][0]["value"]["files"]["files"][0]["cover"], true);

    for (session, expected_success) in [(reader_session, true), (outsider_session, false)] {
      let response = app
        .clone()
        .oneshot(
          Request::builder()
            .method("GET")
            .uri(format!("/api/workspaces/{workspace_id}/blobs/{blob_key}"))
            .header("cookie", format!("affine_session={session}"))
            .body(Body::empty())
            .expect("blob read request"),
        )
        .await
        .expect("blob read response");
      assert_eq!(
        response.status().is_success(),
        expected_success,
        "workspace BlobService ACL must match Database visibility"
      );
    }
    let outsider_database = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!) { workspace(id: $workspaceId) { database(databaseId: $databaseId) { database { id } } } }",
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    assert!(
      outsider_database.get("errors").is_some(),
      "non-member must not read the Database"
    );

    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidFiles($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": files_field_id,
            "value": {
              "files": {
                "files": [
                  {
                    "blobKey": blob_key,
                    "name": "cover.png",
                    "mime": "application/pdf",
                    "size": 512,
                    "caption": "Cover",
                    "cover": true
                  }
                ]
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("Files validation error code"),
      "MIX_DATABASE_FILES_INVALID"
    );

    let foreign_workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let foreign_blob_key = format!("database-files/{}.png", Uuid::new_v4());
    helpers::upload_blob(
      &app,
      owner_session,
      foreign_workspace_id,
      &foreign_blob_key,
      "image/png",
      &[9_u8; 64],
    )
    .await;
    let cross_workspace = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": files_field_id,
          "value": { "files": { "files": [{
            "blobKey": foreign_blob_key,
            "name": "foreign.png",
            "mime": "image/png",
            "size": 64,
            "cover": false
          }] } }
        } }
      }),
    )
    .await;
    assert_eq!(
      cross_workspace["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FILES_INVALID"
    );

    let deleted = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($workspaceId: String!, $key: String!) { deleteBlob(workspaceId: $workspaceId, key: $key) }",
        "variables": { "workspaceId": workspace_id.to_string(), "key": blob_key }
      }),
    )
    .await;
    assert_eq!(deleted["data"]["deleteBlob"], true);
    let deleted_reference = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": files_field_id,
          "value": { "files": { "files": [{
            "blobKey": blob_key,
            "name": "cover.png",
            "mime": "image/png",
            "size": 512,
            "cover": true
          }] } }
        } }
      }),
    )
    .await;
    assert_eq!(
      deleted_reference["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FILES_INVALID"
    );

    helpers::cleanup_users(&pool, &[owner_id, reader_id, outsider_id]).await;
  });
}

#[test]
fn database_unique_id_field_generates_readonly_transaction_safe_sequences() {
  helpers::block_on_large_stack("database-unique-id-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-unique-id-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateUniqueIdDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Unique ID contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let unique_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateUniqueIdField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) {
            id
            fieldType
            config { kind uniqueId { prefix startNumber padding } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Public ID",
            "fieldType": "UniqueId",
            "config": {
              "uniqueId": {
                "prefix": "TASK-",
                "startNumber": 7,
                "padding": 3
              }
            }
          }
        }
      }),
    )
    .await;
    let unique_field = gql_data(&unique_field, &["createDatabaseField"]);
    let unique_field_id = unique_field["id"].as_str().expect("UniqueId field id");
    assert_eq!(unique_field["fieldType"], "UniqueId");
    assert_eq!(unique_field["config"]["uniqueId"]["prefix"], "TASK-");
    assert_eq!(unique_field["config"]["uniqueId"]["startNumber"], 7);
    assert_eq!(unique_field["config"]["uniqueId"]["padding"], 3);

    let invalid_manual_cell = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidManualUniqueIdCell($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Manual value",
            "cells": [
              {
                "fieldId": unique_field_id,
                "value": { "text": "TASK-999" }
              }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_manual_cell["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("UniqueId manual write error code"),
      "MIX_DATABASE_CELL_VALUE_INVALID"
    );

    let create_futures = (0..10).map(|index| {
      let app = app.clone();
      let database_id = database_id.to_string();
      async move {
        helpers::gql(
          &app,
          owner_session,
          json!({
            "query": r#"
            mutation CreateGeneratedUniqueIdRow($input: CreateDatabaseRowInput!) {
              createDatabaseRow(input: $input) {
                row { id title }
                cells {
                  fieldId
                  fieldType
                  value { kind uniqueId { prefix sequence display } }
                }
              }
            }
          "#,
            "variables": {
              "input": {
                "databaseId": database_id,
                "title": format!("Generated row {index}")
              }
            }
          }),
        )
        .await
      }
    });
    let created_rows = join_all(create_futures).await;
    let mut sequences = Vec::new();
    let mut displays = BTreeSet::new();
    for response in &created_rows {
      let row = gql_data(response, &["createDatabaseRow"]);
      let generated_cell = row["cells"]
        .as_array()
        .expect("row cells")
        .iter()
        .find(|cell| cell["fieldId"] == unique_field_id)
        .expect("generated UniqueId cell");
      assert_eq!(generated_cell["fieldType"], "UniqueId");
      assert_eq!(generated_cell["value"]["kind"], "UniqueId");
      assert_eq!(generated_cell["value"]["uniqueId"]["prefix"], "TASK-");
      sequences.push(
        generated_cell["value"]["uniqueId"]["sequence"]
          .as_i64()
          .expect("generated sequence"),
      );
      displays.insert(
        generated_cell["value"]["uniqueId"]["display"]
          .as_str()
          .expect("generated display")
          .to_string(),
      );
    }
    sequences.sort_unstable();
    assert_eq!(sequences, (7..17).collect::<Vec<_>>());
    assert_eq!(
      displays.len(),
      10,
      "concurrent row creation must not duplicate generated UniqueId displays"
    );
    assert_eq!(
      displays,
      (7..17)
        .map(|sequence| format!("TASK-{sequence:03}"))
        .collect::<BTreeSet<_>>()
    );

    async fn filtered_unique_id_sequences(
      app: &axum::Router,
      session: Uuid,
      workspace_id: Uuid,
      database_id: &str,
      field_id: &str,
      filter_value: serde_json::Value,
      operator: &str,
    ) -> Vec<i64> {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
            query FilterUniqueIdRows(
              $workspaceId: ID!
              $databaseId: ID!
              $filter: [DatabaseFilterRuleInput!]!
            ) {
              workspace(id: $workspaceId) {
                databaseRows(databaseId: $databaseId, filter: $filter, first: 100) {
                  rows {
                    cells { fieldId value { uniqueId { sequence } } }
                  }
                }
              }
            }
          "#,
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id,
            "filter": [{
              "fieldId": field_id,
              "operator": operator,
              "value": filter_value,
            }],
          }
        }),
      )
      .await;
      assert!(response.get("errors").is_none(), "UniqueId filter failed: {response:#}");
      let mut sequences = gql_data(&response, &["workspace", "databaseRows", "rows"])
        .as_array()
        .expect("filtered rows")
        .iter()
        .map(|row| {
          row["cells"]
            .as_array()
            .expect("filtered row cells")
            .iter()
            .find(|cell| cell["fieldId"] == field_id)
            .and_then(|cell| cell["value"]["uniqueId"]["sequence"].as_i64())
            .expect("filtered UniqueId sequence")
        })
        .collect::<Vec<_>>();
      sequences.sort_unstable();
      sequences
    }

    assert_eq!(
      filtered_unique_id_sequences(
        &app,
        owner_session,
        workspace_id,
        database_id,
        unique_field_id,
        json!({ "number": 11 }),
        "Equals",
      )
      .await,
      vec![11],
      "Equals must compare the generated numeric sequence, not the display value"
    );
    assert_eq!(
      filtered_unique_id_sequences(
        &app,
        owner_session,
        workspace_id,
        database_id,
        unique_field_id,
        json!({ "numberRange": { "start": 9, "end": 12 } }),
        "Between",
      )
      .await,
      vec![9, 10, 11, 12],
      "Between must use the repository UniqueId scalar projection"
    );

    for invalid_value in [
      json!({ "text": "TASK-011" }),
      json!({ "text": created_rows[0]["data"]["createDatabaseRow"]["row"]["id"] }),
    ] {
      let response = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
            query RejectTextUniqueIdFilter(
              $workspaceId: ID!
              $databaseId: ID!
              $filter: [DatabaseFilterRuleInput!]!
            ) {
              workspace(id: $workspaceId) {
                databaseRows(databaseId: $databaseId, filter: $filter, first: 100) {
                  totalCount
                }
              }
            }
          "#,
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id,
            "filter": [{
              "fieldId": unique_field_id,
              "operator": "Equals",
              "value": invalid_value,
            }],
          }
        }),
      )
      .await;
      assert_eq!(
        response["errors"][0]["extensions"]["code"], "MIX_DATABASE_VIEW_CONFIG_INVALID",
        "UniqueId filters must reject display prefixes and internal row UUIDs: {response:#}"
      );
    }

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_unique_id_csv_mapping_rejects_imported_display_ids() {
  helpers::block_on_large_stack("database-unique-id-csv-reject", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-unique-id-csv-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let csv_content = b"Task,Public ID\nAlpha,TASK-001\n";
    let input = json!({
      "workspaceId": workspace_id.to_string(),
      "databaseTitle": "Unique ID import conflict",
      "firstRowIsHeader": true,
      "mapping": [
        { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
        { "sourceIndex": 1, "importColumn": true, "fieldName": "Public ID", "fieldType": "UniqueId", "isTitle": false }
      ]
    });

    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewUniqueIdCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            appliedMapping { fieldName fieldType importColumn }
            errors { code source field message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": input.clone()
        }
      }),
      "unique-id.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["appliedMapping"][1]["fieldType"], "UniqueId");
    let errors = preview["errors"].as_array().expect("preview errors");
    assert!(
      errors.iter().any(|error| {
        error["code"] == "MIX_DATABASE_CSV_INVALID"
          && error["field"] == "Public ID"
          && error["message"]
            .as_str()
            .is_some_and(|message| message.contains("cannot be imported"))
      }),
      "UniqueId mapping must be rejected until an explicit preserve/remap/reject import policy exists: {errors:#?}"
    );

    let import = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportUniqueIdCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) { createdRowCount }
        }
      "#,
        "variables": {
          "file": null,
          "input": input
        }
      }),
      "unique-id.csv",
      csv_content,
    )
    .await;
    assert_eq!(
      import["errors"][0]["extensions"]["code"]
        .as_str()
        .expect("UniqueId import conflict error code"),
      "MIX_DATABASE_CSV_INVALID"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_users_field_type_roundtrips_csv_email_resolution_and_json() {
  helpers::block_on_large_stack("database-users-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-users-roundtrip-owner").await;
    let (member_id, _) = helpers::seed_user(&pool, &auth_store, "database-users-roundtrip-member").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Collaborator', 'Accepted', now())",
    )
    .bind(workspace_id)
    .bind(member_id)
    .execute(&pool)
    .await
    .expect("insert accepted workspace member");
    let member_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id = $1")
      .bind(member_id)
      .fetch_one(&pool)
      .await
      .expect("member email");
    let csv_content = format!("Task,Assignees\nAlpha,{member_email}; {}\n", owner_id);

    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewUsersCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedColumns { fieldName fieldType }
            inferredFields { name fieldType config { kind users { minCount maxCount } } }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Users CSV"
          }
        }
      }),
      "users.csv",
      csv_content.as_bytes(),
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Users");
    assert_eq!(preview["inferredFields"][1]["config"]["kind"], "Users");

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportUsersCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { id name fieldType config { kind users { minCount maxCount } } }
              rowCount
            }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Users CSV"
          }
        }
      }),
      "users.csv",
      csv_content.as_bytes(),
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    let imported_database_id = imported["database"]["database"]["id"]
      .as_str()
      .expect("imported database id");
    let imported_users_field_id = imported["database"]["fields"]
      .as_array()
      .expect("imported fields")
      .iter()
      .find(|field| field["fieldType"] == "Users")
      .and_then(|field| field["id"].as_str())
      .expect("imported users field id");

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedUsersRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells { fieldId value { kind users user } }
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content }
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_database_id
        }
      }),
    )
    .await;
    let workspace = gql_data(&imported_rows, &["workspace"]);
    let rows = workspace["databaseRows"]["rows"].as_array().expect("imported rows");
    let alpha = rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .expect("Alpha row");
    let alpha_users = alpha["cells"]
      .as_array()
      .expect("Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_users_field_id)
      .expect("Alpha users cell");
    assert_eq!(alpha_users["value"]["kind"], "Users");
    assert_eq!(
      alpha_users["value"]["users"]
        .as_array()
        .expect("users cell")
        .iter()
        .map(|value| value.as_str().expect("user id").to_string())
        .collect::<Vec<_>>(),
      vec![member_id.to_string(), owner_id.to_string()]
    );
    assert!(alpha_users["value"]["user"].is_null());

    let csv_export = workspace["databaseCsvExport"]["content"].as_str().expect("CSV export");
    assert!(
      csv_export.contains(&format!("{}; {}", member_id, owner_id)),
      "CSV export must use stable UUID references for Users values: {csv_export:?}"
    );

    let json_export = workspace["databaseJsonExport"]["content"]
      .as_str()
      .expect("JSON export");
    assert_eq!(workspace["databaseJsonExport"]["contentType"], "application/json");
    let snapshot: Value = serde_json::from_str(json_export).expect("users JSON snapshot");
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| field["fieldType"] == "users" && field["config"]["kind"] == "users"),
      "JSON snapshot must preserve Users field schema: {snapshot:#}"
    );
    assert!(
      snapshot["database"]["rows"]
        .as_array()
        .expect("snapshot rows")
        .iter()
        .flat_map(|row| row["cells"].as_array().into_iter().flatten())
        .any(|cell| {
          cell["fieldType"] == "users"
            && cell["value"]["kind"] == "domain"
            && cell["value"]["value"]["kind"] == "users"
            && cell["value"]["value"]["value"]
              .as_array()
              .is_some_and(|ids| ids.len() == 2 && ids[0] == member_id.to_string() && ids[1] == owner_id.to_string())
        }),
      "JSON snapshot must preserve ordered Users cell values: {snapshot:#}"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportUsersJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { fields { name fieldType config { kind users { minCount maxCount } } } rowCount }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "users.database.json",
      json_export.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_eq!(
      imported_json["warnings"]
        .as_array()
        .expect("JSON import warnings")
        .len(),
      0
    );
    assert_eq!(imported_json["database"]["rowCount"], 1);
    assert!(
      imported_json["database"]["fields"]
        .as_array()
        .expect("JSON imported fields")
        .iter()
        .any(|field| field["name"] == "Assignees" && field["fieldType"] == "Users"),
      "JSON import must preserve Users field metadata: {imported_json:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id, member_id]).await;
  });
}
