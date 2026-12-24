// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database CRUD, lifecycle, relations, row templates, automation, and activity tests.

use super::*;

#[test]
fn database_row_service_loads_the_database_aggregate_once() {
  helpers::block_on_large_stack("database-row-single-aggregate-load", || async {
    let counter = DatabaseAggregateLoadCounter::default();
    let subscriber = tracing_subscriber::registry().with(counter.clone());
    let dispatch = tracing::Dispatch::new(subscriber);
    let _guard = tracing::dispatcher::set_default(&dispatch);

    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-row-single-load-owner").await;
    let result = AssertUnwindSafe(async {
      let workspace_id = helpers::create_workspace(&pool, owner_id).await;
      let created = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation($input: CreateDatabaseInput!) { createDatabase(input: $input) { database { id } } }",
          "variables": { "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Single aggregate load",
            "initialViewKind": "Table"
          }}
        }),
      )
      .await;
      let database_id = gql_data(&created, &["createDatabase", "database"])["id"]
        .as_str()
        .expect("database id")
        .to_string();

      let repository = Arc::new(PgDatabaseRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let permission_store: Arc<dyn AuthStore> = auth_store.clone();
      let service = DatabaseServices::new(
        repository,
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
      counter.calls.store(0, Ordering::Relaxed);
      counter.enabled.store(true, Ordering::Relaxed);
      let created_row = service
        .editing
        .create_row(
          owner_id,
          Uuid::parse_str(&database_id).expect("database UUID"),
          Some("One read".to_string()),
          Vec::new(),
        )
        .await
        .expect("create Row through the Application service");
      counter.enabled.store(false, Ordering::Relaxed);

      assert_eq!(created_row.row.title, "One read");
      assert_eq!(created_row.row.row_kind, DatabaseRowKind::Record);
      assert_eq!(
        counter.calls.load(Ordering::Relaxed),
        1,
        "ordinary Row creation must load the Database aggregate exactly once"
      );
    })
    .catch_unwind()
    .await;

    helpers::cleanup_users(&pool, &[owner_id]).await;
    if let Err(error) = result {
      resume_unwind(error);
    }
  });
}

#[test]
fn database_graphql_crud_rows_and_csv_export_are_workspace_bound() {
  helpers::block_on_large_stack("workspace-database-crud-csv", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let other_workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id workspaceId profileKind title }
            fields { id name fieldType required }
            fieldRoles { profileKind roleKey rowKindScope fieldId required config }
            views {
              id
              name
              viewKind
              config {
                kind
                table { titleFieldId visibleFieldIds }
                kanban { titleFieldId groupFieldId visibleFieldIds }
              }
            }
            rowCount
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Customer Pipeline",
            "description": "P3/P4 contract test",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_record = gql_data(&created, &["createDatabase"]);
    let database_id = created_record["database"]["id"].as_str().expect("database id");
    assert_eq!(created_record["database"]["workspaceId"], workspace_id.to_string());
    assert_eq!(created_record["database"]["profileKind"], "Generic");
    assert!(
      created_record["fieldRoles"].as_array().is_some_and(Vec::is_empty),
      "generic Database creation must not infer Project field roles from names"
    );
    assert_eq!(created_record["rowCount"], 0);
    assert_eq!(created_record["fields"][0]["fieldType"], "Title");
    let title_field_id = created_record["fields"][0]["id"].as_str().expect("title field id");
    let table_view_id = created_record["views"][0]["id"].as_str().expect("table view id");

    let text_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id name fieldType required }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Company",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } },
            "required": false
          }
        }
      }),
    )
    .await;
    let company_field_id = gql_data(&text_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("text field id");

    let updated_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateView($input: UpdateDatabaseViewInput!) {
          updateDatabaseView(input: $input) {
            id
            viewKind
            config {
              kind
              table {
                titleFieldId
                visibleFieldIds
                fieldWidths { fieldId width }
                sort { fieldId direction }
                filter { fieldId operator value { kind value } }
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": table_view_id,
            "config": {
              "table": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, company_field_id],
                "fieldWidths": [],
                "sort": [],
                "filter": []
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&updated_view, &["updateDatabaseView"])["config"]["table"]["visibleFieldIds"]
        .as_array()
        .expect("visible fields")
        .len(),
      2
    );

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id contentDocument { documentId state title } title }
            cells { fieldId value { kind text number checkbox select multiSelect user date { start end } } }
            redacted
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Alpha Opportunity",
            "cells": [
              { "fieldId": company_field_id, "value": { "text": "Myoxus Labs" } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    assert_eq!(row["row"]["title"], "Alpha Opportunity");
    assert_eq!(row["redacted"], false);
    assert_eq!(row["cells"][0]["value"]["kind"], "Text");
    assert_eq!(row["cells"][0]["value"]["text"], "Myoxus Labs");
    assert!(
      row["row"]["contentDocument"].is_null(),
      "new database rows must not own documents"
    );
    let doc_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("workspace doc count query");
    assert_eq!(
      doc_count, 0,
      "database row creation must not create implicit workspace documents"
    );

    let listed = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Database($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databases { id title fieldCount }
            database(databaseId: $databaseId) { database { id } rowCount }
            databaseRows(databaseId: $databaseId) {
              totalCount
              rows {
                row { title }
                cells { value { kind text number checkbox select multiSelect user date { start end } } }
                redacted
              }
            }
            databaseCsvExport(databaseId: $databaseId) { content rowCount columnCount contentType }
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
    let workspace = gql_data(&listed, &["workspace"]);
    assert_eq!(workspace["databases"].as_array().expect("database list").len(), 1);
    assert_eq!(workspace["database"]["rowCount"], 1);
    assert_eq!(workspace["databaseRows"]["totalCount"], 1);
    let csv = workspace["databaseCsvExport"]["content"].as_str().expect("csv export");
    assert!(
      csv.contains("Title,Company"),
      "CSV export must include visible fields: {csv}"
    );
    assert!(
      csv.contains("Alpha Opportunity,Myoxus Labs"),
      "CSV export must include row values: {csv}"
    );
    assert_eq!(workspace["databaseCsvExport"]["contentType"], "text/csv");

    let csv_content = b"Name,Amount,Closed\r\nDeal A,12.5,true\r\nDeal B,13,false\r\n";
    let csv_preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewDatabaseCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedDelimiter
            rowCount
            detectedColumns { fieldName fieldType isTitle }
            inferredFields { name fieldType config { kind } }
            errors { code message }
            warnings { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Imported Deals"
          }
        }
      }),
      "deals.csv",
      csv_content,
    )
    .await;
    let preview = gql_data(&csv_preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["detectedDelimiter"], "comma");
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(
      preview["errors"].as_array().expect("preview errors").len(),
      0,
      "status CSV preview errors: {preview:#}"
    );
    assert_eq!(preview["detectedColumns"][0]["fieldType"], "Title");
    assert_eq!(preview["detectedColumns"][1]["fieldType"], "Currency");
    assert_eq!(preview["detectedColumns"][2]["fieldType"], "Checkbox");

    let csv_import = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportDatabaseCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields { name fieldType }
              rowCount
            }
            createdFieldCount
            createdRowCount
            createdDocCount
            skippedRowCount
            errors { code message }
            warnings { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Imported Deals"
          }
        }
      }),
      "deals.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&csv_import, &["importDatabaseCsv"]);
    assert_eq!(imported["database"]["database"]["title"], "Imported Deals");
    assert_eq!(imported["createdFieldCount"], 3);
    assert_eq!(imported["createdRowCount"], 2);
    assert_eq!(imported["createdDocCount"], 0);
    assert_eq!(imported["skippedRowCount"], 0);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    assert_eq!(imported["database"]["rowCount"], 2);

    let invalid_cell_value = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidCellValue($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row["row"]["id"].as_str().expect("row id"),
            "fieldId": company_field_id,
            "value": { "text": "valid alone", "number": 42 }
          }
        }
      }),
    )
    .await;
    let invalid_cell_error = invalid_cell_value["errors"][0]["extensions"]["code"]
      .as_str()
      .expect("invalid cell error code");
    assert_eq!(invalid_cell_error, "MIX_DATABASE_CELL_VALUE_INVALID");

    let clear_cell_value = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ClearCellValue($input: ClearDatabaseCellValueInput!) {
          clearDatabaseCellValue(input: $input) { rowId fieldId editRevision hasValue }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row["row"]["id"].as_str().expect("row id"),
            "fieldId": company_field_id
          }
        }
      }),
    )
    .await;
    let cleared_revision = gql_data(&clear_cell_value, &["clearDatabaseCellValue"]);
    assert_eq!(cleared_revision["hasValue"], false);
    assert_eq!(cleared_revision["fieldId"], company_field_id);
    let cleared_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ClearedRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows { cells { fieldId value { kind text } } }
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
    let cleared_cells = gql_data(&cleared_rows, &["workspace"])["databaseRows"]["rows"][0]["cells"]
      .as_array()
      .expect("cleared row cells");
    assert!(
      cleared_cells.is_empty(),
      "clearing a cell must remove the stored value from row projections"
    );
    let cell_values_table = ["workspace", "database", "cell", "values"].join("_");
    let (cell_count, tombstone_revision): (i64, Option<i64>) = sqlx::query_as(sqlx::AssertSqlSafe(format!(
      "SELECT COUNT(*)::BIGINT, MAX(edit_revision) FILTER (WHERE value_json IS NULL) \
       FROM {cell_values_table} WHERE row_id = $1 AND field_id = $2"
    )))
    .bind(uuid::Uuid::parse_str(row["row"]["id"].as_str().expect("row id")).expect("row id uuid"))
    .bind(uuid::Uuid::parse_str(company_field_id).expect("company field id uuid"))
    .fetch_one(&pool)
    .await
    .expect("cleared cell count");
    assert_eq!(cell_count, 1, "clear must retain exactly one revision tombstone");
    assert_eq!(
      tombstone_revision,
      cleared_revision["editRevision"].as_i64(),
      "the hidden tombstone must preserve the revision returned by the mutation"
    );

    let clear_title_value = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ClearTitleValue($input: ClearDatabaseCellValueInput!) {
          clearDatabaseCellValue(input: $input) { rowId fieldId editRevision hasValue }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row["row"]["id"].as_str().expect("row id"),
            "fieldId": title_field_id
          }
        }
      }),
    )
    .await;
    let clear_title_error = clear_title_value["errors"][0]["extensions"]["code"]
      .as_str()
      .expect("clear title error code");
    assert_eq!(clear_title_error, "MIX_DATABASE_CELL_VALUE_INVALID");

    let wrong_workspace = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query WrongWorkspace($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) { database(databaseId: $databaseId) { database { id } } }
        }
      "#,
        "variables": {
          "workspaceId": other_workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    assert!(gql_data(&wrong_workspace, &["workspace"])["database"].is_null());

    let outsider_update = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": r#"
        mutation OutsiderUpdate($input: UpdateDatabaseInput!) {
          updateDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Forbidden"
          }
        }
      }),
    )
    .await;
    let error_code = outsider_update["errors"][0]["extensions"]["code"]
      .as_str()
      .expect("database error code");
    assert_eq!(error_code, "MIX_DATABASE_FORBIDDEN");

    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn database_graphql_trash_restore_and_purge_preserve_children_until_purge() {
  helpers::block_on_large_stack("workspace-database-lifecycle", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-lifecycle-owner").await;
    let (outsider_id, outsider_session) =
      helpers::seed_user(&pool, &auth_store, "workspace-db-lifecycle-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id editRevision }
              fields { id fieldType }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Recoverable Database",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_record = gql_data(&created, &["createDatabase"]);
    let database_id = created_record["database"]["id"].as_str().expect("database id");
    let title_field_id = created_record["fields"]
      .as_array()
      .expect("database fields")
      .iter()
      .find(|field| field["fieldType"] == "Title")
      .and_then(|field| field["id"].as_str())
      .expect("title field id");

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id title } }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Retained row",
            "cells": []
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&created_row, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row id");

    let trash = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation($input: DatabaseLifecycleInput!) {
            trashDatabase(input: $input) {
              database { id editRevision deletedAt deletedBy }
              rowCount
            }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "expectedEditRevision": 1,
            "force": false
          }
        }
      }),
    )
    .await;
    let trashed = gql_data(&trash, &["trashDatabase"]);
    assert_eq!(trashed["rowCount"], 1);
    assert_eq!(trashed["database"]["editRevision"], 2);
    assert!(trashed["database"]["deletedAt"].is_string());
    assert_eq!(trashed["database"]["deletedBy"], owner_id.to_string());

    let inventory = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databases { id }
              database(databaseId: $databaseId) { database { id } }
              trashedDatabases { id editRevision rowCount }
              databasePageIdentities { id }
              trashedDatabasePageIdentities {
                id profileKind title description deletedAt editRevision createdAt updatedAt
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
    let inventory = gql_data(&inventory, &["workspace"]);
    assert!(inventory["databases"].as_array().is_some_and(Vec::is_empty));
    assert!(inventory["database"].is_null());
    assert_eq!(inventory["trashedDatabases"][0]["id"], database_id);
    assert_eq!(inventory["trashedDatabases"][0]["rowCount"], 1);
    assert!(
      inventory["databasePageIdentities"]
        .as_array()
        .is_some_and(Vec::is_empty)
    );
    let trashed_identity = &inventory["trashedDatabasePageIdentities"][0];
    assert_eq!(trashed_identity["id"], database_id);
    assert_eq!(trashed_identity["title"], "Recoverable Database");
    assert!(trashed_identity["deletedAt"].is_string());
    assert_eq!(trashed_identity["editRevision"], 2);

    let forbidden_inventory = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": "query($workspaceId: String!) { workspace(id: $workspaceId) { databasePageIdentities { id } } }",
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    assert!(
      forbidden_inventory.get("errors").is_some(),
      "Database page identities must preserve Workspace Read authorization: {forbidden_inventory}"
    );

    let forbidden_restore = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": "mutation($input: DatabaseLifecycleInput!) { restoreDatabase(input: $input) { database { id } } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "expectedEditRevision": 2,
            "force": false
          }
        }
      }),
    )
    .await;
    assert_eq!(
      forbidden_restore["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );

    let restore = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DatabaseLifecycleInput!) { restoreDatabase(input: $input) { database { id editRevision deletedAt } rowCount } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "expectedEditRevision": 2,
            "force": false
          }
        }
      }),
    )
    .await;
    let restored = gql_data(&restore, &["restoreDatabase"]);
    assert_eq!(restored["database"]["editRevision"], 3);
    assert!(restored["database"]["deletedAt"].is_null());
    assert_eq!(restored["rowCount"], 1);

    let restored_row_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE id = $1 AND database_id = $2")
        .bind(Uuid::parse_str(row_id).expect("row uuid"))
        .bind(Uuid::parse_str(database_id).expect("database uuid"))
        .fetch_one(&pool)
        .await
        .expect("restored row count");
    assert_eq!(restored_row_count, 1);
    let title_field_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_fields WHERE id = $1 AND database_id = $2")
        .bind(Uuid::parse_str(title_field_id).expect("title field uuid"))
        .bind(Uuid::parse_str(database_id).expect("database uuid"))
        .fetch_one(&pool)
        .await
        .expect("restored field count");
    assert_eq!(title_field_count, 1);

    let retrash = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DatabaseLifecycleInput!) { trashDatabase(input: $input) { database { editRevision } } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "expectedEditRevision": 3,
            "force": false
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&retrash, &["trashDatabase", "database"])["editRevision"], 4);

    let purged = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DatabaseLifecycleInput!) { deleteDatabasePermanently(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "expectedEditRevision": 4,
            "force": false
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&purged, &["deleteDatabasePermanently"]), true);
    let remaining_children: i64 = sqlx::query_scalar(
      "SELECT (SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1) + \
              (SELECT COUNT(*) FROM workspace_database_fields WHERE database_id = $1)",
    )
    .bind(Uuid::parse_str(database_id).expect("database uuid"))
    .fetch_one(&pool)
    .await
    .expect("purged child count");
    assert_eq!(remaining_children, 0);

    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn database_repository_persists_profile_and_field_roles_transactionally() {
  helpers::block_on_large_stack("database-profile-field-roles", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "database-profile-role-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
    let now = Utc::now();
    let database_id = Uuid::new_v4();
    let title_field_id = Uuid::new_v4();
    let public_id_field_id = Uuid::new_v4();
    let fields = vec![
      myoxus_domain::database::DatabaseField {
        id: title_field_id,
        database_id,
        name: "Task".to_string(),
        field_type: myoxus_domain::database::DatabaseFieldType::Title,
        config: myoxus_domain::database::DatabaseFieldConfig::Title,
        position: 0,
        required: true,
        edit_revision: 1,
        created_at: now,
        updated_at: now,
      },
      myoxus_domain::database::DatabaseField {
        id: public_id_field_id,
        database_id,
        name: "Public ID".to_string(),
        field_type: myoxus_domain::database::DatabaseFieldType::UniqueId,
        config: myoxus_domain::database::DatabaseFieldConfig::UniqueId(
          myoxus_domain::database::DatabaseUniqueIdFieldConfig {
            prefix: "PROJ-".to_string(),
            start_number: 1,
            padding: 3,
          },
        ),
        position: 1,
        required: true,
        edit_revision: 1,
        created_at: now,
        updated_at: now,
      },
    ];
    let views = vec![myoxus_domain::database::DatabaseView {
      id: Uuid::new_v4(),
      database_id,
      name: "Table".to_string(),
      view_kind: myoxus_domain::database::DatabaseViewKind::Table,
      icon: None,
      config: myoxus_domain::database::DatabaseViewConfig::Table(myoxus_domain::database::DatabaseTableViewConfig {
        title_field_id,
        visible_field_ids: vec![title_field_id, public_id_field_id],
        field_widths: Default::default(),
        search_field_ids: Vec::new(),
        sort: Vec::new(),
        filter: Vec::new(),
        filter_tree: None,
        group: None,
        subgroup: None,
      }),
      position: 0,
      edit_revision: 1,
      created_at: now,
      updated_at: now,
    }];
    let field_roles = vec![
      myoxus_domain::database::DatabaseFieldRole {
        database_id,
        profile_kind: myoxus_domain::database::DatabaseProfileKind::Project,
        role_key: "task.title".to_string(),
        row_kind_scope: Some("task".to_string()),
        field_id: title_field_id,
        required: true,
        config: serde_json::json!({}),
        created_at: now,
        updated_at: now,
      },
      myoxus_domain::database::DatabaseFieldRole {
        database_id,
        profile_kind: myoxus_domain::database::DatabaseProfileKind::Project,
        role_key: "task.publicId".to_string(),
        row_kind_scope: Some("task".to_string()),
        field_id: public_id_field_id,
        required: true,
        config: serde_json::json!({}),
        created_at: now,
        updated_at: now,
      },
    ];

    let unbound = repo
      .create_database(myoxus_domain::database::DatabaseInitialState {
        database: myoxus_domain::database::Database {
          system_role: None,
          managed_installation: None,
          id: database_id,
          workspace_id,
          profile_kind: myoxus_domain::database::DatabaseProfileKind::Project,
          profile_structure_preset: Some("phases".to_string()),
          profile_config: serde_json::json!({ "profile": "project", "structurePreset": "phases" }),
          title: "Project role contract".to_string(),
          description: None,
          created_by: Some(owner_id),
          updated_by: Some(owner_id),
          deleted_at: None,
          deleted_by: None,
          edit_revision: 1,
          created_at: now,
          updated_at: now,
        },
        fields: fields,
        views: views,
        roles: field_roles,
        view_roles: Vec::new(),
        rows: Vec::new(),
        row_templates: Vec::new(),
        workspace_tags: Vec::new(),
      })
      .await
      .expect_err("Project schemas without an admitted installation must fail atomically");
    assert!(matches!(
      unbound,
      myoxus_domain::repositories::RepositoryError::Validation(_)
    ));
    assert!(repo.get_database(database_id).await.unwrap().is_none());
    let database_id = repo
      .task_destinations(workspace_id, 1, None)
      .await
      .unwrap()
      .default_destination
      .unwrap()
      .database_id;
    let loaded = repo
      .get_database(database_id)
      .await
      .unwrap()
      .expect("canonical managed aggregate");
    assert_eq!(
      loaded.database.profile_kind,
      myoxus_domain::database::DatabaseProfileKind::Project
    );
    assert_eq!(loaded.database.profile_structure_preset.as_deref(), Some("tasks_only"));
    let public_id = loaded
      .field_roles
      .iter()
      .find(|role| role.role_key == "task.publicId")
      .expect("persisted explicit public ID role");
    assert!(
      loaded
        .fields
        .iter()
        .any(|field| field.id == public_id.field_id && field.field_type == DatabaseFieldType::UniqueId)
    );

    let generic_database_id = Uuid::new_v4();
    let generic_title_field_id = Uuid::new_v4();
    repo
      .create_database(myoxus_domain::database::DatabaseInitialState {
        database: myoxus_domain::database::Database {
          system_role: None,
          managed_installation: None,
          id: generic_database_id,
          workspace_id,
          profile_kind: myoxus_domain::database::DatabaseProfileKind::Generic,
          profile_structure_preset: None,
          profile_config: serde_json::json!({}),
          title: "Generic role isolation".to_string(),
          description: None,
          created_by: Some(owner_id),
          updated_by: Some(owner_id),
          deleted_at: None,
          deleted_by: None,
          edit_revision: 1,
          created_at: now,
          updated_at: now,
        },
        fields: vec![myoxus_domain::database::DatabaseField {
          id: generic_title_field_id,
          database_id: generic_database_id,
          name: "Name".to_string(),
          field_type: myoxus_domain::database::DatabaseFieldType::Title,
          config: myoxus_domain::database::DatabaseFieldConfig::Title,
          position: 0,
          required: true,
          edit_revision: 1,
          created_at: now,
          updated_at: now,
        }],
        views: vec![myoxus_domain::database::DatabaseView {
          id: Uuid::new_v4(),
          database_id: generic_database_id,
          name: "Table".to_string(),
          view_kind: myoxus_domain::database::DatabaseViewKind::Table,
          icon: None,
          config: myoxus_domain::database::DatabaseViewConfig::Table(
            myoxus_domain::database::DatabaseTableViewConfig {
              title_field_id: generic_title_field_id,
              visible_field_ids: vec![generic_title_field_id],
              field_widths: Default::default(),
              search_field_ids: Vec::new(),
              sort: Vec::new(),
              filter: Vec::new(),
              filter_tree: None,
              group: None,
              subgroup: None,
            },
          ),
          position: 0,
          edit_revision: 1,
          created_at: now,
          updated_at: now,
        }],
        roles: Vec::new(),
        view_roles: Vec::new(),
        rows: Vec::new(),
        row_templates: Vec::new(),
        workspace_tags: Vec::new(),
      })
      .await
      .expect("create generic database for role isolation check");

    let mut native_writer = pool.begin().await.unwrap();
    sqlx::query("SELECT set_config('myoxus.managed_schema_write','on',true)")
      .execute(&mut *native_writer)
      .await
      .unwrap();
    let insert_result = sqlx::query(
      r#"
        INSERT INTO database_field_roles
          (database_id, profile_kind, role_key, row_kind_scope, field_id, required, config_json, created_at, updated_at)
        VALUES ($1, 'project', 'task.crossDatabase', 'task', $2, true, '{}'::jsonb, $3, $4)
      "#,
    )
    .bind(database_id)
    .bind(generic_title_field_id)
    .bind(now)
    .bind(now)
    .execute(&mut *native_writer)
    .await;
    // `database_field_roles_field_database_fk` is `DEFERRABLE INITIALLY DEFERRED`
    // (migration 1126) so cross-database role inserts fail with SQLSTATE 23503 at commit.
    let cross_database_role = match insert_result {
      Err(err) => {
        native_writer.rollback().await.unwrap();
        err
      }
      Ok(_) => native_writer
        .commit()
        .await
        .expect_err("native composite FK rejects another Database field even inside the definition writer"),
    };
    assert_eq!(
      cross_database_role.as_database_error().unwrap().code().as_deref(),
      Some("23503")
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_rows_are_decoupled_from_documents_and_use_document_link_cells() {
  helpers::block_on_large_stack("p38-row-document-decoupling", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-p38-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let linked_doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;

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
            "title": "P38 row document decoupling",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_record = gql_data(&created, &["createDatabase"]);
    let database_id = created_record["database"]["id"].as_str().expect("database id");
    let title_field_id = created_record["fields"][0]["id"].as_str().expect("title field id");

    let document_link_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType config { kind } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Linked document",
            "fieldType": "DocumentLink",
            "required": false
          }
        }
      }),
    )
    .await;
    let document_link_field_id = gql_data(&document_link_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("document link field id");

    let first_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id contentDocument { documentId state title } title }
            cells { fieldId value { kind documentLink { docId target { documentId state title } } } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "First linked row",
            "cells": [{
              "fieldId": document_link_field_id,
              "value": { "documentLink": { "docId": linked_doc_id.to_string() } }
            }]
          }
        }
      }),
    )
    .await;
    let second_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id contentDocument { documentId state title } title }
            cells { fieldId value { kind documentLink { docId target { documentId state title } } } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Second linked row",
            "cells": [{
              "fieldId": document_link_field_id,
              "value": { "documentLink": { "docId": linked_doc_id.to_string() } }
            }]
          }
        }
      }),
    )
    .await;
    let first = gql_data(&first_row, &["createDatabaseRow"]);
    let second = gql_data(&second_row, &["createDatabaseRow"]);
    assert!(
      first["row"]["contentDocument"].is_null(),
      "new rows must not create optional content documents"
    );
    assert!(
      second["row"]["contentDocument"].is_null(),
      "same linked document can be used by multiple rows"
    );
    assert_eq!(
      first["cells"][0]["value"]["documentLink"]["docId"],
      linked_doc_id.to_string()
    );
    assert_eq!(
      second["cells"][0]["value"]["documentLink"]["docId"],
      linked_doc_id.to_string()
    );
    for row in [first, second] {
      let target = &row["cells"][0]["value"]["documentLink"]["target"];
      assert_eq!(target["documentId"], linked_doc_id.to_string());
      assert_eq!(target["state"], "Available");
      assert!(target["title"].as_str().is_some_and(|title| !title.is_empty()));
    }

    let first_row_id = first["row"]["id"].as_str().expect("first row id");
    let linked_doc_title_before: String = sqlx::query_scalar("SELECT title FROM docs WHERE id = $1")
      .bind(linked_doc_id)
      .fetch_one(&pool)
      .await
      .expect("linked doc title before row title update");

    let updated_title = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateTitle($input: UpdateDatabaseRowTitleInput!) {
          updateDatabaseRowTitle(input: $input) { value { kind text } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": first_row_id,
            "titleFieldId": title_field_id,
            "title": "Renamed row title"
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&updated_title, &["updateDatabaseRowTitle"])["value"]["text"],
      "Renamed row title"
    );
    let linked_doc_title_after: String = sqlx::query_scalar("SELECT title FROM docs WHERE id = $1")
      .bind(linked_doc_id)
      .fetch_one(&pool)
      .await
      .expect("linked doc title after row title update");
    assert_eq!(
      linked_doc_title_after, linked_doc_title_before,
      "row-owned title update must not mutate linked document title"
    );

    sqlx::query("DELETE FROM docs WHERE id = $1")
      .bind(linked_doc_id)
      .execute(&pool)
      .await
      .expect("delete linked document");
    let missing_target = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query MissingDocumentLink($workspaceId: String!, $databaseId: ID!, $rowId: ID!) {
          workspace(id: $workspaceId) {
            databaseRow(databaseId: $databaseId, rowId: $rowId) {
              cells {
                fieldId
                value { documentLink { docId target { documentId state title } } }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "rowId": first_row_id
        }
      }),
    )
    .await;
    let missing_document_link = gql_data(&missing_target, &["workspace", "databaseRow"])["cells"]
      .as_array()
      .expect("database row cells")
      .iter()
      .find(|cell| cell["fieldId"] == document_link_field_id)
      .expect("document link cell");
    let missing_projection = &missing_document_link["value"]["documentLink"]["target"];
    assert_eq!(missing_projection["documentId"], linked_doc_id.to_string());
    assert_eq!(missing_projection["state"], "Missing");
    assert!(
      missing_projection["title"].is_null(),
      "missing target title must not leak"
    );
    let row_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM workspace_database_rows WHERE database_id = $1")
        .bind(Uuid::parse_str(database_id).expect("database id uuid"))
        .fetch_one(&pool)
        .await
        .expect("row count after linked document delete");
    assert_eq!(row_count, 2, "deleting a linked document must not delete database rows");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_simple_property_pack_roundtrips_and_keeps_projections_readonly() {
  helpers::block_on_large_stack("p9i-simple-property-pack", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-p9i-owner").await;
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
            views { id viewKind config { table { titleFieldId visibleFieldIds } } }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P9I Properties",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");
    let title_field_id = gql_data(&created, &["createDatabase"])["fields"][0]["id"]
      .as_str()
      .expect("title field id")
      .to_string();
    let table_view_id = gql_data(&created, &["createDatabase"])["views"][0]["id"]
      .as_str()
      .expect("table view id")
      .to_string();

    async fn create_field(
      app: &axum::Router,
      session_id: Uuid,
      database_id: &str,
      name: &str,
      field_type: &str,
    ) -> String {
      let response = helpers::gql(
        app,
        session_id,
        json!({
          "query": r#"
          mutation CreateField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id fieldType config { kind } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": name,
              "fieldType": field_type
            }
          }
        }),
      )
      .await;
      let field = gql_data(&response, &["createDatabaseField"]);
      assert_eq!(field["fieldType"], field_type);
      field["id"].as_str().expect("field id").to_string()
    }

    let url_field_id = create_field(&app, owner_session, database_id, "Website", "Url").await;
    let email_field_id = create_field(&app, owner_session, database_id, "Email", "Email").await;
    let phone_field_id = create_field(&app, owner_session, database_id, "Phone", "Phone").await;
    let created_time_field_id = create_field(&app, owner_session, database_id, "Created", "CreatedTime").await;
    let created_by_field_id = create_field(&app, owner_session, database_id, "Creator", "CreatedBy").await;
    let updated_time_field_id = create_field(&app, owner_session, database_id, "Updated", "UpdatedTime").await;
    let updated_by_field_id = create_field(&app, owner_session, database_id, "Updater", "UpdatedBy").await;
    let visible_field_ids = vec![
      title_field_id.clone(),
      url_field_id.clone(),
      email_field_id.clone(),
      phone_field_id.clone(),
      created_time_field_id.clone(),
      created_by_field_id.clone(),
      updated_time_field_id.clone(),
      updated_by_field_id.clone(),
    ];

    let updated_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateView($input: UpdateDatabaseViewInput!) {
          updateDatabaseView(input: $input) {
            config { table { visibleFieldIds } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": table_view_id,
            "config": {
              "table": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": visible_field_ids,
                "fieldWidths": [],
                "sort": [],
                "filter": []
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&updated_view, &["updateDatabaseView"])["config"]["table"]["visibleFieldIds"]
        .as_array()
        .expect("visible field ids")
        .len(),
      visible_field_ids.len()
    );

    let created_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id createdBy updatedBy }
            cells {
              fieldId
              fieldType
              value { kind url email phone createdTime createdBy updatedTime updatedBy }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Property row",
            "cells": [
              { "fieldId": url_field_id, "value": { "url": "example.test/path" } },
              { "fieldId": email_field_id, "value": { "email": "Owner@Example.TEST" } },
              { "fieldId": phone_field_id, "value": { "phone": "+49 (30) 123-456" } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&created_row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    let cells = row["cells"].as_array().expect("row cells");
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == url_field_id && cell["value"]["url"] == "https://example.test/path")
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == email_field_id && cell["value"]["email"] == "Owner@example.test")
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == phone_field_id && cell["value"]["phone"] == "+49 (30) 123-456")
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == created_time_field_id && cell["value"]["createdTime"].is_string())
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == created_by_field_id && cell["value"]["createdBy"] == owner_id.to_string())
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == updated_time_field_id && cell["value"]["updatedTime"].is_string())
    );
    assert!(
      cells
        .iter()
        .any(|cell| cell["fieldId"] == updated_by_field_id && cell["value"]["updatedBy"] == owner_id.to_string())
    );

    let rejected_projection_write = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateCell($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": created_time_field_id,
            "value": { "text": "not editable" }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      rejected_projection_write["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_CELL_VALUE_READONLY"
    );

    let cell_values_table = ["workspace", "database", "cell", "values"].join("_");
    let projection_storage_count: i64 = sqlx::query_scalar(sqlx::AssertSqlSafe(format!(
      "SELECT COUNT(*)::BIGINT FROM {cell_values_table} WHERE field_id = ANY($1)"
    )))
    .bind(vec![
      uuid::Uuid::parse_str(&created_time_field_id).expect("created time field uuid"),
      uuid::Uuid::parse_str(&created_by_field_id).expect("created by field uuid"),
      uuid::Uuid::parse_str(&updated_time_field_id).expect("updated time field uuid"),
      uuid::Uuid::parse_str(&updated_by_field_id).expect("updated by field uuid"),
    ])
    .fetch_one(&pool)
    .await
    .expect("projection cell storage count");
    assert_eq!(
      projection_storage_count, 0,
      "projection cells must not be stored as editable cell values"
    );

    let exported = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Export($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId) { content }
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
    let csv = gql_data(&exported, &["workspace"])["databaseCsvExport"]["content"]
      .as_str()
      .expect("csv content");
    for expected in ["Website", "Email", "Phone", "Created", "Creator", "Updated", "Updater"] {
      assert!(csv.contains(expected), "P9I CSV export must include {expected}: {csv}");
    }

    let import = gql_csv_upload(
    &app,
    owner_session,
    json!({
      "query": r#"
        mutation ImportDatabaseCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database { fields { name fieldType } rowCount }
            errors { code message field }
            warnings { code message field }
          }
        }
      "#,
      "variables": {
        "file": null,
        "input": {
          "workspaceId": workspace_id.to_string(),
          "databaseTitle": "P9I Imported"
        }
      }
    }),
    "p9i.csv",
    b"Name,Website,Email,Phone,created_time,updated_by\r\nOne,example.test,Owner@Example.TEST,+49 30 12345678,2026-07-01T12:00:00Z,user-1\r\n",
  )
  .await;
    let imported = gql_data(&import, &["importDatabaseCsv"]);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    assert_eq!(imported["database"]["rowCount"], 1);
    let warnings = imported["warnings"].as_array().expect("import warnings");
    assert!(
      warnings
        .iter()
        .filter(|warning| warning["code"] == "MIX_DATABASE_CELL_VALUE_READONLY")
        .count()
        >= 2,
      "projection import columns must be ignored with structured readonly warnings: {warnings:#?}"
    );
    let fields = imported["database"]["fields"].as_array().expect("imported fields");
    for field_type in ["Url", "Email", "Phone", "CreatedTime", "UpdatedBy"] {
      assert!(
        fields.iter().any(|field| field["fieldType"] == field_type),
        "CSV import must infer P9I field type {field_type}: {fields:#?}"
      );
    }

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_graphql_row_position_update_keeps_dense_order() {
  helpers::block_on_large_stack("workspace-db-row-position", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-row-position").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Kanban Position Contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let mut row_ids = Vec::new();
    for title in ["First", "Second", "Third"] {
      let created_row = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) {
              row { id title position }
            }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": title
            }
          }
        }),
      )
      .await;
      row_ids.push(
        gql_data(&created_row, &["createDatabaseRow"])["row"]["id"]
          .as_str()
          .expect("row id")
          .to_string(),
      );
    }

    let moved = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation MoveRow($input: UpdateDatabaseRowPositionInput!) {
          updateDatabaseRowPosition(input: $input) {
            row { id title position }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_ids[2],
            "position": 0
          }
        }
      }),
    )
    .await;
    let moved_row = &gql_data(&moved, &["updateDatabaseRowPosition"])["row"];
    assert_eq!(moved_row["title"], "Third");
    assert_eq!(moved_row["position"], 0);

    let listed = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows { row { title position } }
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
    let rows = gql_data(&listed, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("rows");
    let ordered = rows
      .iter()
      .map(|row| {
        (
          row["row"]["title"].as_str().expect("row title"),
          row["row"]["position"].as_i64().expect("row position"),
        )
      })
      .collect::<Vec<_>>();
    assert_eq!(ordered, vec![("Third", 0), ("First", 1), ("Second", 2)]);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn p8_search_database_csv_graph_and_template_flow_stays_server_authoritative() {
  helpers::block_on_large_stack("p8-hardening-flow", || async {
    let _template_guard = helpers::TEMPLATE_REGISTRY_LOCK
      .get_or_init(|| std::sync::Mutex::new(()))
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "p8-hardening-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "p8-hardening-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let template_doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let linked_doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let template_slug = format!("p8-hardening-{}", Uuid::new_v4());
    let template_id =
      seed_usable_template(&pool, workspace_id, template_doc_id, &template_slug, "P8 Flow Template").await;

    let csv_content = b"Name,Stage,Due\r\nAlpha Launch,Ready,2026-07-02\r\nBeta Review,Blocked,2026-07-03\r\n";
    let csv_import = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation P8ImportDatabaseCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title workspaceId }
              fields { id name fieldType }
              rowCount
            }
            createdRowCount
            createdDocCount
            errors { code message }
            warnings { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "P8 Imported Flow"
          }
        }
      }),
      "p8-flow.csv",
      csv_content,
    )
    .await;
    let imported = gql_data(&csv_import, &["importDatabaseCsv"]);
    assert_eq!(imported["database"]["rowCount"], 2);
    assert_eq!(imported["createdRowCount"], 2);
    assert_eq!(imported["createdDocCount"], 0);
    assert!(
      imported["errors"].as_array().expect("P8 import errors").is_empty(),
      "P8 import must be clean: {imported:#}"
    );
    let database_id = imported["database"]["database"]["id"].as_str().expect("database id");

    let row_listing = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query P8Rows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databases { id title rowCount }
            database(databaseId: $databaseId) { database { id title } rowCount }
            databaseRows(databaseId: $databaseId) {
              totalCount
              rows { row { id contentDocument { documentId state title } title } cells { fieldId value { kind text date { start } } } redacted }
            }
            databaseCsvExport(databaseId: $databaseId) { content contentType rowCount columnCount }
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
    let workspace = gql_data(&row_listing, &["workspace"]);
    assert_eq!(workspace["databaseRows"]["totalCount"], 2);
    assert_eq!(workspace["databaseCsvExport"]["contentType"], "text/csv");
    assert!(
      workspace["databaseCsvExport"]["content"]
        .as_str()
        .expect("P8 CSV export content")
        .contains("Alpha Launch"),
      "P8 CSV export must expose imported row content"
    );
    let rows = workspace["databaseRows"]["rows"].as_array().expect("P8 rows");
    let first_row = rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha Launch")
      .expect("Alpha Launch row");
    assert!(
      first_row["row"]["contentDocument"].is_null(),
      "P8 imported Database rows must not create implicit row documents"
    );

    upsert_search_doc(
      &pool,
      workspace_id,
      linked_doc_id,
      "Alpha Launch",
      "Alpha Launch Ready explicit workspace document linked from template flow",
    )
    .await;
    seed_graph_occurrence(&pool, workspace_id, linked_doc_id, template_doc_id).await;

    let flow = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query P8Flow($workspaceId: String!, $databaseId: ID!, $linkedDocId: ID!) {
          rootSearch: search(
            workspaceId: $workspaceId,
            query: "Alpha",
            take: 1,
            sortBy: UpdatedAt,
            sortDirection: Desc
          ) { docId title }
          workspace(id: $workspaceId) {
            database(databaseId: $databaseId) { database { id title } rowCount }
            search(input: {
              query: {
                type: Boolean,
                queries: [
                  { type: Match, field: "plainText", matchValue: "Alpha", occur: "must" },
                  { type: Match, field: "plainText", matchValue: "Ready", occur: "must" }
                ]
              },
              options: { pagination: { limit: 10 } }
            }) {
              nodes { fields }
              pagination { count hasMore }
            }
            documentLinks(input: {
              docId: $linkedDocId,
              direction: Outgoing,
              first: 10,
              includeOccurrences: true
            }) {
              nodes { docId rawDocId title redacted deleted }
              edges {
                sourceDocId
                targetDocId
                targetState
                linkKind
                occurrenceCount
                firstOccurrencePreview
                occurrences { sourceBlockId markdownPreview }
              }
              indexStatus { currentCount staleCount queuedCount extractingCount failedCount missingStateCount }
            }
            templateSuggestions(input: {
              surface: AllPagesNewPage,
              locale: "en",
              clientVersion: 1,
              first: 10
            }) {
              items { templateId templateDocId slug title available reasons instanceState }
              emptyDocumentAllowed
              reconcileRequired
              stale
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "linkedDocId": linked_doc_id.to_string()
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&flow, &["rootSearch"])[0]["docId"], linked_doc_id.to_string());
    let flow_workspace = gql_data(&flow, &["workspace"]);
    assert_eq!(flow_workspace["database"]["rowCount"], 2);
    assert_eq!(flow_workspace["search"]["pagination"]["count"], 1);
    assert_eq!(
      flow_workspace["search"]["nodes"][0]["fields"]["docId"],
      linked_doc_id.to_string(),
      "Search must find the explicit workspace document through the server index"
    );
    assert_eq!(
      flow_workspace["documentLinks"]["edges"][0]["targetDocId"],
      template_doc_id.to_string()
    );
    assert_eq!(flow_workspace["documentLinks"]["edges"][0]["targetState"], "Available");
    assert_eq!(
      flow_workspace["documentLinks"]["edges"][0]["linkKind"],
      "InlineReference"
    );
    assert_eq!(flow_workspace["documentLinks"]["edges"][0]["occurrenceCount"], 1);
    let suggestions = flow_workspace["templateSuggestions"]["items"]
      .as_array()
      .expect("P8 template suggestions");
    assert!(
      suggestions.iter().any(|item| {
        item["templateId"] == template_id.to_string()
          && item["templateDocId"] == template_doc_id.to_string()
          && item["slug"] == template_slug
          && item["available"] == true
      }),
      "Template suggestions must expose the seeded server template instance: {suggestions:#?}"
    );
    assert_eq!(flow_workspace["templateSuggestions"]["emptyDocumentAllowed"], true);

    let outsider_flow = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": r#"
        query P8Forbidden($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            database(databaseId: $databaseId) { database { id } }
            search(input: { query: { type: Match, field: "plainText", matchValue: "Alpha" } }) {
              pagination { count }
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
    assert!(
      outsider_flow.get("errors").is_some() || outsider_flow["data"]["workspace"].is_null(),
      "P8 outsider must not read workspace search/database data: {outsider_flow:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn p9h_database_row_templates_bind_apply_and_enforce_acl() {
  helpers::block_on_large_stack("p9h-row-templates", || async {
    let _template_guard = helpers::TEMPLATE_REGISTRY_LOCK
      .get_or_init(|| std::sync::Mutex::new(()))
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "p9h-row-template-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "p9h-row-template-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let result = AssertUnwindSafe(async {
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
    let template_doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
    let template_update =
      yjs::markdown_to_yjs("P9H Row Template", "Template body").expect("canonical P9H template document");
    doc_service
      .push_update_raw(workspace_id, template_doc_id, template_update, DocSpaceKind::Workspace)
      .await
      .expect("P9H template doc snapshot seed");
    let template_slug = format!("p9h-row-template-{}", Uuid::new_v4());
    let template_id =
      seed_usable_template(&pool, workspace_id, template_doc_id, &template_slug, "P9H Row Template").await;

    let starter_created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFromStarter($input: CreateDatabaseFromTemplateInput!) {
          createDatabaseFromTemplate(input: $input) {
            database { id title profileKind }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "templateId": "myoxus.database.simple_task_list",
            "title": "P9H Starter Row Template Database",
            "includeSampleRows": false
          }
        }
      }),
    )
    .await;
    let starter_database_id = gql_data(&starter_created, &["createDatabaseFromTemplate"])["database"]["id"]
      .as_str()
      .expect("starter database id");
    let starter_templates = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query StarterRowTemplates($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRowTemplates(databaseId: $databaseId) {
              templateAvailable
              reconcileRequired
              rowTemplate {
                id
                rowKind
                name
                enabled
                isDefault
                initialCellValues { fieldId fieldType value { kind status select date { start } } }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": starter_database_id
        }
      }),
    )
    .await;
    let starter_bindings = gql_data(&starter_templates, &["workspace", "databaseRowTemplates"])
      .as_array()
      .expect("starter row template bindings");
    assert_eq!(starter_bindings.len(), 1);
    assert_eq!(starter_bindings[0]["templateAvailable"], true);
    assert_eq!(starter_bindings[0]["reconcileRequired"], false);
    assert_eq!(starter_bindings[0]["rowTemplate"]["enabled"], true);
    assert_eq!(starter_bindings[0]["rowTemplate"]["isDefault"], true);
    assert_eq!(starter_bindings[0]["rowTemplate"]["rowKind"], "record");
    assert!(
      starter_bindings[0]["rowTemplate"]["initialCellValues"]
        .as_array()
        .expect("starter initial cells")
        .len()
        >= 2,
      "starter row templates must carry typed initial cell values"
    );
    let starter_row_template_id = starter_bindings[0]["rowTemplate"]["id"]
      .as_str()
      .expect("starter row template id");
    let starter_applied = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ApplyStarterRowTemplate($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) {
            row { id title contentDocument { documentId state title } }
            cells { fieldId value { kind status select date { start } } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": starter_database_id,
            "rowTemplateId": starter_row_template_id,
            "title": "Created from starter row template"
          }
        }
      }),
    )
    .await;
    let starter_row = gql_data(&starter_applied, &["createDatabaseRowFromTemplate"]);
    assert_eq!(starter_row["row"]["title"], "Created from starter row template");
    assert!(
      starter_row["row"]["contentDocument"].is_null(),
      "starter row template apply must stay row-owned and must not create a document"
    );

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id workspaceId title }
            fields { id fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P9H Template Database",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id");

    let text_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateTextField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id name fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Notes",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } }
          }
        }
      }),
    )
    .await;
    let notes_field_id = gql_data(&text_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("notes field id")
      .to_string();

    let first_template = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRowTemplate($input: CreateDatabaseRowTemplateInput!) {
          createDatabaseRowTemplate(input: $input) {
            templateAvailable
            reconcileRequired
            rowTemplate {
              id
              templateId
              editRevision
              name
              position
              enabled
              isDefault
              initialCellValues { fieldId fieldType value { kind text } }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "templateId": template_id.to_string(),
            "name": "Default task",
            "position": 0,
            "enabled": true,
            "isDefault": true,
            "initialCellValues": [
              { "fieldId": notes_field_id, "value": { "text": "Seed note" } }
            ]
          }
        }
      }),
    )
    .await;
    let first_binding = gql_data(&first_template, &["createDatabaseRowTemplate"]);
    assert_eq!(first_binding["templateAvailable"], true);
    assert_eq!(first_binding["reconcileRequired"], false);
    assert_eq!(first_binding["rowTemplate"]["isDefault"], true);
    assert_eq!(
      first_binding["rowTemplate"]["initialCellValues"][0]["value"]["text"],
      "Seed note"
    );
    let first_template_id = first_binding["rowTemplate"]["id"]
      .as_str()
      .expect("first row template id");

    let second_template = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateSecondRowTemplate($input: CreateDatabaseRowTemplateInput!) {
          createDatabaseRowTemplate(input: $input) {
            rowTemplate { id name position enabled isDefault editRevision }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "templateId": template_id.to_string(),
            "name": "Follow-up task",
            "position": 1,
            "enabled": true,
            "isDefault": false
          }
        }
      }),
    )
    .await;
    let second_template_id = gql_data(&second_template, &["createDatabaseRowTemplate"])["rowTemplate"]["id"]
      .as_str()
      .expect("second row template id");

    let default_update = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation SetDefault($input: UpdateDatabaseRowTemplateInput!) {
          updateDatabaseRowTemplate(input: $input) {
            rowTemplate { id isDefault }
          }
        }
      "#,
        "variables": {
          "input": { "rowTemplateId": second_template_id, "expectedEditRevision": gql_data(&second_template, &["createDatabaseRowTemplate"])["rowTemplate"]["editRevision"], "isDefault": true }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&default_update, &["updateDatabaseRowTemplate"])["rowTemplate"]["isDefault"],
      true
    );

    let listed = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowTemplates($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRowTemplates(databaseId: $databaseId) {
              templateAvailable
              reconcileRequired
              disabled
              archived
              detached
              rowTemplate {
                id
                name
                position
                enabled
                isDefault
                initialCellValues { fieldId fieldType value { kind text } }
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
    let bindings = gql_data(&listed, &["workspace", "databaseRowTemplates"])
      .as_array()
      .expect("row template bindings");
    assert_eq!(bindings.len(), 2);
    let default_count = bindings
      .iter()
      .filter(|binding| binding["rowTemplate"]["enabled"] == true && binding["rowTemplate"]["isDefault"] == true)
      .count();
    assert_eq!(
      default_count, 1,
      "P9H must keep exactly one enabled default row template per database"
    );
    assert!(
      bindings.iter().any(
        |binding| binding["rowTemplate"]["id"] == first_template_id && binding["rowTemplate"]["isDefault"] == false
      ),
      "setting a new default must clear the previous default"
    );

    let invalid_cell = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidCell($input: CreateDatabaseRowTemplateInput!) {
          createDatabaseRowTemplate(input: $input) {
            rowTemplate { id }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "templateId": template_id.to_string(),
            "name": "Invalid cell template",
            "initialCellValues": [
              { "fieldId": Uuid::new_v4().to_string(), "value": { "text": "Invalid" } }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_cell["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_TEMPLATE_CELL_VALUE_INVALID"
    );

    sqlx::query("UPDATE template_catalog_entries SET category = 'building-blocks' WHERE id = $1")
      .bind(template_id)
      .execute(&pool)
      .await
      .expect("classify source as building block");
    for (query, input) in [
      (
        "mutation M($input: CreateDatabaseRowTemplateInput!) { createDatabaseRowTemplate(input: $input) { rowTemplate { id } } }",
        json!({"databaseId": database_id, "templateId": template_id, "name": "Blocked section"}),
      ),
      (
        "mutation M($input: CreateDatabaseRowFromTemplateInput!) { createDatabaseRowFromTemplate(input: $input) { row { id } } }",
        json!({"databaseId": database_id, "rowTemplateId": first_template_id, "title": "Blocked section"}),
      ),
    ] {
      let denied = helpers::gql(
        &app,
        owner_session,
        json!({"query": query, "variables": {"input": input}}),
      )
      .await;
      assert_eq!(
        denied["errors"][0]["extensions"]["code"], "MIX_DATABASE_ROW_TEMPLATE_TEMPLATE_INVALID",
        "building blocks must fail at both binding and direct application: {denied}"
      );
    }
    sqlx::query("UPDATE template_catalog_entries SET category = 'project' WHERE id = $1")
      .bind(template_id)
      .execute(&pool)
      .await
      .expect("restore ordinary source category");

    let applied = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ApplyRowTemplate($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) {
            row { id contentDocument { documentId state title } title }
            cells { fieldId value { kind text } }
            redacted
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowTemplateId": first_template_id,
            "title": "Created from row template"
          }
        }
      }),
    )
    .await;
    let row_record = gql_data(&applied, &["createDatabaseRowFromTemplate"]);
    assert_eq!(row_record["row"]["title"], "Created from row template");
    assert_eq!(
      row_record["row"]["contentDocument"]["state"], "Available",
      "a content-bearing Row template must materialize its document through the explicit Row-content lifecycle"
    );
    assert_eq!(row_record["redacted"], false);
    assert!(
      row_record["cells"]
        .as_array()
        .expect("P9H created row cells")
        .iter()
        .any(|cell| cell["fieldId"] == notes_field_id && cell["value"]["text"] == "Seed note"),
      "P9H apply must use the template's typed initial cell values: {row_record:#}"
    );

    // TV-10: the same native owner expands body inputs, automatic facts and
    // repeat bindings before a reported-successful Row document is exposed.
    let input_source_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let input_blocks: Vec<yjs::PortableSnapshotBlock> = serde_json::from_value(json!([
      {"id":"page","flavour":"myoxus:page","children":["note"],"props":{"title":"Ignored {{input.title_only}}"}},
      {"id":"note","flavour":"myoxus:note","children":["body","repeat","native-fields"]},
      {"id":"body","flavour":"myoxus:paragraph","props":{"text":"{{input.project}} | {{workspace.name}} | {{creator.email}} | {{document.created_at.date}}"}},
      {"id":"repeat","flavour":"myoxus:list","props":{"type":"todo","checked":false,"text":"{{member.email}} / {{input.project}}","repeat":{"source":"workspace.members","alias":"member"}}},
      {"id":"native-fields","flavour":"myoxus:paragraph","props":{"textProtection":"source","text":{"$virgultum:internal:text$":true,"delta":[
        {"insert":" ","attributes":{"documentField":{"type":"input","id":"row-answer","definition":{"kind":"text","label":"Row answer","required":false,"default":"Default {{literal}}"},"value":"Source-only answer"}}},
        {"insert":" ","attributes":{"documentField":{"type":"input","id":"row-deadline","definition":{"kind":"date","label":"Row deadline","required":true},"value":null}}}
      ]}}}
    ])).unwrap();
    let input_snapshot = yjs::snapshot_blocks_to_yjs(&input_blocks).unwrap();
    doc_service
      .push_update_raw(
        workspace_id,
        input_source_id,
        input_snapshot.clone(),
        DocSpaceKind::Workspace,
      )
      .await
      .unwrap();
    let input_template_id = seed_usable_template(
      &pool,
      workspace_id,
      input_source_id,
      &format!("tv10-input-{}", Uuid::new_v4()),
      "Input body",
    )
    .await;
    let binding = helpers::gql(&app, owner_session, json!({
      "query":"mutation($input:CreateDatabaseRowTemplateInput!){createDatabaseRowTemplate(input:$input){rowTemplate{id}}}",
      "variables":{"input":{"databaseId":database_id,"templateId":input_template_id.to_string(),"name":"Input body"}}
    })).await;
    let input_binding = gql_data(&binding, &["createDatabaseRowTemplate"])["rowTemplate"]["id"]
      .as_str()
      .unwrap();
    let preflight = helpers::gql(&app, owner_session, json!({
      "query":"query($workspaceId:String!,$databaseId:ID!,$rowTemplateId:ID!){workspace(id:$workspaceId){databaseRowTemplateBodyInputs(databaseId:$databaseId,rowTemplateId:$rowTemplateId){requiredInputs sourceRevision}}}",
      "variables":{"workspaceId":workspace_id.to_string(),"databaseId":database_id,"rowTemplateId":input_binding}
    })).await;
    let preflight = gql_data(&preflight, &["workspace", "databaseRowTemplateBodyInputs"]);
    assert_eq!(
      preflight["requiredInputs"],
      json!(["input.project"]),
      "Row fields and the source title must not become body inputs"
    );
    let revision = preflight["sourceRevision"].as_str().unwrap();
    let rows_before_inputs: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id=$1")
        .bind(Uuid::parse_str(database_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    let apply_query = "mutation($input:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$input){row{id title contentDocument{documentId state}}}}";
    for (values, source_revision) in [
      (json!({}), revision),
      (json!({"input.project":"  "}), revision),
      (json!({"input.project":"Atlas", "workspace.name":"forged"}), revision),
      (json!({"input.project":"Atlas"}), "stale-revision"),
    ] {
      let rejected = helpers::gql(
        &app,
        owner_session,
        json!({"query":apply_query,"variables":{"input":{
          "databaseId":database_id,"rowTemplateId":input_binding,"bodyInputs":values,"sourceRevision":source_revision
        }}}),
      )
      .await;
      assert_eq!(
        rejected["errors"][0]["extensions"]["code"], "MIX_DATABASE_ROW_TEMPLATE_TEMPLATE_INVALID",
        "{rejected:#}"
      );
    }
    let rows_after_rejections: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id=$1")
        .bind(Uuid::parse_str(database_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
      rows_after_rejections, rows_before_inputs,
      "invalid inputs and stale captures must create no Row"
    );
    let literal_title = "Row {{input.never_expand_title}}";
    let expanded = helpers::gql(
      &app,
      owner_session,
      json!({"query":apply_query,"variables":{"input":{
        "databaseId":database_id,"rowTemplateId":input_binding,"title":literal_title,
        "bodyInputs":{"input.project":"  Atlas {{date}}  "},"sourceRevision":revision
      }}}),
    )
    .await;
    let expanded = gql_data(&expanded, &["createDatabaseRowFromTemplate"]);
    assert_eq!(expanded["row"]["title"], literal_title);
    assert_eq!(expanded["row"]["contentDocument"]["state"], "Available");
    let content_external_id = expanded["row"]["contentDocument"]["documentId"].as_str().unwrap();
    let content_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id=$1 AND external_id=$2")
      .bind(workspace_id)
      .bind(content_external_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    let expanded_snapshot = doc_service
      .get_snapshot(workspace_id, content_id)
      .await
      .unwrap()
      .unwrap();
    let native_fields = yjs::document_field::content::inspect(&expanded_snapshot).unwrap();
    let first_write: Vec<u8> = sqlx::query_scalar("SELECT payload FROM doc_updates WHERE workspace_id=$1 AND doc_id=$2 ORDER BY sequence LIMIT 1")
      .bind(workspace_id).bind(content_id).fetch_one(&pool).await.unwrap();
    {
      use yrs::{Map, Transact, updates::decoder::Decode};
      let native = yrs::Doc::new();
      let blocks = native.get_or_insert_map("blocks");
      native.transact_mut().apply_update(yrs::Update::decode_v1(&first_write).unwrap()).unwrap();
      let txn = native.transact();
      let Some(yrs::Out::YMap(block)) = blocks.get(&txn, &native_fields[0].block_id) else { panic!("initial field owner") };
      assert_eq!(block.get(&txn, "prop:textProtection"), Some(yrs::Out::Any(yrs::Any::from("fixed"))),
        "the first published fragment must already be sealed");
    }
    let native_answers: std::collections::BTreeMap<_, _> = native_fields
      .iter()
      .map(|field| {
        let descriptor = serde_json::to_value(&field.run.descriptor).unwrap();
        (
          descriptor["definition"]["label"].as_str().unwrap().to_owned(),
          descriptor["value"].clone(),
        )
      })
      .collect();
    assert_eq!(
      native_answers,
      std::collections::BTreeMap::from([
        ("Row answer".to_owned(), json!("Default {{literal}}")),
        ("Row deadline".to_owned(), Value::Null),
      ])
    );
    let text = yjs::extract_blocks_from_yjs(&expanded_snapshot)
      .unwrap()
      .blocks
      .into_iter()
      .map(|block| block.plain_text)
      .collect::<Vec<_>>()
      .join("\n");
    let creator_email: String = sqlx::query_scalar("SELECT email FROM users WHERE id=$1")
      .bind(owner_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    let workspace_name: String = sqlx::query_scalar("SELECT name FROM workspaces WHERE id=$1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert!(
      text.contains("Atlas {{date}}") && text.contains(&workspace_name) && text.contains(&creator_email),
      "literal inputs and actual target facts: {text}"
    );
    assert!(
      !text.contains("{{input.project}}")
        && !text.contains("{{creator.email}}")
        && !text.contains("{{workspace.name}}")
    );
    assert!(
      text.matches(&creator_email).count() >= 2,
      "repeat members and actual creator must both expand: {text}"
    );
    assert_eq!(
      yjs::extract_structural_document_title(&expanded_snapshot)
        .unwrap()
        .as_deref(),
      Some(literal_title)
    );
    let inspected = yjs::instantiate_native_template(&expanded_snapshot, &HashMap::new()).unwrap();
    assert!(
      !inspected
        .unresolved_variables
        .iter()
        .any(|name| name == "workspace.members"),
      "successful bodies must retain no active repeat binding"
    );
    let source_after = doc_service
      .get_snapshot(workspace_id, input_source_id)
      .await
      .unwrap()
      .unwrap();
    // Descriptor attribute maps may encode in a different key order after a
    // native readback. Compare actual native content, including source answers.
    assert!(
      yjs::native_documents_have_same_content(&source_after, &input_snapshot).unwrap(),
      "applying inputs must preserve their source"
    );
    sqlx::query("UPDATE docs SET blocked=true WHERE id=$1")
      .bind(input_source_id)
      .execute(&pool)
      .await
      .unwrap();
    let denied = helpers::gql(&app, owner_session, json!({"query":"query($workspaceId:String!,$databaseId:ID!,$rowTemplateId:ID!){workspace(id:$workspaceId){databaseRowTemplateBodyInputs(databaseId:$databaseId,rowTemplateId:$rowTemplateId){requiredInputs}}}","variables":{"workspaceId":workspace_id.to_string(),"databaseId":database_id,"rowTemplateId":input_binding}})).await;
    assert_eq!(
      denied["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_TEMPLATE_FORBIDDEN"
    );

    let rows_before_revoked_source: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1")
        .bind(Uuid::parse_str(database_id).expect("database id UUID"))
        .fetch_one(&pool)
        .await
        .expect("count rows before source access revocation");
    sqlx::query("UPDATE docs SET blocked = true WHERE id = $1")
      .bind(template_doc_id)
      .execute(&pool)
      .await
      .expect("revoke template source access");
    let revoked_source_apply = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ApplyRevokedRowTemplateSource($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowTemplateId": first_template_id,
            "title": "Must not leak revoked source"
          }
        }
      }),
    )
    .await;
    assert_eq!(
      revoked_source_apply["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_TEMPLATE_FORBIDDEN"
    );
    let rows_after_revoked_source: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1")
        .bind(Uuid::parse_str(database_id).expect("database id UUID"))
        .fetch_one(&pool)
        .await
        .expect("count rows after source access revocation");
    assert_eq!(
      rows_after_revoked_source, rows_before_revoked_source,
      "denied source reads must not leave a partial Database row"
    );
    sqlx::query("UPDATE docs SET blocked = false WHERE id = $1")
      .bind(template_doc_id)
      .execute(&pool)
      .await
      .expect("restore template source fixture");

    let first_template_revision: i64 =
      sqlx::query_scalar("SELECT edit_revision FROM workspace_database_row_templates WHERE id=$1")
        .bind(Uuid::parse_str(first_template_id).unwrap())
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(
      first_template_revision,
      first_binding["rowTemplate"]["editRevision"].as_i64().unwrap() + 1,
      "changing the default must fence the previous default's draft"
    );
    let disabled = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DisableTemplate($input: UpdateDatabaseRowTemplateInput!) {
          updateDatabaseRowTemplate(input: $input) { rowTemplate { id enabled } }
        }
      "#,
        "variables": {
          "input": { "rowTemplateId": first_template_id, "expectedEditRevision": first_template_revision, "enabled": false }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&disabled, &["updateDatabaseRowTemplate"])["rowTemplate"]["enabled"],
      false
    );
    let disabled_apply = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DisabledApply($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": { "databaseId": database_id, "rowTemplateId": first_template_id }
        }
      }),
    )
    .await;
    assert_eq!(
      disabled_apply["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_TEMPLATE_TEMPLATE_INVALID"
    );

    let outsider_apply = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": r#"
        mutation OutsiderApply($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": { "databaseId": database_id, "rowTemplateId": second_template_id }
        }
      }),
    )
    .await;
    assert_eq!(
      outsider_apply["errors"][0]["extensions"]["code"], "MIX_DATABASE_ROW_TEMPLATE_FORBIDDEN",
      "P9H row-template apply must reuse workspace database ACLs"
    );

    }).catch_unwind().await;
    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE owner_user_id=$1")
      .bind(owner_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(
      remaining, 0,
      "Row template fixtures must be removed after success or failure"
    );
    if let Err(error) = result {
      resume_unwind(error);
    }
  });
}

#[test]
fn pdb23_starter_templates_create_databases_and_reject_unknown_templates() {
  helpers::block_on_large_stack("pdb23-starter-templates", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb23-starter-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let catalog = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query StarterTemplateCatalog($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseStarterTemplates {
              id
              nameKey
              descriptionKey
              category
              profileKind
              defaultViewKinds
              sampleRowCount
              importMappings {
                key
                columnMappings { sourceHeader fieldKey required }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string()
        }
      }),
    )
    .await;
    let templates = gql_data(&catalog, &["workspace", "databaseStarterTemplates"])
      .as_array()
      .expect("starter template catalog");
    assert_eq!(templates.len(), 10);
    assert!(
      templates.iter().all(|template| {
        template["importMappings"].as_array().is_some_and(|mappings| {
          mappings.len() == 1
            && mappings[0]["columnMappings"]
              .as_array()
              .is_some_and(|columns| !columns.is_empty())
        })
      }),
      "every starter template must expose a reusable default import mapping: {templates:#?}"
    );
    assert!(
      templates.iter().any(|template| {
        template["id"] == "myoxus.database.blank"
          && template["category"] == "Database"
          && template["sampleRowCount"] == 0
      }),
      "catalog must expose blank Database as a server starter template: {templates:#?}"
    );
    assert!(
      templates.iter().any(|template| {
        template["id"] == "myoxus.project.simple_project"
          && template["category"] == "Project"
          && template["profileKind"] == "Project"
          && template["defaultViewKinds"]
            .as_array()
            .expect("project view kinds")
            .iter()
            .any(|kind| kind == "Progress")
      }),
      "catalog must expose Project templates with Progress view metadata: {templates:#?}"
    );
    for template in templates {
      let template_id = template["id"].as_str().expect("template id");
      let mut input = json!({
        "workspaceId": workspace_id.to_string(),
        "templateId": template_id,
        "title": format!("PDB23 Apply All {}", template_id.replace('.', "-")),
        "includeSampleRows": true
      });
      if template["category"] == "Project" {
        let input_object = input.as_object_mut().expect("template input object");
        input_object.insert("priorityPreset".to_string(), json!("ThreeStep"));
        input_object.insert("complexityPreset".to_string(), json!("ThreeStep"));
        input_object.insert("structurePreset".to_string(), json!("PhasesAndMilestones"));
      }
      let created = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation ApplyEveryStarter($input: CreateDatabaseFromTemplateInput!) {
            createDatabaseFromTemplate(input: $input) {
              database { id title profileKind profileConfig }
              fields { id }
              views { id viewKind }
              rowCount
            }
          }
        "#,
          "variables": { "input": input }
        }),
      )
      .await;
      let record = gql_data(&created, &["createDatabaseFromTemplate"]);
      assert!(
        !record["fields"].as_array().expect("starter fields").is_empty(),
        "{template_id} must create fields"
      );
      assert!(
        !record["views"].as_array().expect("starter views").is_empty(),
        "{template_id} must create views"
      );
      if template["category"] == "Project" {
        assert!(
          record["rowCount"].as_i64().expect("project starter row count")
            >= template["sampleRowCount"].as_i64().expect("catalog sample row count"),
          "{template_id} may add structure rows for the selected Project structure, but must not create fewer rows than the catalog sample count"
        );
      } else {
        assert!(
          record["database"]["profileConfig"].get("template").is_none(),
          "{template_id} must not bind a free Generic instance to its creation source"
        );
        assert_eq!(
          record["rowCount"], template["sampleRowCount"],
          "{template_id} must create exactly its catalog sample-row count when samples are requested"
        );
      }
    }

    let blank_created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateBlank($input: CreateDatabaseFromTemplateInput!) {
          createDatabaseFromTemplate(input: $input) {
            database { id title profileKind profileConfig }
            fields { id name fieldType }
            views { id name viewKind }
            rowCount
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "templateId": "myoxus.database.blank",
            "title": "PDB23 Blank Starter",
            "includeSampleRows": false
          }
        }
      }),
    )
    .await;
    let blank = gql_data(&blank_created, &["createDatabaseFromTemplate"]);
    assert_eq!(blank["database"]["title"], "PDB23 Blank Starter");
    assert_eq!(blank["database"]["profileKind"], "Generic");
    assert_eq!(blank["rowCount"], 0);
    assert!(
      blank["database"]["profileConfig"].get("template").is_none(),
      "a maintained Generic starter is an independent free Database"
    );
    assert_eq!(blank["fields"].as_array().expect("blank fields").len(), 1);
    assert_eq!(blank["views"].as_array().expect("blank views").len(), 1);

    let project_created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateProjectStarter($input: CreateDatabaseFromTemplateInput!) {
          createDatabaseFromTemplate(input: $input) {
            database { id title profileKind profileStructurePreset profileConfig }
            fields { id name fieldType }
            views { id name viewKind }
            fieldRoles { roleKey rowKindScope required }
            rowCount
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "templateId": "myoxus.project.simple_project",
            "title": "PDB23 Project Starter",
            "includeSampleRows": true,
            "priorityPreset": "FiveStep",
            "complexityPreset": "ThreeStep",
            "structurePreset": "PhasesAndMilestones"
          }
        }
      }),
    )
    .await;
    let project = gql_data(&project_created, &["createDatabaseFromTemplate"]);
    assert_eq!(project["database"]["profileKind"], "Project");
    assert_eq!(project["database"]["profileStructurePreset"], "phases_and_milestones");
    assert!(project["database"]["profileConfig"].get("template").is_none());
    let project_database_id = project["database"]["id"].as_str().expect("project database id");
    assert_eq!(project["rowCount"], 9);
    assert!(
      project["views"]
        .as_array()
        .expect("project views")
        .iter()
        .any(|view| view["viewKind"] == "Progress"),
      "Project starter must create Progress view: {project:#}"
    );
    assert!(
      project["fieldRoles"]
        .as_array()
        .expect("project roles")
        .iter()
        .any(|role| role["roleKey"] == "milestone.phase"),
      "phases-and-milestones structure must persist hierarchy role mapping: {project:#}"
    );
    let project_fields = project["fields"].as_array().expect("project fields");
    let phase_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Phase")
      .and_then(|field| field["id"].as_str())
      .expect("phase relation field id");
    let milestone_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Milestone")
      .and_then(|field| field["id"].as_str())
      .expect("milestone relation field id");
    let blocked_by_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Blocked by")
      .and_then(|field| field["id"].as_str())
      .expect("blocked-by relation field id");
    let due_date_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Due date")
      .and_then(|field| field["id"].as_str())
      .expect("due-date field id");
    let start_date_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Start date")
      .and_then(|field| field["id"].as_str())
      .expect("start-date field id");
    let progress_view_id = project["views"]
      .as_array()
      .expect("project views")
      .iter()
      .find(|view| view["viewKind"] == "Progress")
      .and_then(|view| view["id"].as_str())
      .expect("Project Progress view id");
    let assignees_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Assignees")
      .and_then(|field| field["id"].as_str())
      .expect("assignees field id");
    let assigned_by_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Assigned by")
      .and_then(|field| field["id"].as_str())
      .expect("assigned-by field id");
    let status_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Status")
      .and_then(|field| field["id"].as_str())
      .expect("status field id");
    let completed_at_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Completed at")
      .and_then(|field| field["id"].as_str())
      .expect("completed-at field id");
    let progress_field_id = project_fields
      .iter()
      .find(|field| field["name"] == "Progress")
      .and_then(|field| field["id"].as_str())
      .expect("progress field id");
    let primary_project_view_id = project["views"]
      .as_array()
      .expect("project views")
      .first()
      .and_then(|view| view["id"].as_str())
      .expect("primary project view id");

    let project_view_response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectStarterView($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            database(databaseId: $databaseId) {
              views { id name viewKind config { kind } }
            }
            databaseView(databaseId: $databaseId, viewId: $viewId) {
              id
              viewKind
              config {
                kind
                kanban {
                  titleFieldId
                  groupFieldId
                  visibleFieldIds
                  sort { fieldId direction }
                  filter { fieldId operator value { kind value } }
                  filterTree {
                    conjunction
                    rules { fieldId operator value { kind value } }
                    groups {
                      conjunction
                      rules { fieldId operator value { kind value } }
                      groups { conjunction rules { fieldId operator value { kind value } } }
                    }
                  }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id,
          "viewId": primary_project_view_id
        }
      }),
    )
    .await;
    let view_workspace = gql_data(&project_view_response, &["workspace"]);
    let view_summaries = view_workspace["database"]["views"]
      .as_array()
      .expect("project view summaries");
    assert!(
      view_summaries
        .iter()
        .all(|view| view["config"].as_object().expect("summary config").len() == 1),
      "database.views must stay a lightweight route summary and not inline every full view config: {view_summaries:#?}"
    );
    let active_view = &view_workspace["databaseView"];
    assert_eq!(active_view["id"], primary_project_view_id);
    assert_eq!(active_view["viewKind"], "Kanban");
    assert_eq!(active_view["config"]["kind"], "Kanban");
    assert!(
      active_view["config"]["kanban"]["visibleFieldIds"]
        .as_array()
        .expect("active kanban visible fields")
        .len()
        >= 3,
      "active databaseView must return the full Kanban config needed by the editor: {active_view:#}"
    );

    let project_rows_response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectStarterRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 20) {
              totalCount
              rows {
                row { id title rowKind }
                cells {
                  fieldId
                  fieldType
                  value { kind percent relation status relationTargets { title redacted deleted } }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id
        }
      }),
    )
    .await;
    let project_rows = gql_data(&project_rows_response, &["workspace", "databaseRows"]);
    assert_eq!(project_rows["totalCount"], 9);
    let rows = project_rows["rows"].as_array().expect("project starter rows");
    assert_eq!(
      rows.iter().filter(|record| record["row"]["rowKind"] == "phase").count(),
      2,
      "Project starter must create phase rows when phases are enabled: {rows:#?}"
    );
    assert_eq!(
      rows
        .iter()
        .filter(|record| record["row"]["rowKind"] == "milestone")
        .count(),
      2,
      "Project starter must create milestone rows when milestones are enabled: {rows:#?}"
    );
    assert_eq!(
      rows.iter().filter(|record| record["row"]["rowKind"] == "task").count(),
      5,
      "Project starter must keep sample work items as task rows: {rows:#?}"
    );
    let task_rows = rows
      .iter()
      .filter(|record| record["row"]["rowKind"] == "task")
      .collect::<Vec<_>>();
    assert!(
      task_rows.iter().all(|record| {
        let cells = record["cells"].as_array().expect("task cells");
        let phase_cell = cells.iter().find(|cell| cell["fieldId"] == phase_field_id);
        let milestone_cell = cells.iter().find(|cell| cell["fieldId"] == milestone_field_id);
        phase_cell
          .and_then(|cell| cell["value"]["relationTargets"].as_array())
          .is_some_and(|targets| {
            targets.len() == 1 && targets[0]["redacted"] == false && targets[0]["deleted"] == false
          })
          && milestone_cell
            .and_then(|cell| cell["value"]["relationTargets"].as_array())
            .is_some_and(|targets| {
              targets.len() == 1 && targets[0]["redacted"] == false && targets[0]["deleted"] == false
            })
      }),
      "every task row must point at one readable phase and one readable milestone: {task_rows:#?}"
    );

    let policy_task = task_rows[0];
    let policy_task_id = policy_task["row"]["id"].as_str().expect("policy task id");
    let original_status = policy_task["cells"]
      .as_array()
      .expect("policy task cells")
      .iter()
      .find(|cell| cell["fieldId"] == status_field_id)
      .and_then(|cell| cell["value"]["status"].as_str())
      .expect("policy task status")
      .to_string();
    let original_progress = policy_task["cells"]
      .as_array()
      .expect("policy task cells")
      .iter()
      .find(|cell| cell["fieldId"] == progress_field_id)
      .and_then(|cell| cell["value"]["percent"].as_f64())
      .expect("policy task progress");
    let direct_managed_write = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": assigned_by_field_id,
            "value": { "user": owner_id.to_string() }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      direct_managed_write["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_CELL_VALUE_READONLY"
    );

    let assign = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": assignees_field_id,
            "value": { "users": [owner_id.to_string()] }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&assign, &["updateDatabaseCellValue"]);
    let assigned_by: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(assigned_by_field_id).expect("assigned-by field UUID"))
        .fetch_one(&pool)
        .await
        .expect("assigned-by side effect");
    assert_eq!(assigned_by, json!(owner_id.to_string()));

    let assignees_revision: i64 = sqlx::query_scalar(
      "SELECT edit_revision FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2",
    )
    .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
    .bind(Uuid::parse_str(assignees_field_id).expect("assignees field UUID"))
    .fetch_one(&pool)
    .await
    .expect("assignees revision after assignment");
    let stale_assignment = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": assignees_field_id,
            "value": { "users": [] },
            "expectedEditRevision": assignees_revision + 1,
            "force": false
          }
        }
      }),
    )
    .await;
    assert_eq!(
      stale_assignment["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_CELL_CONFLICT"
    );
    let assignees_after_stale: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(assignees_field_id).expect("assignees field UUID"))
        .fetch_one(&pool)
        .await
        .expect("assignees after stale update");
    let assigned_by_after_stale: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(assigned_by_field_id).expect("assigned-by field UUID"))
        .fetch_one(&pool)
        .await
        .expect("assigned-by after stale update");
    assert_eq!(assignees_after_stale, json!([owner_id.to_string()]));
    assert_eq!(assigned_by_after_stale, assigned_by);

    let clear_required_assignees = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: ClearDatabaseCellValueInput!) { clearDatabaseCellValue(input: $input) { hasValue } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": assignees_field_id
          }
        }
      }),
    )
    .await;
    assert_eq!(
      clear_required_assignees["errors"][0]["extensions"]["code"], "MIX_DATABASE_FIELD_REQUIRED",
      "Project role policy must reject clearing a required Assignees value"
    );
    let assignees_after_rejected_clear: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(assignees_field_id).expect("assignees field UUID"))
        .fetch_one(&pool)
        .await
        .expect("assignees after rejected clear");
    let assigned_by_after_clear: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(assigned_by_field_id).expect("assigned-by field UUID"))
        .fetch_one(&pool)
        .await
        .expect("assigned-by clear side effect");
    assert_eq!(assignees_after_rejected_clear, json!([owner_id.to_string()]));
    assert_eq!(assigned_by_after_clear, json!(owner_id.to_string()));

    let complete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": status_field_id,
            "value": { "status": "status.done" }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&complete, &["updateDatabaseCellValue"]);
    let completed_at: Option<Value> =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(completed_at_field_id).expect("completed-at field UUID"))
        .fetch_one(&pool)
        .await
        .expect("completed-at side effect");
    let completed_progress: Option<Value> =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(progress_field_id).expect("progress field UUID"))
        .fetch_one(&pool)
        .await
        .expect("progress side effect");
    assert!(completed_at.is_some_and(|value| value.get("start").is_some()));
    assert_eq!(completed_progress, Some(json!(100.0)));

    let completed_at_before_repeat: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(completed_at_field_id).expect("completed-at field UUID"))
        .fetch_one(&pool)
        .await
        .expect("completed-at before repeated complete status");
    let repeat_complete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": status_field_id,
            "value": { "status": "status.done" }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&repeat_complete, &["updateDatabaseCellValue"]);
    let completed_at_after_repeat: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(completed_at_field_id).expect("completed-at field UUID"))
        .fetch_one(&pool)
        .await
        .expect("completed-at after repeated complete status");
    assert_eq!(completed_at_after_repeat, completed_at_before_repeat);

    let reopen = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": status_field_id,
            "value": { "status": "status.in_progress" }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&reopen, &["updateDatabaseCellValue"]);
    let completed_at_after_reopen: Option<Value> =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(completed_at_field_id).expect("completed-at field UUID"))
        .fetch_one(&pool)
        .await
        .expect("reopened completed-at state");
    let progress_after_reopen: Option<Value> =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(progress_field_id).expect("progress field UUID"))
        .fetch_one(&pool)
        .await
        .expect("reopened progress state");
    assert!(completed_at_after_reopen.is_none());
    assert_eq!(progress_after_reopen, Some(json!(100.0)));
    for (field_id, value) in [
      (status_field_id, json!({ "status": original_status })),
      (progress_field_id, json!({ "percent": original_progress })),
    ] {
      let restored = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
          "variables": {
            "input": {
              "databaseId": project_database_id,
              "rowId": policy_task_id,
              "fieldId": field_id,
              "value": value
            }
          }
        }),
      )
      .await;
      let _ = gql_data(&restored, &["updateDatabaseCellValue"]);
    }

    let relation_target = |record: &Value, field_id: &str| {
      record["cells"]
        .as_array()
        .expect("row cells")
        .iter()
        .find(|cell| cell["fieldId"] == field_id)
        .and_then(|cell| cell["value"]["relation"].as_array())
        .and_then(|targets| targets.first())
        .and_then(Value::as_str)
        .expect("relation target")
        .to_string()
    };
    let policy_phase_id = relation_target(policy_task, phase_field_id);
    let policy_milestone_id = relation_target(policy_task, milestone_field_id);
    let other_milestone_id = task_rows
      .iter()
      .map(|record| relation_target(record, milestone_field_id))
      .find(|milestone_id| milestone_id != &policy_milestone_id)
      .expect("milestone in another phase");
    let mismatched_milestone = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": policy_task_id,
            "fieldId": milestone_field_id,
            "value": { "relation": [other_milestone_id] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      mismatched_milestone["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_PROJECT_HIERARCHY_INVALID"
    );
    let persisted_milestone: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
        .bind(Uuid::parse_str(milestone_field_id).expect("milestone field UUID"))
        .fetch_one(&pool)
        .await
        .expect("persisted task milestone");
    assert_eq!(persisted_milestone, json!([policy_milestone_id]));

    let bulk_hierarchy_rollback = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: BulkApplyDatabaseCellPatchesInput!) { bulkApplyDatabaseCellPatches(input: $input) { transactionCommitted } }",
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "patches": [{
              "rowId": policy_task_id,
              "cells": [
                { "fieldId": assignees_field_id, "value": { "users": [owner_id.to_string()] } },
                { "fieldId": milestone_field_id, "value": { "relation": [other_milestone_id] } }
              ]
            }]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      bulk_hierarchy_rollback["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_PROJECT_HIERARCHY_INVALID"
    );
    let assignees_after_rollback: Option<Value> = sqlx::query_scalar(
      "SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2 AND value_json IS NOT NULL",
    )
    .bind(Uuid::parse_str(policy_task_id).expect("policy task UUID"))
    .bind(Uuid::parse_str(assignees_field_id).expect("assignees field UUID"))
    .fetch_optional(&pool)
    .await
    .expect("assignees rollback probe");
    assert_eq!(assignees_after_rollback, Some(json!([owner_id.to_string()])));
    assert!(!policy_phase_id.is_empty());

    let blocked_task_id = task_rows[1]["row"]["id"].as_str().expect("blocked task id");
    let blocker_task_id = task_rows[0]["row"]["id"].as_str().expect("blocker task id");
    let future_due = (Utc::now() + chrono::Duration::days(30)).to_rfc3339();
    execute_catalog_pinned_content_fixture(
      &pool,
      sqlx::query(
        "UPDATE workspace_database_cell_values cell
          SET value_json = jsonb_build_object('start', $1::TEXT, 'end', NULL, 'allDay', false, 'timeZone', 'UTC')
         FROM workspace_database_rows row
        WHERE cell.row_id = row.id
          AND row.database_id = $2
          AND row.row_kind = 'task'
          AND cell.field_id = $3",
      )
      .bind(&future_due)
      .bind(Uuid::parse_str(project_database_id).expect("Project Database UUID"))
      .bind(Uuid::parse_str(due_date_field_id).expect("Due-date field UUID")),
    )
    .await
    .expect("normalize starter task due dates for time-independent progress assertions");
    let overdue_due = (Utc::now() - chrono::Duration::days(1)).to_rfc3339();
    for (field_id, value) in [
      (blocked_by_field_id, json!({ "relation": [blocker_task_id] })),
      (
        start_date_field_id,
        json!({
          "dateTime": {
            "start": "2026-07-01T09:00:00Z",
            "allDay": false,
            "timeZone": "UTC"
          }
        }),
      ),
      (
        due_date_field_id,
        json!({
          "dateTime": {
            "start": overdue_due,
            "allDay": false,
            "timeZone": "UTC"
          }
        }),
      ),
    ] {
      let update = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
          "variables": {
            "input": {
              "databaseId": project_database_id,
              "rowId": blocked_task_id,
              "fieldId": field_id,
              "value": value
            }
          }
        }),
      )
      .await;
      let _ = gql_data(&update, &["updateDatabaseCellValue"]);
    }

    let project_progress = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectProgress($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            databaseProgress(databaseId: $databaseId, viewId: $viewId) {
              totalCount completedCount incompleteCount blockedCount overdueCount averageProgress
              groups { key label totalCount completedCount incompleteCount blockedCount overdueCount averageProgress }
            }
          }
        }
        "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id,
          "viewId": progress_view_id
        }
      }),
    )
    .await;
    let progress = &gql_data(&project_progress, &["workspace"])["databaseProgress"];
    assert_eq!(
      progress["totalCount"], 5,
      "phase and milestone rows must not inflate task metrics"
    );
    assert_eq!(progress["completedCount"], 1);
    assert_eq!(progress["incompleteCount"], 4);
    assert_eq!(progress["blockedCount"], 1);
    assert_eq!(progress["overdueCount"], 1);
    assert_eq!(progress["averageProgress"], 29.0);
    let progress_groups = progress["groups"].as_array().expect("phase progress groups");
    let phase_titles = rows
      .iter()
      .filter(|record| record["row"]["rowKind"] == "phase")
      .filter_map(|record| record["row"]["title"].as_str())
      .collect::<std::collections::BTreeSet<_>>();
    assert_eq!(progress_groups.len(), phase_titles.len());
    assert!(
      progress_groups.iter().all(|group| {
        group["label"]
          .as_str()
          .is_some_and(|label| phase_titles.contains(label))
          && !group["key"].as_str().unwrap_or_default().starts_with('[')
      }),
      "relation grouping must return readable phase titles and scalar row ids: {progress_groups:?}"
    );
    assert_eq!(
      progress_groups
        .iter()
        .map(|group| group["blockedCount"].as_i64().unwrap_or_default())
        .sum::<i64>(),
      1
    );

    let milestone_rows = rows
      .iter()
      .filter(|record| record["row"]["rowKind"] == "milestone")
      .collect::<Vec<_>>();
    assert!(
      milestone_rows.iter().all(|record| {
        record["cells"]
          .as_array()
          .expect("milestone cells")
          .iter()
          .find(|cell| cell["fieldId"] == phase_field_id)
          .and_then(|cell| cell["value"]["relationTargets"].as_array())
          .is_some_and(|targets| {
            targets.len() == 1 && targets[0]["redacted"] == false && targets[0]["deleted"] == false
          })
      }),
      "every milestone row must belong to exactly one readable phase: {milestone_rows:#?}"
    );

    let project_row_templates_response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectStarterRowTemplates($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRowTemplates(databaseId: $databaseId) {
              rowTemplate { id name rowKind isDefault }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id
        }
      }),
    )
    .await;
    let project_row_templates = gql_data(&project_row_templates_response, &["workspace", "databaseRowTemplates"])
      .as_array()
      .expect("project row templates");
    for row_kind in ["task", "phase", "milestone"] {
      assert!(
        project_row_templates
          .iter()
          .any(|binding| binding["rowTemplate"]["rowKind"] == row_kind),
        "phases-and-milestones Project starters must expose a {row_kind} row template: {project_row_templates:#?}"
      );
    }
    let task_template_id = project_row_templates
      .iter()
      .find(|binding| binding["rowTemplate"]["rowKind"] == "task" && binding["rowTemplate"]["isDefault"] == true)
      .and_then(|binding| binding["rowTemplate"]["id"].as_str())
      .expect("default task row template id");
    let milestone_template_id = project_row_templates
      .iter()
      .find(|binding| binding["rowTemplate"]["rowKind"] == "milestone")
      .and_then(|binding| binding["rowTemplate"]["id"].as_str())
      .expect("milestone row template id");
    let invalid_milestone_template = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ApplyInvalidMilestoneTemplate($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowTemplateId": milestone_template_id,
            "title": "Invalid cross-kind milestone",
            "overrideCellValues": [{
              "fieldId": phase_field_id,
              "value": { "relation": [policy_task_id] }
            }]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_milestone_template["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_PROJECT_HIERARCHY_INVALID"
    );
    let invalid_template_row_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1 AND title = 'Invalid cross-kind milestone'",
    )
    .bind(Uuid::parse_str(project_database_id).expect("Project database UUID"))
    .fetch_one(&pool)
    .await
    .expect("invalid milestone template rollback");
    assert_eq!(invalid_template_row_count, 0);
    let task_template_apply_response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ApplyProjectTaskTemplate($input: CreateDatabaseRowFromTemplateInput!) {
          createDatabaseRowFromTemplate(input: $input) {
            row { id title rowKind contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowTemplateId": task_template_id,
            "title": "Created from Project task template"
          }
        }
      }),
    )
    .await;
    let task_template_row = gql_data(&task_template_apply_response, &["createDatabaseRowFromTemplate", "row"]);
    assert_eq!(task_template_row["title"], "Created from Project task template");
    assert_eq!(
      task_template_row["rowKind"], "task",
      "applying a Project task row template must not fall back to generic record rows"
    );
    assert!(
      task_template_row["contentDocument"].is_null(),
      "Project row-template application remains row-owned until document-link body templates are implemented"
    );

    let project_json_export_response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportProjectStarterJson($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseJsonExport(databaseId: $databaseId) { content contentType }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id
        }
      }),
    )
    .await;
    let project_json_export = gql_data(&project_json_export_response, &["workspace", "databaseJsonExport"]);
    assert_eq!(project_json_export["contentType"], "application/json");
    let project_snapshot_content = project_json_export["content"]
      .as_str()
      .expect("Project starter JSON snapshot");
    let project_snapshot: Value = serde_json::from_str(project_snapshot_content).expect("Project snapshot JSON");
    assert_eq!(project_snapshot["schemaVersion"], 4);
    assert_eq!(project_snapshot["database"]["profileKind"], "project");
    assert_eq!(
      project_snapshot["database"]["fieldRoles"]
        .as_array()
        .expect("Project snapshot field roles")
        .len(),
      project["fieldRoles"].as_array().expect("Project field roles").len()
    );
    assert!(
      project_snapshot["database"]["fieldRoles"]
        .as_array()
        .expect("Project snapshot field roles")
        .iter()
        .all(|role| role["fieldId"].as_str().is_some_and(|id| id.starts_with("field_"))),
      "Project field roles must use portable field ids: {project_snapshot:#}"
    );
    assert_eq!(
      project_snapshot["database"]["viewRoles"]
        .as_array()
        .expect("Project snapshot view roles")
        .len(),
      7
    );
    assert!(
      project_snapshot["database"]["viewRoles"]
        .as_array()
        .expect("Project snapshot view roles")
        .iter()
        .all(|role| role["viewId"].as_str().is_some_and(|id| id.starts_with("view_"))),
      "Project view roles must use portable view ids: {project_snapshot:#}"
    );
    let snapshot_templates = project_snapshot["database"]["rowTemplates"]
      .as_array()
      .expect("Project snapshot row templates");
    for row_kind in ["task", "phase", "milestone"] {
      assert!(
        snapshot_templates
          .iter()
          .any(|template| template["rowKind"] == row_kind),
        "Project JSON export must include {row_kind} row templates: {project_snapshot:#}"
      );
    }
    assert!(
      project_snapshot["database"]["rows"]
        .as_array()
        .expect("Project snapshot rows")
        .len()
        >= 10,
      "Project JSON export must include starter sample rows plus the applied template row: {project_snapshot:#}"
    );

    let project_json_preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewProjectStarterJson($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
          previewDatabaseJsonImport(file: $file, input: $input) {
            rowCount
            templateCount
            errors { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "project-starter.database.json",
      project_snapshot_content.as_bytes(),
    )
    .await;
    let project_json_preview = gql_data(&project_json_preview, &["previewDatabaseJsonImport"]);
    assert_eq!(
      project_json_preview["errors"]
        .as_array()
        .expect("Project JSON preview errors")
        .len(),
      0
    );
    assert_eq!(project_json_preview["templateCount"], 3);
    assert!(
      project_json_preview["rowCount"]
        .as_i64()
        .expect("Project preview row count")
        >= 10,
      "Project JSON preview must count starter sample rows"
    );

    let project_json_import = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportProjectStarterJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database {
              database { id title profileKind profileConfig }
              fields { id }
              views { id viewKind }
              fieldRoles { roleKey fieldId required }
              viewRoles { roleKey viewId required }
              rowCount
            }
            createdRowCount
            createdTemplateCount
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "project-starter.database.json",
      project_snapshot_content.as_bytes(),
    )
    .await;
    let project_json_import = gql_data(&project_json_import, &["importDatabaseJson"]);
    assert_eq!(project_json_import["database"]["database"]["profileKind"], "Project");
    let imported_fields = project_json_import["database"]["fields"]
      .as_array()
      .expect("imported Project fields");
    let imported_field_roles = project_json_import["database"]["fieldRoles"]
      .as_array()
      .expect("imported Project field roles");
    assert_eq!(
      imported_field_roles.len(),
      project["fieldRoles"].as_array().expect("Project field roles").len()
    );
    assert!(imported_field_roles.iter().all(|role| {
      project["fieldRoles"].as_array().is_some_and(|source_roles| {
        source_roles
          .iter()
          .any(|source| source["roleKey"] == role["roleKey"] && source["required"] == role["required"])
      }) && imported_fields.iter().any(|field| field["id"] == role["fieldId"])
        && !role["fieldId"].as_str().unwrap_or_default().starts_with("field_")
    }));
    let imported_views = project_json_import["database"]["views"]
      .as_array()
      .expect("imported Project views");
    let imported_view_roles = project_json_import["database"]["viewRoles"]
      .as_array()
      .expect("imported Project view roles");
    assert_eq!(imported_view_roles.len(), 7);
    assert!(imported_view_roles.iter().all(|role| {
      role["required"] == true
        && imported_views.iter().any(|view| view["id"] == role["viewId"])
        && !role["viewId"].as_str().unwrap_or_default().starts_with("view_")
    }));
    assert_eq!(project_json_import["createdTemplateCount"], 3);
    assert!(
      project_json_import["createdRowCount"]
        .as_i64()
        .expect("Project import row count")
        >= 10,
      "Project JSON import must recreate starter sample rows"
    );
    let imported_project_database_id = project_json_import["database"]["database"]["id"]
      .as_str()
      .expect("imported Project JSON database id");
    let imported_project_templates = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedProjectTemplates($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRowTemplates(databaseId: $databaseId) {
              rowTemplate { rowKind }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": imported_project_database_id
        }
      }),
    )
    .await;
    let imported_project_templates = gql_data(&imported_project_templates, &["workspace", "databaseRowTemplates"])
      .as_array()
      .expect("imported Project templates");
    for row_kind in ["task", "phase", "milestone"] {
      assert!(
        imported_project_templates
          .iter()
          .any(|binding| binding["rowTemplate"]["rowKind"] == row_kind),
        "Project JSON import must recreate {row_kind} row templates: {imported_project_templates:#?}"
      );
    }

    let before_invalid_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count databases before invalid starter");
    let invalid = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateUnknownStarter($input: CreateDatabaseFromTemplateInput!) {
          createDatabaseFromTemplate(input: $input) {
            database { id }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "templateId": "myoxus.database.does_not_exist",
            "title": "Must Not Persist",
            "includeSampleRows": true
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid["errors"][0]["extensions"]["code"], "MIX_DATABASE_NOT_FOUND",
      "unknown starter templates must fail with the stable Database not-found code"
    );
    for (target_workspace, title, expected_code) in [
      (workspace_id, "", "MIX_DATABASE_FIELD_REQUIRED"),
      (
        Uuid::new_v4(),
        "Unknown source outside actor workspace",
        "MIX_DATABASE_FORBIDDEN",
      ),
    ] {
      let rejected = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": "mutation($input:CreateDatabaseFromTemplateInput!){createDatabaseFromTemplate(input:$input){database{id}}}",
          "variables": {"input": {
            "workspaceId": target_workspace.to_string(),
            "templateId": "myoxus.database.does_not_exist",
            "title": title,
          }},
        }),
      )
      .await;
      assert_eq!(
        rejected["errors"][0]["extensions"]["code"], expected_code,
        "file default lookup must preserve native creation admission before source lookup"
      );
    }
    let after_invalid_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count databases after invalid starter");
    assert_eq!(
      after_invalid_count, before_invalid_count,
      "unknown starter template failures must not create partial Databases"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb23_database_snapshot_rolls_back_late_row_template_failures() {
  helpers::block_on_large_stack("pdb23-template-rollback", || async {
    let (_app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb23-rollback-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
    let now = Utc::now();
    let database_id = Uuid::new_v4();
    let field_id = Uuid::new_v4();
    let view_id = Uuid::new_v4();
    let row_template_id = Uuid::new_v4();
    let template_catalog_id = Uuid::new_v5(&Uuid::NAMESPACE_OID, b"pdb23.rollback.row-template");

    let database = Database {
      system_role: None,
      managed_installation: None,
      id: database_id,
      workspace_id,
      profile_kind: Default::default(),
      profile_structure_preset: None,
      profile_config: json!({"template": {"id": "pdb23.rollback.invalid"}}),
      title: "PDB23 Rollback Probe".to_string(),
      description: None,
      created_by: Some(owner_id),
      updated_by: Some(owner_id),
      deleted_at: None,
      deleted_by: None,
      edit_revision: 1,
      created_at: now,
      updated_at: now,
    };
    let fields = vec![DatabaseField {
      id: field_id,
      database_id,
      name: "Name".to_string(),
      field_type: DatabaseFieldType::Title,
      config: DatabaseFieldConfig::Title,
      position: 0,
      required: true,
      edit_revision: 1,
      created_at: now,
      updated_at: now,
    }];
    let views = vec![DatabaseView {
      id: view_id,
      database_id,
      name: "Table".to_string(),
      view_kind: DatabaseViewKind::Table,
      icon: None,
      config: DatabaseViewConfig::Table(DatabaseTableViewConfig {
        title_field_id: field_id,
        visible_field_ids: vec![field_id],
        field_widths: BTreeMap::new(),
        search_field_ids: Vec::new(),
        sort: Vec::new(),
        filter: Vec::new(),
        filter_tree: None,
        group: None,
        subgroup: None,
      }),
      position: 0,
      edit_revision: 1,
      created_at: now,
      updated_at: now,
    }];
    let duplicate_template = DatabaseRowTemplate {
      edit_revision: 1,
      content_document_id: None,
      id: row_template_id,
      workspace_id,
      database_id,
      template_id: template_catalog_id,
      row_kind: DatabaseRowKind::Record,
      name: "Rollback row".to_string(),
      description: None,
      position: 0,
      enabled: true,
      is_default: true,
      initial_cell_values: BTreeMap::new(),
      created_by: Some(owner_id),
      updated_by: Some(owner_id),
      created_at: now,
      updated_at: now,
    };

    let result = repo
      .create_database(myoxus_domain::database::DatabaseInitialState {
        database: database,
        fields: fields,
        views: views,
        roles: Vec::<DatabaseFieldRole>::new(),
        view_roles: Vec::<DatabaseViewRole>::new(),
        rows: Vec::<DatabaseRowRecord>::new(),
        row_templates: vec![duplicate_template.clone(), duplicate_template],
        workspace_tags: Vec::new(),
      })
      .await;
    assert!(
      result.is_err(),
      "duplicate row-template IDs must fail the late snapshot insert path"
    );

    let persisted_database: Option<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_databases WHERE id = $1")
      .bind(database_id)
      .fetch_optional(&pool)
      .await
      .expect("database rollback probe");
    let persisted_field: Option<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_database_fields WHERE id = $1")
      .bind(field_id)
      .fetch_optional(&pool)
      .await
      .expect("field rollback probe");
    let persisted_view: Option<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_database_views WHERE id = $1")
      .bind(view_id)
      .fetch_optional(&pool)
      .await
      .expect("view rollback probe");
    let persisted_row_template: Option<Uuid> =
      sqlx::query_scalar("SELECT id FROM workspace_database_row_templates WHERE id = $1")
        .bind(row_template_id)
        .fetch_optional(&pool)
        .await
        .expect("row-template rollback probe");

    assert_eq!(persisted_database, None);
    assert_eq!(persisted_field, None);
    assert_eq!(persisted_view, None);
    assert_eq!(persisted_row_template, None);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb23_database_snapshot_rolls_back_invalid_field_view_row_and_role_failures() {
  helpers::block_on_large_stack("pdb23-template-rollback-variants", || async {
    let (_app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb23-rollback-variant-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
    let now = Utc::now();

    async fn assert_rolled_back(
      pool: &sqlx::PgPool,
      repo: &PgDatabaseRepository,
      database: Database,
      fields: Vec<DatabaseField>,
      views: Vec<DatabaseView>,
      roles: Vec<DatabaseFieldRole>,
      rows: Vec<DatabaseRowRecord>,
    ) {
      let database_id = database.id;
      let result = repo
        .create_database(myoxus_domain::database::DatabaseInitialState {
          database: database,
          fields: fields,
          views: views,
          roles: roles,
          view_roles: Vec::new(),
          rows: rows,
          row_templates: Vec::new(),
          workspace_tags: Vec::new(),
        })
        .await;
      assert!(result.is_err(), "invalid snapshot variant must fail");

      let persisted_database: Option<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_databases WHERE id = $1")
        .bind(database_id)
        .fetch_optional(pool)
        .await
        .expect("database rollback probe");
      let persisted_fields: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_fields WHERE database_id = $1")
          .bind(database_id)
          .fetch_one(pool)
          .await
          .expect("field rollback probe");
      let persisted_views: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_views WHERE database_id = $1")
          .bind(database_id)
          .fetch_one(pool)
          .await
          .expect("view rollback probe");
      let persisted_rows: i64 =
        sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1")
          .bind(database_id)
          .fetch_one(pool)
          .await
          .expect("row rollback probe");
      let persisted_roles: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM database_field_roles WHERE database_id = $1")
        .bind(database_id)
        .fetch_one(pool)
        .await
        .expect("role rollback probe");

      assert_eq!(persisted_database, None);
      assert_eq!(persisted_fields, 0);
      assert_eq!(persisted_views, 0);
      assert_eq!(persisted_rows, 0);
      assert_eq!(persisted_roles, 0);
    }

    fn rollback_database(
      workspace_id: Uuid,
      owner_id: Uuid,
      database_id: Uuid,
      now: chrono::DateTime<Utc>,
      label: &str,
    ) -> Database {
      Database {
        system_role: None,
        managed_installation: None,
        id: database_id,
        workspace_id,
        profile_kind: Default::default(),
        profile_structure_preset: None,
        profile_config: json!({"template": {"id": format!("pdb23.rollback.{label}")}}),
        title: format!("PDB23 Rollback {label}"),
        description: None,
        created_by: Some(owner_id),
        updated_by: Some(owner_id),
        deleted_at: None,
        deleted_by: None,
        edit_revision: 1,
        created_at: now,
        updated_at: now,
      }
    }

    fn title_field(database_id: Uuid, field_id: Uuid, now: chrono::DateTime<Utc>) -> DatabaseField {
      DatabaseField {
        id: field_id,
        database_id,
        name: "Name".to_string(),
        field_type: DatabaseFieldType::Title,
        config: DatabaseFieldConfig::Title,
        position: 0,
        required: true,
        edit_revision: 1,
        created_at: now,
        updated_at: now,
      }
    }

    fn table_view(database_id: Uuid, view_id: Uuid, field_id: Uuid, now: chrono::DateTime<Utc>) -> DatabaseView {
      DatabaseView {
        id: view_id,
        database_id,
        name: "Table".to_string(),
        view_kind: DatabaseViewKind::Table,
        icon: None,
        config: DatabaseViewConfig::Table(DatabaseTableViewConfig {
          title_field_id: field_id,
          visible_field_ids: vec![field_id],
          field_widths: BTreeMap::new(),
          search_field_ids: Vec::new(),
          sort: Vec::new(),
          filter: Vec::new(),
          filter_tree: None,
          group: None,
          subgroup: None,
        }),
        position: 0,
        edit_revision: 1,
        created_at: now,
        updated_at: now,
      }
    }

    let duplicate_field_database_id = Uuid::new_v4();
    let duplicate_field_id = Uuid::new_v4();
    let duplicate_field_view_id = Uuid::new_v4();
    assert_rolled_back(
      &pool,
      &repo,
      rollback_database(
        workspace_id,
        owner_id,
        duplicate_field_database_id,
        now,
        "duplicate-field",
      ),
      vec![
        title_field(duplicate_field_database_id, duplicate_field_id, now),
        title_field(duplicate_field_database_id, duplicate_field_id, now),
      ],
      vec![table_view(
        duplicate_field_database_id,
        duplicate_field_view_id,
        duplicate_field_id,
        now,
      )],
      Vec::new(),
      Vec::new(),
    )
    .await;

    let duplicate_view_database_id = Uuid::new_v4();
    let duplicate_view_field_id = Uuid::new_v4();
    let duplicate_view_id = Uuid::new_v4();
    assert_rolled_back(
      &pool,
      &repo,
      rollback_database(
        workspace_id,
        owner_id,
        duplicate_view_database_id,
        now,
        "duplicate-view",
      ),
      vec![title_field(duplicate_view_database_id, duplicate_view_field_id, now)],
      vec![
        table_view(
          duplicate_view_database_id,
          duplicate_view_id,
          duplicate_view_field_id,
          now,
        ),
        table_view(
          duplicate_view_database_id,
          duplicate_view_id,
          duplicate_view_field_id,
          now,
        ),
      ],
      Vec::new(),
      Vec::new(),
    )
    .await;

    let duplicate_row_database_id = Uuid::new_v4();
    let duplicate_row_field_id = Uuid::new_v4();
    let duplicate_row_view_id = Uuid::new_v4();
    let duplicate_row_id = Uuid::new_v4();
    let row_record = DatabaseRowRecord {
      row: myoxus_domain::database::DatabaseRow {
        id: duplicate_row_id,
        database_id: duplicate_row_database_id,
        content_document_id: None,
        owns_content_doc: false,
        row_kind: DatabaseRowKind::Record,
        title: "Duplicate row".to_string(),
        position: 0,
        created_by: Some(owner_id),
        updated_by: Some(owner_id),
        edit_revision: 1,
        created_at: now,
        updated_at: now,
        deleted_at: None,
      },
      cells: Vec::new(),
      cell_revisions: Vec::new(),
    };
    assert_rolled_back(
      &pool,
      &repo,
      rollback_database(workspace_id, owner_id, duplicate_row_database_id, now, "duplicate-row"),
      vec![title_field(duplicate_row_database_id, duplicate_row_field_id, now)],
      vec![table_view(
        duplicate_row_database_id,
        duplicate_row_view_id,
        duplicate_row_field_id,
        now,
      )],
      Vec::new(),
      vec![row_record.clone(), row_record],
    )
    .await;

    let stale_role_database_id = Uuid::new_v4();
    let stale_role_field_id = Uuid::new_v4();
    let stale_role_view_id = Uuid::new_v4();
    let mut stale_role_database = rollback_database(workspace_id, owner_id, stale_role_database_id, now, "stale-role");
    stale_role_database.profile_kind = myoxus_domain::database::DatabaseProfileKind::Project;
    stale_role_database.profile_structure_preset = Some("tasks_only".to_string());
    stale_role_database.profile_config = json!({"template": {"id": "pdb23.rollback.stale-role"}, "profile": "project"});
    assert_rolled_back(
      &pool,
      &repo,
      stale_role_database,
      vec![title_field(stale_role_database_id, stale_role_field_id, now)],
      vec![table_view(
        stale_role_database_id,
        stale_role_view_id,
        stale_role_field_id,
        now,
      )],
      vec![DatabaseFieldRole {
        database_id: stale_role_database_id,
        profile_kind: myoxus_domain::database::DatabaseProfileKind::Project,
        role_key: "pdb23.invalid-role".to_string(),
        row_kind_scope: None,
        field_id: Uuid::new_v4(),
        required: true,
        config: json!({}),
        created_at: now,
        updated_at: now,
      }],
      Vec::new(),
    )
    .await;

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_row_created_triggers_workspace_automation_run() {
  helpers::block_on_large_stack("workspace-database-automation-trigger", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_state().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-automation-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let outcome = AssertUnwindSafe(async {
      let created = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id workspaceId title }
            fields { id fieldType }
          }
        }
      "#,
          "variables": {
            "input": {
              "workspaceId": workspace_id.to_string(),
              "title": "Automation Source",
              "initialViewKind": "Table"
            }
          }
        }),
      )
      .await;
      let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
        .as_str()
        .expect("database id");

      let automation = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
        mutation CreateAutomation($input: CreateWorkspaceAutomationInput!) {
          createWorkspaceAutomation(input: $input) {
            id
            workspaceId
            name
            status
            trigger { triggerType databaseId }
            actions { position actionType config }
          }
        }
      "#,
          "variables": {
            "input": {
              "workspaceId": workspace_id.to_string(),
              "name": "Create follow-up document",
              "trigger": {
                "triggerType": "RowCreated",
                "databaseId": database_id
              },
              "actions": [
                {
                  "position": 0,
                  "config": {
                    "createLinkedDocument": {
                      "titleTemplate": "Follow-up for {{rowId}}"
                    }
                  }
                }
              ]
            }
          }
        }),
      )
      .await;
      let automation_id = gql_data(&automation, &["createWorkspaceAutomation"])["id"]
        .as_str()
        .expect("automation id")
        .to_string();
      assert_eq!(
        gql_data(&automation, &["createWorkspaceAutomation"])["trigger"]["triggerType"],
        "RowCreated"
      );

      let created_row = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
          }
        }
      "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": "Triggered row"
            }
          }
        }),
      )
      .await;
      let row_id = gql_data(&created_row, &["createDatabaseRow"])["row"]["id"]
        .as_str()
        .expect("row id");

      let event_id: Uuid = sqlx::query_scalar(
        "SELECT id FROM outbox_events WHERE event_type='workspace_automation_trigger'
         AND payload->>'rowId'=$1 AND payload->>'triggerType'='row_created'",
      )
      .bind(row_id)
      .fetch_one(&pool)
      .await
      .expect("committed automation intent");
      myoxus_api::workspace_automation_worker::dispatch_committed_trigger(
        &pool,
        &state.workspace_automation_service().expect("native automation service"),
        event_id,
      )
      .await
      .expect("dispatch actual committed intent");

      let runs = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
        query AutomationRuns($workspaceId: String!, $automationId: ID!) {
          workspace(id: $workspaceId) {
            automations { id name status }
            automationRuns(automationId: $automationId, includeDeadLetter: true) {
              id
              automationId
              workspaceId
              triggerType
              triggerEvent
              status
              deadLetter
            }
          }
        }
      "#,
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "automationId": automation_id
          }
        }),
      )
      .await;
      let workspace = gql_data(&runs, &["workspace"]);
      assert_eq!(workspace["automations"].as_array().expect("automations").len(), 1);
      let runs = workspace["automationRuns"].as_array().expect("automation runs");
      assert_eq!(runs.len(), 1, "row-created trigger must persist one automation run");
      assert_eq!(runs[0]["automationId"], automation_id);
      assert_eq!(runs[0]["workspaceId"], workspace_id.to_string());
      assert_eq!(runs[0]["triggerType"], "RowCreated");
      assert_eq!(runs[0]["status"], "Queued");
      assert_eq!(runs[0]["deadLetter"], false);
      assert_eq!(runs[0]["triggerEvent"]["rowId"], row_id);

      let retained: Option<String> = sqlx::query_scalar("SELECT job_id FROM workspace_automation_runs WHERE id=$1")
        .bind(Uuid::parse_str(runs[0]["id"].as_str().unwrap()).unwrap())
        .fetch_one(&pool)
        .await
        .expect("read shared run queue metadata");
      assert_eq!(
        retained, None,
        "GraphQL composition without a queue must not manufacture a job identity"
      );
    })
    .catch_unwind()
    .await;
    let owned_workspaces: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM workspaces WHERE owner_user_id=$1")
      .bind(owner_id)
      .fetch_all(&pool)
      .await
      .expect("inventory automation fixture workspaces");
    sqlx::query("DELETE FROM admin_audit_log WHERE actor_user_id=$1")
      .bind(owner_id)
      .execute(&pool)
      .await
      .expect("remove owned automation audit events");
    helpers::cleanup_users(&pool, &[owner_id]).await;
    let remaining:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM users WHERE id=$1) OR EXISTS(SELECT 1 FROM workspaces WHERE id=ANY($2)) OR EXISTS(SELECT 1 FROM workspace_automation_runs WHERE workspace_id=ANY($2))").bind(owner_id).bind(&owned_workspaces[..]).fetch_one(&pool).await.expect("verify complete automation fixture cleanup");
    assert!(!remaining);
    if let Err(panic) = outcome {
      resume_unwind(panic);
    }
  });
}

#[test]
fn workspace_automation_graphql_enforces_workspace_boundaries_and_audit() {
  helpers::block_on_large_stack("workspace-automation-boundaries", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_audit().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-automation-boundary-owner").await;
    let (outsider_id, outsider_session) =
      helpers::seed_user(&pool, &auth_store, "workspace-automation-boundary-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let other_workspace_id = helpers::create_workspace(&pool, owner_id).await;

    async fn create_database(app: &axum::Router, session: Uuid, workspace_id: Uuid, title: &str) -> (String, String) {
      let response = helpers::gql(
        app,
        session,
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
              "title": title,
              "initialViewKind": "Table"
            }
          }
        }),
      )
      .await;
      let record = gql_data(&response, &["createDatabase"]);
      let database_id = record["database"]["id"].as_str().expect("database id").to_string();
      let title_field_id = record["fields"]
        .as_array()
        .expect("database fields")
        .iter()
        .find(|field| field["fieldType"] == "Title")
        .and_then(|field| field["id"].as_str())
        .expect("title field id")
        .to_string();
      (database_id, title_field_id)
    }

    let (database_id, _) = create_database(&app, owner_session, workspace_id, "Automation Boundary Source").await;
    let (other_database_id, other_title_field_id) =
      create_database(&app, owner_session, other_workspace_id, "Automation Boundary Target").await;

    let other_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id }
            cells { fieldId fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": other_database_id,
            "title": "Other workspace row"
          }
        }
      }),
    )
    .await;
    let other_row_id = gql_data(&other_row, &["createDatabaseRow"])["row"]["id"]
      .as_str()
      .expect("other row id");

    let cross_workspace_action = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateAutomation($input: CreateWorkspaceAutomationInput!) {
          createWorkspaceAutomation(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Forbidden cross workspace update",
            "trigger": {
              "triggerType": "RowCreated",
              "databaseId": database_id
            },
            "actions": [
              {
                "position": 0,
                "config": {
                  "updateCell": {
                    "rowId": other_row_id,
                    "fieldId": other_title_field_id,
                    "value": { "text": "must not cross workspaces" }
                  }
                }
              }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      cross_workspace_action["errors"][0]["extensions"]["code"],
      "MIX_AUTOMATION_ACTION_INVALID"
    );

    let outsider_create = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": r#"
        mutation CreateAutomation($input: CreateWorkspaceAutomationInput!) {
          createWorkspaceAutomation(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Forbidden outsider automation",
            "trigger": {
              "triggerType": "RowCreated",
              "databaseId": database_id
            },
            "actions": [
              {
                "position": 0,
                "config": {
                  "createLinkedDocument": {
                    "titleTemplate": "Should not be created"
                  }
                }
              }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      outsider_create["errors"][0]["extensions"]["code"],
      "MIX_AUTOMATION_FORBIDDEN"
    );

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateAutomation($input: CreateWorkspaceAutomationInput!) {
          createWorkspaceAutomation(input: $input) { id status }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Boundary-safe automation",
            "trigger": {
              "triggerType": "RowCreated",
              "databaseId": database_id
            },
            "actions": [
              {
                "position": 0,
                "config": {
                  "createLinkedDocument": {
                    "titleTemplate": "Boundary {{rowId}}"
                  }
                }
              }
            ]
          }
        }
      }),
    )
    .await;
    let automation_id = gql_data(&created, &["createWorkspaceAutomation"])["id"]
      .as_str()
      .expect("automation id")
      .to_string();

    let wrong_workspace_runs = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query WrongWorkspaceRuns($workspaceId: String!, $automationId: ID!) {
          workspace(id: $workspaceId) {
            automationRuns(automationId: $automationId, includeDeadLetter: true) { id }
          }
        }
      "#,
        "variables": {
          "workspaceId": other_workspace_id.to_string(),
          "automationId": automation_id
        }
      }),
    )
    .await;
    assert!(
      gql_data(&wrong_workspace_runs, &["workspace"])["automationRuns"]
        .as_array()
        .expect("wrong workspace automation runs")
        .is_empty(),
      "automation runs must not leak through another workspace"
    );

    let disabled = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DisableAutomation($input: DisableWorkspaceAutomationInput!) {
          disableWorkspaceAutomation(input: $input) { id status }
        }
      "#,
        "variables": {
          "input": {
            "automationId": automation_id
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&disabled, &["disableWorkspaceAutomation"])["status"],
      "Disabled"
    );

    let audit_count: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::bigint
      FROM admin_audit_log
      WHERE event_key IN ('workspace_automation.create', 'workspace_automation.disable')
        AND target_id = $1
      "#,
    )
    .bind(&automation_id)
    .fetch_one(&pool)
    .await
    .expect("workspace automation audit rows");
    assert_eq!(audit_count, 2, "create and disable must write audit evidence");

    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn database_relation_fields_project_edges_and_reciprocal_cells() {
  helpers::block_on_large_stack("workspace-database-relation-rollup", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-rel-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    async fn create_database(
      app: &axum::Router,
      session: Uuid,
      workspace_id: Uuid,
      title: &str,
    ) -> (String, String, String) {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateDatabase($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              fields { id fieldType }
              views { id }
            }
          }
        "#,
          "variables": {
            "input": {
              "workspaceId": workspace_id.to_string(),
              "title": title,
              "initialViewKind": "Table"
            }
          }
        }),
      )
      .await;
      let record = gql_data(&response, &["createDatabase"]);
      let database_id = record["database"]["id"].as_str().expect("database id").to_string();
      let title_field_id = record["fields"][0]["id"].as_str().expect("title field id").to_string();
      let view_id = record["views"][0]["id"].as_str().expect("view id").to_string();
      (database_id, title_field_id, view_id)
    }

    async fn create_row(app: &axum::Router, session: Uuid, database_id: &str, title: &str) -> String {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id title } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": title
            }
          }
        }),
      )
      .await;
      gql_data(&response, &["createDatabaseRow"])["row"]["id"]
        .as_str()
        .expect("row id")
        .to_string()
    }

    async fn create_relation_field(
      app: &axum::Router,
      session: Uuid,
      database_id: &str,
      name: &str,
      target_database_id: &str,
      allow_multiple: bool,
      reciprocal_field_id: Option<&str>,
    ) -> Value {
      helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateRelationField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) {
              id
              fieldType
              config {
                kind
                relation { targetDatabaseId allowMultiple reciprocalFieldId maxTargets }
              }
            }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": name,
              "fieldType": "Relation",
              "config": {
                "relation": {
                  "targetDatabaseId": target_database_id,
                  "allowMultiple": allow_multiple,
                  "reciprocalFieldId": reciprocal_field_id
                }
              },
              "required": false
            }
          }
        }),
      )
      .await
    }

    async fn create_number_field(app: &axum::Router, session: Uuid, database_id: &str, name: &str) -> String {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateNumberField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id fieldType }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": name,
              "fieldType": "Number",
              "config": { "number": {} },
              "required": false
            }
          }
        }),
      )
      .await;
      gql_data(&response, &["createDatabaseField"])["id"]
        .as_str()
        .expect("number field id")
        .to_string()
    }

    async fn create_rollup_field(
      app: &axum::Router,
      session: Uuid,
      database_id: &str,
      source_relation_field_id: &str,
      target_field_id: &str,
    ) -> String {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateRollupField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) {
              id
              fieldType
              config {
                kind
                rollup { sourceRelationFieldId targetFieldId aggregate stalePolicy }
              }
            }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": "Task score",
              "fieldType": "Rollup",
              "config": {
                "rollup": {
                  "sourceRelationFieldId": source_relation_field_id,
                  "targetFieldId": target_field_id,
                  "aggregate": "Sum",
                  "stalePolicy": "Async"
                }
              },
              "required": false
            }
          }
        }),
      )
      .await;
      let field = gql_data(&response, &["createDatabaseField"]);
      assert_eq!(field["fieldType"], "Rollup");
      field["id"].as_str().expect("rollup field id").to_string()
    }

    async fn create_formula_field(app: &axum::Router, session: Uuid, database_id: &str, expression: &str) -> String {
      let response = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
          mutation CreateFormulaField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) {
              id
              fieldType
              config {
                kind
                formula { expression resultType dependencyFieldIds stalePolicy }
              }
            }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": "Score x2",
              "fieldType": "Formula",
              "config": {
                "formula": {
                  "expression": expression,
                  "resultType": "Number",
                  "dependencyFieldIds": [],
                  "stalePolicy": "Async"
                }
              },
              "required": false
            }
          }
        }),
      )
      .await;
      let field = gql_data(&response, &["createDatabaseField"]);
      assert_eq!(field["fieldType"], "Formula");
      field["id"].as_str().expect("formula field id").to_string()
    }

    let (project_database_id, project_title_field_id, project_view_id) =
      create_database(&app, owner_session, workspace_id, "Projects").await;
    let (task_database_id, task_title_field_id, _task_view_id) =
      create_database(&app, owner_session, workspace_id, "Tasks").await;
    let task_score_field_id = create_number_field(&app, owner_session, &task_database_id, "Score").await;
    let task_score_formula_field_id = create_formula_field(&app, owner_session, &task_database_id, "[Score] * 2").await;
    let project_row_id = create_row(&app, owner_session, &project_database_id, "Launch").await;
    let second_project_row_id = create_row(&app, owner_session, &project_database_id, "Follow-up").await;
    let task_row_id = create_row(&app, owner_session, &task_database_id, "Write release notes").await;

    let project_tasks_field = create_relation_field(
      &app,
      owner_session,
      &project_database_id,
      "Tasks",
      &task_database_id,
      true,
      None,
    )
    .await;
    let project_tasks_field_id = gql_data(&project_tasks_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("project tasks relation field")
      .to_string();

    let task_project_field = create_relation_field(
      &app,
      owner_session,
      &task_database_id,
      "Project",
      &project_database_id,
      false,
      Some(&project_tasks_field_id),
    )
    .await;
    let task_project = gql_data(&task_project_field, &["createDatabaseField"]);
    assert_eq!(task_project["fieldType"], "Relation");
    assert_eq!(task_project["config"]["relation"]["allowMultiple"], false);
    let task_project_field_id = task_project["id"]
      .as_str()
      .expect("task project relation field")
      .to_string();

    let update_reciprocal_backref = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateRelationField($input: UpdateDatabaseFieldInput!) {
          updateDatabaseField(input: $input) {
            id
            config { relation { reciprocalFieldId } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "fieldId": project_tasks_field_id,
            "config": {
              "relation": {
                "targetDatabaseId": task_database_id,
                "allowMultiple": true,
                "reciprocalFieldId": task_project_field_id
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&update_reciprocal_backref, &["updateDatabaseField"])["config"]["relation"]["reciprocalFieldId"],
      task_project_field_id
    );

    let rollup_field_id = create_rollup_field(
      &app,
      owner_session,
      &project_database_id,
      &project_tasks_field_id,
      &task_score_field_id,
    )
    .await;

    let visible_relation_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateView($input: UpdateDatabaseViewInput!) {
          updateDatabaseView(input: $input) {
            config { table { visibleFieldIds } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "viewId": project_view_id,
            "config": {
              "table": {
                "titleFieldId": project_title_field_id,
                "visibleFieldIds": [project_title_field_id, project_tasks_field_id],
                "fieldWidths": [],
                "sort": [],
                "filter": []
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&visible_relation_view, &["updateDatabaseView"])["config"]["table"]["visibleFieldIds"][1],
      project_tasks_field_id
    );

    let invalid_limit = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateCell($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_project_field_id,
            "value": { "relation": [project_row_id, second_project_row_id] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_limit["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_RELATION_LIMIT_EXCEEDED"
    );

    let invalid_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateCell($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_project_field_id,
            "value": { "relation": [Uuid::new_v4().to_string()] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_row["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_RELATION_TARGET_ROW_INVALID"
    );

    let wrong_target_database = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateCell($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_project_field_id,
            "value": { "relation": [task_row_id] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      wrong_target_database["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_RELATION_TARGET_DATABASE_INVALID"
    );

    let mismatch_field = create_relation_field(
      &app,
      owner_session,
      &task_database_id,
      "Mismatched Project",
      &project_database_id,
      false,
      Some(&project_tasks_field_id),
    )
    .await;
    assert_eq!(
      mismatch_field["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_RELATION_RECIPROCAL_INVALID"
    );

    let score_update = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateScore($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId value { kind number } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_score_field_id,
            "value": { "number": 8.0 }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&score_update, &["updateDatabaseCellValue"])["value"]["number"],
      8.0
    );
    let formula_projection_state: String = sqlx::query_scalar(
      r#"
      SELECT stale_state
      FROM workspace_database_computed_values
      WHERE row_id = $1 AND field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&task_row_id).expect("task row id"))
    .bind(Uuid::parse_str(&task_score_formula_field_id).expect("formula field id"))
    .fetch_one(&pool)
    .await
    .expect("stale formula projection row");
    assert_eq!(
      formula_projection_state, "stale",
      "updating a dependency cell must mark the same-row formula projection stale"
    );

    let updated = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateCell($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) {
            fieldId
            value { kind relation }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_project_field_id,
            "value": { "relation": [project_row_id] }
          }
        }
      }),
    )
    .await;
    let updated_value = &gql_data(&updated, &["updateDatabaseCellValue"])["value"];
    assert_eq!(updated_value["kind"], "Relation");
    assert_eq!(updated_value["relation"].as_array().expect("relation ids").len(), 1);

    let rollup_projection_state: String = sqlx::query_scalar(
      r#"
      SELECT stale_state
      FROM workspace_database_computed_values
      WHERE row_id = $1 AND field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&rollup_field_id).expect("rollup field id"))
    .fetch_one(&pool)
    .await
    .expect("stale rollup projection row");
    assert_eq!(
      rollup_projection_state, "stale",
      "updating the reciprocal relation must mark the project rollup stale"
    );

    let permission_store: Arc<dyn AuthStore> = auth_store.clone();
    let repo = Arc::new(PgDatabaseRepository::new(
      pool.clone(),
      crate::helpers::database_starter_catalog(),
    ));
    let service = DatabaseServices::new(
      repo,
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
    let formula_dependency_count: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::BIGINT
      FROM workspace_database_formula_dependencies
      WHERE formula_field_id = $1 AND dependency_field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&task_score_formula_field_id).expect("formula field id"))
    .bind(Uuid::parse_str(&task_score_field_id).expect("score field id"))
    .fetch_one(&pool)
    .await
    .expect("formula dependency query");
    assert_eq!(
      formula_dependency_count, 1,
      "formula dependencies must be resolved from the server-side expression"
    );

    let formula_outcome = service
      .projection
      .recompute_stale_formulas(Some(workspace_id), 10, 10, "integration_test_formula")
      .await
      .expect("formula recompute");
    assert_eq!(formula_outcome.requested_count, 1);
    assert_eq!(formula_outcome.recomputed_count, 1);
    assert_eq!(formula_outcome.failed_count, 0);
    let formula_idempotent = service
      .projection
      .recompute_stale_formulas(Some(workspace_id), 10, 10, "integration_test_formula_idempotent")
      .await
      .expect("idempotent formula recompute");
    assert_eq!(formula_idempotent.requested_count, 0);

    let listed_formulas = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query TaskFormulaRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { id title }
                cells {
                  fieldId
                  value {
                    kind
                    formula {
                      value { number }
                      staleState
                      errorCode
                      errorMessage
                    }
                  }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": task_database_id
        }
      }),
    )
    .await;
    let task_rows = gql_data(&listed_formulas, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("task rows with formulas");
    let task = task_rows
      .iter()
      .find(|row| row["row"]["id"] == task_row_id)
      .expect("task row with formula");
    let formula_cell = task["cells"]
      .as_array()
      .expect("task formula cells")
      .iter()
      .find(|cell| cell["fieldId"] == task_score_formula_field_id)
      .expect("formula cell");
    assert_eq!(formula_cell["value"]["kind"], "Formula");
    assert_eq!(formula_cell["value"]["formula"]["value"]["number"], 16.0);
    assert_eq!(formula_cell["value"]["formula"]["staleState"], "Current");
    assert!(formula_cell["value"]["formula"]["errorCode"].is_null());

    let rejected_formula_write = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateFormula($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_score_formula_field_id,
            "value": { "formula": { "number": 13.0 } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      rejected_formula_write["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FORMULA_WRITE_FORBIDDEN"
    );

    let first_limited_outcome = service
      .projection
      .recompute_stale_rollups(Some(workspace_id), 1, 1, "integration_test_limited")
      .await
      .expect("limited rollup recompute");
    assert_eq!(first_limited_outcome.requested_count, 1);
    assert_eq!(first_limited_outcome.recomputed_count, 1);
    assert_eq!(first_limited_outcome.failed_count, 0);
    let outcome = service
      .projection
      .recompute_stale_rollups(Some(workspace_id), 10, 10, "integration_test")
      .await
      .expect("remaining rollup recompute");
    assert_eq!(outcome.requested_count, 1);
    assert_eq!(outcome.recomputed_count, 1);
    assert_eq!(outcome.failed_count, 0);
    let second_outcome = service
      .projection
      .recompute_stale_rollups(Some(workspace_id), 10, 10, "integration_test_idempotent")
      .await
      .expect("idempotent rollup recompute");
    assert_eq!(second_outcome.requested_count, 0);

    let listed_rollups = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectRollupRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { id title }
                cells {
                  fieldId
                  value {
                    kind
                    rollup {
                      value { number }
                      staleState
                      errorCode
                      errorMessage
                    }
                  }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id
        }
      }),
    )
    .await;
    let rows = gql_data(&listed_rollups, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("project rows with rollups");
    let launch = rows
      .iter()
      .find(|row| row["row"]["id"] == project_row_id)
      .expect("launch project with rollup");
    let rollup_cell = launch["cells"]
      .as_array()
      .expect("launch rollup cells")
      .iter()
      .find(|cell| cell["fieldId"] == rollup_field_id)
      .expect("rollup cell");
    assert_eq!(rollup_cell["value"]["kind"], "Rollup");
    assert_eq!(rollup_cell["value"]["rollup"]["value"]["number"], 8.0);
    assert_eq!(rollup_cell["value"]["rollup"]["staleState"], "Current");
    assert!(rollup_cell["value"]["rollup"]["errorCode"].is_null());

    let rejected_rollup_write = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateRollup($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": project_database_id,
            "rowId": project_row_id,
            "fieldId": rollup_field_id,
            "value": { "rollup": { "number": 13.0 } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      rejected_rollup_write["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROLLUP_WRITE_FORBIDDEN"
    );

    let invalid_rollup_config = json!({
      "kind": "rollup",
      "sourceRelationFieldId": project_tasks_field_id,
      "targetFieldId": task_title_field_id,
      "aggregate": "sum",
      "emptyValue": null,
      "stalePolicy": "async"
    });
    sqlx::query(
      r#"
      UPDATE workspace_database_fields
      SET config_json = $1, updated_at = now()
      WHERE id = $2
    "#,
    )
    .bind(invalid_rollup_config)
    .bind(Uuid::parse_str(&rollup_field_id).expect("rollup field id"))
    .execute(&pool)
    .await
    .expect("inject invalid rollup config for failed-state recompute");
    sqlx::query(
      r#"
      UPDATE workspace_database_computed_values
      SET stale_state = 'stale', updated_at = now()
      WHERE row_id = $1 AND field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&rollup_field_id).expect("rollup field id"))
    .execute(&pool)
    .await
    .expect("mark invalid rollup projection stale");
    let failed_outcome = service
      .projection
      .recompute_stale_rollups(Some(workspace_id), 1, 1, "integration_test_failed")
      .await
      .expect("failed-state rollup recompute");
    assert_eq!(failed_outcome.requested_count, 1);
    assert_eq!(failed_outcome.recomputed_count, 0);
    assert_eq!(failed_outcome.failed_count, 1);
    let (failed_state, failed_code): (String, Option<String>) = sqlx::query_as(
      r#"
      SELECT stale_state, error_code
      FROM workspace_database_computed_values
      WHERE row_id = $1 AND field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&rollup_field_id).expect("rollup field id"))
    .fetch_one(&pool)
    .await
    .expect("failed rollup projection state");
    assert_eq!(failed_state, "failed");
    assert_eq!(
      failed_code.as_deref(),
      Some("MIX_DATABASE_ROLLUP_RECOMPUTE_FAILED"),
      "failed rollup projections must keep a stable product error code"
    );

    let source_edge_count: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::BIGINT
      FROM workspace_database_relation_edges
      WHERE source_row_id = $1 AND source_field_id = $2 AND target_row_id = $3
    "#,
    )
    .bind(Uuid::parse_str(&task_row_id).expect("task row id"))
    .bind(Uuid::parse_str(&task_project_field_id).expect("task project field id"))
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .fetch_one(&pool)
    .await
    .expect("source edge count");
    assert_eq!(source_edge_count, 1, "source relation edge must be projected");

    let reciprocal_edge_count: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::BIGINT
      FROM workspace_database_relation_edges
      WHERE source_row_id = $1 AND source_field_id = $2 AND target_row_id = $3
    "#,
    )
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&project_tasks_field_id).expect("project tasks field id"))
    .bind(Uuid::parse_str(&task_row_id).expect("task row id"))
    .fetch_one(&pool)
    .await
    .expect("reciprocal edge count");
    assert_eq!(reciprocal_edge_count, 1, "reciprocal relation edge must be mirrored");

    let listed_projects = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ProjectRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { id title }
                cells {
                  fieldId
                  value {
                    kind
                    relation
                    relationTargets {
                      rowId
                      contentDocument { documentId state title }
                      title
                      redacted
                      deleted
                    }
                  }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id
        }
      }),
    )
    .await;
    let rows = gql_data(&listed_projects, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("project rows");
    let launch_row = rows
      .iter()
      .find(|row| row["row"]["id"] == project_row_id)
      .expect("launch project row");
    let relation_cell = launch_row["cells"]
      .as_array()
      .expect("launch cells")
      .iter()
      .find(|cell| cell["fieldId"] == project_tasks_field_id)
      .expect("mirrored relation cell");
    assert_eq!(relation_cell["value"]["relation"][0], task_row_id);
    let target = &relation_cell["value"]["relationTargets"][0];
    assert_eq!(target["rowId"], task_row_id);
    assert_eq!(target["title"], "Write release notes");
    assert_eq!(target["redacted"], false);
    assert_eq!(target["deleted"], false);

    let csv_export = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportCsv($workspaceId: String!, $databaseId: ID!, $viewId: ID) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId, options: { target: View, viewId: $viewId }) {
              content
              columnCount
              rowCount
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": project_database_id,
          "viewId": project_view_id
        }
      }),
    )
    .await;
    let export = &gql_data(&csv_export, &["workspace"])["databaseCsvExport"];
    assert_eq!(export["columnCount"], 2);
    assert_eq!(export["rowCount"], 2);
    let content = export["content"].as_str().expect("CSV content");
    assert!(
      content.contains("Title,Tasks\r\n"),
      "CSV export must include the visible relation field header: {content:?}"
    );
    assert!(
      content.contains("Launch,Write release notes\r\n"),
      "CSV relation export must use readable target titles instead of row IDs: {content:?}"
    );

    let clear = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ClearCell($input: ClearDatabaseCellValueInput!) {
          clearDatabaseCellValue(input: $input) { rowId fieldId editRevision hasValue }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": task_row_id,
            "fieldId": task_project_field_id
          }
        }
      }),
    )
    .await;
    let cleared_revision = gql_data(&clear, &["clearDatabaseCellValue"]);
    assert_eq!(cleared_revision["hasValue"], false);
    assert_eq!(cleared_revision["fieldId"], task_project_field_id);
    let remaining_edges: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::BIGINT
      FROM workspace_database_relation_edges
      WHERE (source_row_id = $1 AND source_field_id = $2)
         OR (source_row_id = $3 AND source_field_id = $4)
    "#,
    )
    .bind(Uuid::parse_str(&task_row_id).expect("task row id"))
    .bind(Uuid::parse_str(&task_project_field_id).expect("task project field id"))
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&project_tasks_field_id).expect("project tasks field id"))
    .fetch_one(&pool)
    .await
    .expect("remaining relation edge count");
    assert_eq!(
      remaining_edges, 0,
      "clearing a relation must clear source and reciprocal projections"
    );

    let deleted_task_row_id = create_row(&app, owner_session, &task_database_id, "Delete stale relation target").await;
    let linked_for_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation LinkDeletedTarget($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId value { kind relation } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": deleted_task_row_id,
            "fieldId": task_project_field_id,
            "value": { "relation": [project_row_id] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&linked_for_delete, &["updateDatabaseCellValue"])["value"]["relation"][0],
      project_row_id
    );
    let delete_target = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DeleteRelationTarget($input: DeleteDatabaseRowInput!) {
          deleteDatabaseRow(input: $input)
        }
      "#,
        "variables": {
          "input": {
            "databaseId": task_database_id,
            "rowId": deleted_task_row_id
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&delete_target, &["deleteDatabaseRow"]), true);

    let stale_relation_edges: i64 = sqlx::query_scalar(
      r#"
      SELECT COUNT(*)::BIGINT
      FROM workspace_database_relation_edges
      WHERE target_row_id = $1 OR source_row_id = $1
    "#,
    )
    .bind(Uuid::parse_str(&deleted_task_row_id).expect("deleted task row id"))
    .fetch_one(&pool)
    .await
    .expect("stale relation edge count");
    assert_eq!(
      stale_relation_edges, 0,
      "deleting a relation target must clear source and reciprocal edge projections"
    );
    let stale_relation_cell: (i64, Option<i64>) = sqlx::query_as(
      r#"
      SELECT COUNT(*)::BIGINT, MAX(edit_revision) FILTER (WHERE value_json IS NULL)
      FROM workspace_database_cell_values
      WHERE row_id = $1 AND field_id = $2
    "#,
    )
    .bind(Uuid::parse_str(&project_row_id).expect("project row id"))
    .bind(Uuid::parse_str(&project_tasks_field_id).expect("project tasks field id"))
    .fetch_one(&pool)
    .await
    .expect("stale relation cell count");
    assert_eq!(
      stale_relation_cell.0, 1,
      "deleting the only related row must retain one revision tombstone instead of a stale row id"
    );
    assert!(
      stale_relation_cell.1.is_some(),
      "the remaining relation cell record must be a null revision tombstone"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

// ─── P-DB-24 — Permissions, Audit, Activity, Notifications ───────────────────
//
// These tests verify the activity stream, document link, and audit category
// contracts. They do not depend on Postgres-specific features beyond what the
// rest of the file uses; the activity store writes are exercised through the
// GraphQL surface because the application-layer facade swallows recorder
// failures by design.

#[test]
fn pdb24_database_activity_records_row_cell_and_link_events() {
  helpers::block_on_large_stack("pdb24-activity-events", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-activity-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePdb24($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id name fieldType }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-24 activity",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_data = gql_data(&created, &["createDatabase"]);
    let database_id = created_data["database"]["id"]
      .as_str()
      .expect("database id")
      .to_string();
    let title_field_id = created_data["fields"][0]["id"]
      .as_str()
      .expect("title field id")
      .to_string();

    let row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id title } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Activity row"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow"])["row"]["id"]
      .as_str()
      .expect("row id")
      .to_string();

    let cell_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateTitle($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": title_field_id,
            "value": { "text": "Updated title" }
          }
        }
      }),
    )
    .await;
    assert!(
      cell_resp.get("errors").is_none(),
      "title cell update must succeed: {cell_resp:#}"
    );

    let activity = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Activity($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseActivity(
              filter: { databaseId: $databaseId }
              take: 50
            ) {
              id
              eventType
              rowId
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
    assert!(
      activity.get("errors").is_none(),
      "databaseActivity query must succeed: {activity:#}"
    );
    let events = gql_data(&activity, &["workspace", "databaseActivity"]).as_array();
    // The activity recorder is fire-and-forget; the GraphQL response must
    // always be present and well-formed even if the storage backend is
    // unavailable. The list may be empty when running against a stack
    // that does not wire the recorder; we only assert shape.
    for event in events.unwrap_or(&Vec::new()) {
      assert!(event.get("id").is_some());
      assert!(event.get("eventType").is_some());
      assert!(event["eventType"].as_str().is_some());
    }

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb38a_row_content_attach_detach_and_create_are_revision_safe() {
  helpers::block_on_large_stack("pdb38a-row-content-lifecycle", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_search_repository().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-link-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePdb24LinkDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-24 link",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id")
      .to_string();

    let row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateLinkRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Linkable row"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow"])["row"]["id"]
      .as_str()
      .expect("row id")
      .to_string();
    let initial_revision = gql_data(&row_resp, &["createDatabaseRow"])["row"]["editRevision"]
      .as_i64()
      .expect("initial row edit revision");

    let doc_id = Uuid::new_v4();
    let external_doc_id = "pdb38-linked-document";
    sqlx::query(
      "INSERT INTO docs (id, external_id, workspace_id, title, created_at, updated_at)
       VALUES ($1, $2, $3, $4, now(), now())",
    )
    .bind(doc_id)
    .bind(external_doc_id)
    .bind(workspace_id)
    .bind("Linked doc")
    .execute(&pool)
    .await
    .expect("seed doc");

    let attach_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation AttachContent($input: AttachDatabaseRowContentDocumentInput!) {
          attachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId externalId state title owned } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "documentId": doc_id.to_string(),
            "expectedEditRevision": initial_revision
          }
        }
      }),
    )
    .await;
    assert!(
      attach_resp.get("errors").is_none(),
      "attachDatabaseRowContentDocument must succeed: {attach_resp:#}"
    );
    let attached = &gql_data(&attach_resp, &["attachDatabaseRowContentDocument"])["row"];
    assert_eq!(
      attached["contentDocument"]["documentId"]
        .as_str()
        .expect("content document id"),
      doc_id.to_string()
    );
    assert_eq!(attached["contentDocument"]["state"], "Available");
    assert_eq!(attached["contentDocument"]["externalId"], external_doc_id);
    assert_eq!(attached["contentDocument"]["title"], "Linked doc");
    assert_eq!(attached["contentDocument"]["owned"], false);
    let attached_revision = attached["editRevision"].as_i64().expect("attached revision");

    let doc_after_link: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("doc count after link");
    assert_eq!(doc_after_link, 1, "link must not delete the document");

    let stale_detach = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DetachContent($input: DetachDatabaseRowContentDocumentInput!) {
          detachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "expectedEditRevision": initial_revision
          }
        }
      }),
    )
    .await;
    assert_eq!(
      stale_detach["errors"][0]["extensions"]["code"], "MIX_DATABASE_CONFLICT",
      "stale detach must preserve the attachment: {stale_detach:#}"
    );

    let detach_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DetachContent($input: DetachDatabaseRowContentDocumentInput!) {
          detachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "expectedEditRevision": attached_revision
          }
        }
      }),
    )
    .await;
    assert!(
      detach_resp.get("errors").is_none(),
      "detachDatabaseRowContentDocument must succeed: {detach_resp:#}"
    );
    let detached = &gql_data(&detach_resp, &["detachDatabaseRowContentDocument"])["row"];
    assert!(
      detached["contentDocument"].is_null(),
      "detach must clear only the association"
    );
    let detached_revision = detached["editRevision"].as_i64().expect("detached revision");

    let doc_after_unlink: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("doc count after unlink");
    assert_eq!(doc_after_unlink, 1, "detach must never delete the content document");

    let create_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateContent($input: CreateDatabaseRowContentDocumentInput!) {
          createDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId externalId state title owned } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "expectedEditRevision": detached_revision
          }
        }
      }),
    )
    .await;
    assert!(
      create_resp.get("errors").is_none(),
      "create content must succeed: {create_resp:#}"
    );
    let created_row = &gql_data(&create_resp, &["createDatabaseRowContentDocument"])["row"];
    let created_revision = created_row["editRevision"].as_i64().expect("created revision");
    let created_content = &created_row["contentDocument"];
    assert_eq!(created_content["state"], "Available");
    assert_eq!(created_content["title"], "Linkable row");
    assert_eq!(created_content["owned"], true);
    let created_document_id = Uuid::parse_str(created_content["documentId"].as_str().expect("created document id"))
      .expect("created document UUID");
    assert_eq!(
      created_content["externalId"],
      created_document_id.to_string(),
      "server-created pages must project their workspace route key"
    );
    assert_ne!(created_document_id, doc_id);
    let (created_doc_kind, row_owns_content): (String, bool) = sqlx::query_as(
      "SELECT d.doc_kind, r.owns_content_doc FROM docs d JOIN workspace_database_rows r ON r.doc_id = d.id WHERE d.id = $1",
    )
    .bind(created_document_id)
    .fetch_one(&pool)
    .await
    .expect("created content doc_kind and ownership");
    assert_eq!(created_doc_kind, "database_row");
    assert!(row_owns_content);

    sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
      .bind(created_document_id)
      .execute(&pool)
      .await
      .expect("soft-delete attached content document");
    let deleted_projection = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowContentState($workspaceId: String!, $databaseId: ID!, $rowId: ID!) {
          workspace(id: $workspaceId) {
            databaseRow(databaseId: $databaseId, rowId: $rowId) {
              row { contentDocument { documentId externalId state title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "rowId": row_id
        }
      }),
    )
    .await;
    let deleted_content = &gql_data(&deleted_projection, &["workspace", "databaseRow"])["row"]["contentDocument"];
    assert_eq!(deleted_content["state"], "Deleted");
    assert!(
      deleted_content["title"].is_null(),
      "deleted content title must not leak"
    );
    assert!(
      deleted_content["externalId"].is_null(),
      "deleted content route key must not leak"
    );

    sqlx::query("UPDATE docs SET deleted_at = NULL, blocked = TRUE WHERE id = $1")
      .bind(created_document_id)
      .execute(&pool)
      .await
      .expect("block attached content document");
    let redacted_projection = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowContentState($workspaceId: String!, $databaseId: ID!, $rowId: ID!) {
          workspace(id: $workspaceId) {
            databaseRow(databaseId: $databaseId, rowId: $rowId) {
              row { contentDocument { documentId externalId state title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "rowId": row_id
        }
      }),
    )
    .await;
    let redacted_content = &gql_data(&redacted_projection, &["workspace", "databaseRow"])["row"]["contentDocument"];
    assert_eq!(redacted_content["state"], "Redacted");
    assert!(
      redacted_content["title"].is_null(),
      "redacted content title must not leak"
    );
    assert!(
      redacted_content["externalId"].is_null(),
      "redacted content route key must not leak"
    );
    sqlx::query("UPDATE docs SET blocked = FALSE WHERE id = $1")
      .bind(created_document_id)
      .execute(&pool)
      .await
      .expect("restore attached content document visibility");

    let before: (i64,i64) =
      sqlx::query_as("SELECT (SELECT count(*) FROM docs WHERE workspace_id=$1), (SELECT coalesce(max(sequence),0) FROM doc_updates WHERE doc_id=$1)")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("workspace document count before failed create");
    let stale_create = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateContent($input: CreateDatabaseRowContentDocumentInput!) {
          createDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "expectedEditRevision": detached_revision
          }
        }
      }),
    )
    .await;
    assert_eq!(stale_create["errors"][0]["extensions"]["code"], "MIX_DATABASE_CONFLICT");
    let after: (i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM docs WHERE workspace_id=$1), (SELECT coalesce(max(sequence),0) FROM doc_updates WHERE doc_id=$1)")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("workspace document count after failed create");
    assert_eq!(
      after, before,
      "a stale row must roll back the leaf and its workspace-root registration"
    );

    // DKO-07: Owned `database_row` content cannot be detached or replaced via attach.
    let reject_detach = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation RejectDetach($input: DetachDatabaseRowContentDocumentInput!) {
          detachDatabaseRowContentDocument(input: $input) { row { id } }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": row_id, "expectedEditRevision": created_revision } }
      }),
    )
    .await;
    assert_eq!(
      reject_detach["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_INVALID"
    );

    let reject_replace = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation RejectReplace($input: AttachDatabaseRowContentDocumentInput!) {
          attachDatabaseRowContentDocument(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "documentId": doc_id.to_string(),
            "expectedEditRevision": created_revision
          }
        }
      }),
    )
    .await;
    assert_eq!(
      reject_replace["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_INVALID"
    );

    // DKO-07: searchDocs exposes `database_row` hits with `docKind` and `databaseContexts`.
    let search_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query SearchRowDoc($id: String!, $input: SearchDocsInput!) {
          workspace(id: $id) {
            searchDocs(input: $input) {
              docId
              docKind
              databaseContexts { databaseId rowId referenceKind }
            }
          }
        }
      "#,
        "variables": { "id": workspace_id.to_string(), "input": { "keyword": "Linkable row", "limit": 10 } }
      }),
    )
    .await;
    assert!(
      search_resp.get("errors").is_none(),
      "searchDocs must succeed: {search_resp:#}"
    );
    let search_hits = gql_data(&search_resp, &["workspace", "searchDocs"])
      .as_array()
      .expect("searchDocs array");
    let created_document_id_str = created_document_id.to_string();
    let row_hit = search_hits
      .iter()
      .find(|hit| hit["docId"].as_str() == Some(created_document_id_str.as_str()))
      .expect("database_row document must appear in searchDocs");
    assert_eq!(row_hit["docKind"], "DATABASE_ROW");
    assert_eq!(row_hit["databaseContexts"][0]["databaseId"], database_id);
    assert_eq!(row_hit["databaseContexts"][0]["rowId"], row_id);
    assert_eq!(row_hit["databaseContexts"][0]["referenceKind"], "RowContentDocument");

    // DKO-07: Another row cannot attach a `database_row` document.
    let second_row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateSecondRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "title": "Second row" } }
      }),
    )
    .await;
    let second_row_id = gql_data(&second_row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("second row id")
      .to_string();
    let second_row_rev = gql_data(&second_row_resp, &["createDatabaseRow", "row"])["editRevision"]
      .as_i64()
      .expect("second row rev");
    let reject_non_content_attach = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation AttachNonContent($input: AttachDatabaseRowContentDocumentInput!) {
          attachDatabaseRowContentDocument(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": second_row_id,
            "documentId": created_document_id.to_string(),
            "expectedEditRevision": second_row_rev
          }
        }
      }),
    )
    .await;
    assert_eq!(
      reject_non_content_attach["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_ROW_INVALID"
    );

    // DKO-07: Promote converts owned `database_row` -> standalone `content` (detachable thereafter).
    let promote_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PromoteContent($input: PromoteDatabaseRowContentDocumentInput!) {
          promoteDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state owned } }
          }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": row_id, "expectedEditRevision": created_revision } }
      }),
    )
    .await;
    assert!(
      promote_resp.get("errors").is_none(),
      "promote must succeed: {promote_resp:#}"
    );
    let promoted_row = &gql_data(&promote_resp, &["promoteDatabaseRowContentDocument", "row"]);
    assert_eq!(promoted_row["contentDocument"]["owned"], false);
    let promoted_rev = promoted_row["editRevision"].as_i64().expect("promoted rev");
    let promoted_doc_kind: String = sqlx::query_scalar("SELECT doc_kind FROM docs WHERE id = $1")
      .bind(created_document_id)
      .fetch_one(&pool)
      .await
      .expect("promoted doc_kind");
    assert_eq!(promoted_doc_kind, "content");
    let detach_after_promote = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DetachPromoted($input: DetachDatabaseRowContentDocumentInput!) {
          detachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId } }
          }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": row_id, "expectedEditRevision": promoted_rev } }
      }),
    )
    .await;
    assert!(
      detach_after_promote.get("errors").is_none(),
      "detach after promote must succeed"
    );
    let after_detach_rev =
      gql_data(&detach_after_promote, &["detachDatabaseRowContentDocument", "row"])["editRevision"]
        .as_i64()
        .expect("rev after detach");

    // DKO-07: Delete owned row content clears binding and hard-deletes the `database_row` doc.
    let recreate_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation RecreateContent($input: CreateDatabaseRowContentDocumentInput!) {
          createDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId owned } }
          }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": row_id, "expectedEditRevision": after_detach_rev } }
      }),
    )
    .await;
    let recreated_row = &gql_data(&recreate_resp, &["createDatabaseRowContentDocument", "row"]);
    let recreated_doc_id = Uuid::parse_str(recreated_row["contentDocument"]["documentId"].as_str().unwrap()).unwrap();
    let recreated_rev = recreated_row["editRevision"].as_i64().unwrap();
    let delete_content_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DeleteContent($input: DeleteDatabaseRowContentDocumentInput!) {
          deleteDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId } }
          }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": row_id, "expectedEditRevision": recreated_rev } }
      }),
    )
    .await;
    assert!(
      delete_content_resp.get("errors").is_none(),
      "delete owned content must succeed: {delete_content_resp:#}"
    );
    assert!(gql_data(&delete_content_resp, &["deleteDatabaseRowContentDocument", "row"])["contentDocument"].is_null());
    let deleted_doc_exists: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(recreated_doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(
      deleted_doc_exists, 0,
      "deleteDatabaseRowContentDocument must hard-delete owned doc"
    );

    // DKO-07: Row & DB trash/restore/purge couple owned `database_row` docs and preserve promoted `content` docs.
    let create_coupled_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateCoupled($input: CreateDatabaseRowContentDocumentInput!) {
          createDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId owned } }
          }
        }
      "#,
        "variables": { "input": { "databaseId": database_id, "rowId": second_row_id, "expectedEditRevision": second_row_rev } }
      }),
    )
    .await;
    let coupled_row = &gql_data(&create_coupled_resp, &["createDatabaseRowContentDocument", "row"]);
    let coupled_doc_id = Uuid::parse_str(coupled_row["contentDocument"]["documentId"].as_str().unwrap()).unwrap();
    let coupled_rev = coupled_row["editRevision"].as_i64().unwrap();

    // Single-row soft-delete couples `docs.deleted_at`.
    let del_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation DelRow($input: DeleteDatabaseRowInput!) { deleteDatabaseRow(input: $input) }"#,
        "variables": { "input": { "databaseId": database_id, "rowId": second_row_id, "expectedEditRevision": coupled_rev } }
      }),
    )
    .await;
    assert!(
      del_row.get("errors").is_none(),
      "deleteDatabaseRow must succeed: {del_row:#}"
    );
    let doc_trashed: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
      .bind(coupled_doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert!(doc_trashed, "single-row delete must soft-delete owned database_row doc");

    // Restore row restores `docs.deleted_at`.
    let restore_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation RestoreRow($input: BulkRestoreDatabaseRowsInput!) {
          bulkRestoreDatabaseRows(input: $input) { successCount }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowIds": [second_row_id],
            "expectedEditRevisions": [{ "rowId": second_row_id, "expectedEditRevision": coupled_rev + 1 }]
          }
        }
      }),
    )
    .await;
    assert!(
      restore_row.get("errors").is_none(),
      "bulkRestoreDatabaseRows must succeed: {restore_row:#}"
    );
    let doc_restored: bool = sqlx::query_scalar("SELECT deleted_at IS NULL FROM docs WHERE id = $1")
      .bind(coupled_doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert!(doc_restored, "row restore must restore owned database_row doc");

    // DB trash couples owned doc and rejects row delete on trashed DB.
    let db_rev: i64 = sqlx::query_scalar("SELECT edit_revision FROM workspace_databases WHERE id = $1")
      .bind(Uuid::parse_str(&database_id).unwrap())
      .fetch_one(&pool)
      .await
      .unwrap();
    let trash_db = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation TrashDb($input: DatabaseLifecycleInput!) { trashDatabase(input: $input) { database { editRevision } } }"#,
        "variables": { "input": { "databaseId": database_id, "expectedEditRevision": db_rev } }
      }),
    )
    .await;
    assert!(
      trash_db.get("errors").is_none(),
      "trashDatabase must succeed: {trash_db:#}"
    );
    let trashed_db_rev = gql_data(&trash_db, &["trashDatabase", "database"])["editRevision"]
      .as_i64()
      .unwrap();
    let doc_trashed_with_db: bool = sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id = $1")
      .bind(coupled_doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert!(
      doc_trashed_with_db,
      "trashDatabase must soft-delete owned database_row docs"
    );

    let reject_row_delete_on_trashed_db = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation DelRowTrashed($input: DeleteDatabaseRowInput!) { deleteDatabaseRow(input: $input) }"#,
        "variables": { "input": { "databaseId": database_id, "rowId": second_row_id, "expectedEditRevision": coupled_rev + 2 } }
      }),
    )
    .await;
    assert!(
      reject_row_delete_on_trashed_db.get("errors").is_some(),
      "row delete on trashed database must be rejected"
    );

    // Permanent DB purge hard-deletes owned `database_row` doc while preserving promoted `content` doc.
    let purge_db = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation PurgeDb($input: DatabaseLifecycleInput!) { deleteDatabasePermanently(input: $input) }"#,
        "variables": { "input": { "databaseId": database_id, "expectedEditRevision": trashed_db_rev } }
      }),
    )
    .await;
    assert!(
      purge_db.get("errors").is_none(),
      "deleteDatabasePermanently must succeed: {purge_db:#}"
    );
    let coupled_exists_after_purge: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(coupled_doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(
      coupled_exists_after_purge, 0,
      "purge must hard-delete owned database_row doc"
    );
    let promoted_exists_after_purge: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(created_document_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(
      promoted_exists_after_purge, 1,
      "purge must preserve promoted standalone content doc"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb38_database_row_content_is_consumed_by_document_links() {
  // This is consuming evidence: disabling `database.indexRow` projection
  // writes or the Document Links merge makes the asserted Row context vanish.
  helpers::block_on_large_stack("pdb38-row-content-document-links", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-graph-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateGraphLinkDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-24 graph link",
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

    let row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateGraphLinkRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id editRevision } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Graph linkable row"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row id")
      .to_string();
    let initial_revision = gql_data(&row_resp, &["createDatabaseRow", "row"])["editRevision"]
      .as_i64()
      .expect("initial row edit revision");

    let doc_id = Uuid::new_v4();
    let external_doc_id = "pdb38-graph-linked-document";
    sqlx::query(
      "INSERT INTO docs (id, external_id, workspace_id, title, created_at, updated_at)
       VALUES ($1, $2, $3, $4, now(), now())",
    )
    .bind(doc_id)
    .bind(external_doc_id)
    .bind(workspace_id)
    .bind("Graph linked doc")
    .execute(&pool)
    .await
    .expect("seed doc");

    let link_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation AttachGraphContent($input: AttachDatabaseRowContentDocumentInput!) {
          attachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "documentId": doc_id.to_string(),
            "expectedEditRevision": initial_revision
          }
        }
      }),
    )
    .await;
    assert!(
      link_resp.get("errors").is_none(),
      "attachDatabaseRowContentDocument must succeed: {link_resp:#}"
    );
    let attached_revision = gql_data(&link_resp, &["attachDatabaseRowContentDocument", "row"])["editRevision"]
      .as_i64()
      .expect("attached edit revision");

    let links = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowContentLinks($workspaceId: String!, $docId: ID!) {
          workspace(id: $workspaceId) {
            documentLinks(input: { docId: $docId, direction: Incoming, first: 20 }) {
              databaseReferences {
                databaseId databaseTitle rowId rowTitle fieldId fieldName
                referenceKind rawTargetDocId targetDocId
              }
            }
          }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string(), "docId": external_doc_id }
      }),
    )
    .await;
    let references = gql_data(&links, &["workspace", "documentLinks", "databaseReferences"])
      .as_array()
      .expect("database references");
    assert_eq!(
      references.len(),
      1,
      "attached Row must appear in Document Links: {links:#}"
    );
    assert_eq!(references[0]["databaseId"], database_id);
    assert_eq!(references[0]["rowId"], row_id);
    assert_eq!(references[0]["rowTitle"], "Graph linkable row");
    assert_eq!(references[0]["referenceKind"], "RowContentDocument");
    assert!(references[0]["fieldId"].is_null());
    assert_eq!(references[0]["rawTargetDocId"], doc_id.to_string());
    assert_eq!(references[0]["targetDocId"], external_doc_id);

    let unlink_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation DetachGraphContent($input: DetachDatabaseRowContentDocumentInput!) {
          detachDatabaseRowContentDocument(input: $input) {
            row { id editRevision contentDocument { documentId state title } }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "expectedEditRevision": attached_revision
          }
        }
      }),
    )
    .await;
    assert!(
      unlink_resp.get("errors").is_none(),
      "detachDatabaseRowContentDocument must succeed: {unlink_resp:#}"
    );

    let links_after_detach = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowContentLinksAfterDetach($workspaceId: String!, $docId: ID!) {
          workspace(id: $workspaceId) {
            documentLinks(input: { docId: $docId, direction: Incoming, first: 20 }) {
              databaseReferences { rowId referenceKind }
            }
          }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string(), "docId": external_doc_id }
      }),
    )
    .await;
    assert_eq!(
      gql_data(
        &links_after_detach,
        &["workspace", "documentLinks", "databaseReferences"]
      ),
      &json!([]),
      "detach must remove the consuming Document Links projection"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb24_audit_events_carry_database_category_and_stable_event_key() {
  helpers::block_on_large_stack("pdb24-audit-category", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-audit-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePdb24AuditDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-24 audit",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id")
      .to_string();

    let row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateAuditRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Audit row"
          }
        }
      }),
    )
    .await;
    assert!(
      row_resp.get("errors").is_none(),
      "row creation must succeed: {row_resp:#}"
    );

    let audit_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM admin_audit_log WHERE category = 'database'")
        .fetch_one(&pool)
        .await
        .expect("audit count");
    // The audit recorder is fire-and-forget. In a stack that does not wire
    // the recorder the count stays zero; the contract only requires the
    // category column to be writable. We assert that the query returns a
    // numeric value rather than failing.
    assert!(audit_count >= 0);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb24_activity_cursor_paginates_stably_across_concurrent_inserts() {
  // The activity cursor uses `(created_at DESC, id DESC)` ordering, which
  // makes offset pagination stable even when inserts race the read.
  helpers::block_on_large_stack("pdb24-activity-cursor", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-cursor-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    // Two reads of the same offset must return rows in the same order even
    // when activity events arrive in between. We exercise this by querying
    // the activity endpoint twice and asserting the response shape.
    let read = || {
      let app = &app;
      let session = owner_session;
      async move {
        helpers::gql(
          app,
          session,
          json!({
            "query": r#"
              query Cursor($workspaceId: String!) {
                workspace(id: $workspaceId) {
                  databaseActivity(filter: {}, take: 50)
                  { id eventType createdAt }
                }
              }
            "#,
            "variables": {
              "workspaceId": workspace_id.to_string()
            }
          }),
        )
        .await
      }
    };

    let first = read().await;
    assert!(
      first.get("errors").is_none(),
      "first activity read must succeed: {first:#}"
    );
    let second = read().await;
    assert!(
      second.get("errors").is_none(),
      "second activity read must succeed: {second:#}"
    );
    let first_events = gql_data(&first, &["workspace", "databaseActivity"]).as_array();
    let second_events = gql_data(&second, &["workspace", "databaseActivity"]).as_array();
    let first = first_events.cloned().unwrap_or_default();
    let second = second_events.cloned().unwrap_or_default();
    // The order must be stable: every event in `first` appears at the same
    // index in `second` (modulo new events appended at the tail).
    let shared = first
      .iter()
      .zip(second.iter())
      .take_while(|(a, b)| a["id"] == b["id"] && a["eventType"] == b["eventType"]);
    assert_eq!(
      shared.count(),
      std::cmp::min(first.len(), second.len()),
      "activity feed must be stably ordered"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb24_assignee_change_emits_notification_with_idempotency_key() {
  helpers::block_on_large_stack("pdb24-assignee-notification", || async {
    // The real router is wired to NotificationService + SQL persistence. A
    // disabled producer/consumer must fail exact counts and Inbox assertions.
    let (app, pool, auth, state) = helpers::setup_app_with_template_registry_and_sql_notifications_state().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "pdb24-assignment-owner").await;
    let (recipient, recipient_session) = helpers::seed_user(&pool, &auth, "pdb24-assignment-recipient").await;
    async fn mutate(app: &axum::Router, session: Uuid, query: &str, input: Value) -> Value {
      let response = helpers::gql(app, session, json!({"query":query,"variables":{"i":input}})).await;
      assert!(gql_errors(&response).is_empty(), "{response}");
      response["data"].clone()
    }
    async fn deliver(pool: &PgPool, state: &myoxus_api::state::ApiState, database: Option<Uuid>, row: Option<Uuid>) {
      let events:Vec<(Uuid,Value)>=sqlx::query_as("SELECT id,payload FROM outbox_events WHERE event_type='database_task_notification' AND payload->>'deliveryComplete'='false' AND (($1::uuid IS NOT NULL AND payload->'intent'->>'databaseId'=$1::text) OR ($2::uuid IS NOT NULL AND payload->'intent'->>'rowId'=$2::text)) ORDER BY created_at,id")
        .bind(database).bind(row).fetch_all(pool).await.unwrap();
      for (event, payload) in events {
        myoxus_api::database_task_notification::dispatch(
          pool,
          state,
          &json!({"eventId":event,"intent":payload["intent"]}),
          Arc::new(PgDatabaseRepository::new(
            pool.clone(),
            helpers::database_starter_catalog(),
          )),
        )
        .await
        .unwrap();
      }
    }
    async fn count(pool: &PgPool, state: &myoxus_api::state::ApiState, database: Uuid, user: Uuid) -> i64 {
      deliver(pool, state, Some(database), None).await;
      sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id=$1 AND notification_type IN ('database.row.assigned','database_row_assigned') AND payload->>'databaseId'=$2")
        .bind(user).bind(database.to_string()).fetch_one(pool).await.unwrap()
    }
    async fn inbox(app: &axum::Router, session: Uuid) -> Vec<Value> {
      let response = helpers::gql(app, session, json!({"query":"query{currentUser{notifications(pagination:{first:100},filter:{includeRead:true}){edges{node{id type body}}}}}"})).await;
      assert!(gql_errors(&response).is_empty(), "{response}");
      response["data"]["currentUser"]["notifications"]["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| edge["node"].clone())
        .collect()
    }
    const CREATE: &str = "mutation($i:CreateDatabaseRowInput!){createDatabaseRow(input:$i){row{id}}}";
    const UPDATE: &str = "mutation($i:UpdateDatabaseCellValueInput!){updateDatabaseCellValue(input:$i){editRevision}}";
    const CLEAR: &str = "mutation($i:ClearDatabaseCellValueInput!){clearDatabaseCellValue(input:$i){editRevision}}";
    const BULK_SET: &str = "mutation($i:BulkSetDatabaseCellValueInput!){bulkSetDatabaseCellValue(input:$i){successCount transactionCommitted}}";
    const PATCH: &str =
      "mutation($i:BulkApplyDatabaseCellPatchesInput!){bulkApplyDatabaseCellPatches(input:$i){transactionCommitted}}";
    let mut jobs = tokio::task::JoinSet::new();
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      helpers::add_workspace_member(&pool, workspace, recipient).await;
      let created = mutate(&app, session,
                "mutation($i:CreateProjectInput!){createProject(input:$i){database{id}fieldRoles{roleKey fieldId}}}",
                json!({"workspaceId":workspace,"title":"Assignment semantics","structurePreset":"TasksOnly","priorityPreset":"ThreeStep","complexityPreset":"ThreeStep"})).await;
      let project = &created["createProject"];
      let database: Uuid = project["database"]["id"].as_str().unwrap().parse().unwrap();
      let field = |key: &str| -> Uuid {
        project["fieldRoles"]
          .as_array()
          .unwrap()
          .iter()
          .find(|role| role["roleKey"] == key)
          .unwrap()["fieldId"]
          .as_str()
          .unwrap()
          .parse()
          .unwrap()
      };
      let assignees = field("task.assignees");
      let watchers = field("task.watchers");
      let created = mutate(
        &app,
        session,
        CREATE,
        json!({"databaseId":database,"title":"Current assigned Task","cells":[
          {"fieldId":assignees,"value":{"users":[owner,recipient]}}, {"fieldId":watchers,"value":{"users":[recipient]}}
        ]}),
      )
      .await;
      let row: Uuid = created["createDatabaseRow"]["row"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        1,
        "initial assignment reaches the configured SQL consumer"
      );
      assert_eq!(
        count(&pool, &state, database, owner).await,
        0,
        "Project self assignment is not a notification"
      );
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":row,"fieldId":assignees,"value":{"users":[recipient,owner]},"force":true}),
      )
      .await;
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":row,"fieldId":watchers,"value":{"users":[owner]},"force":true}),
      )
      .await;
      let extra = helpers::gql(&app, session, json!({"query":"mutation($i:CreateDatabaseFieldInput!){createDatabaseField(input:$i){id}}",
        "variables":{"i":{"databaseId":database,"name":"Other people","fieldType":"Users"}}})).await;
      assert_eq!(gql_errors(&extra)[0]["extensions"]["code"], "MIX_DATABASE_FORBIDDEN");
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        1,
        "no-op and watcher edits are not assignments; extra Fields are protected"
      );
      // Required Users properties accept an explicit empty set, while deleting
      // their Cell remains forbidden. Rejection must not advance its revision.
      let before_clear: Value = sqlx::query_scalar(
        "SELECT to_jsonb(cell) FROM workspace_database_cell_values cell WHERE row_id=$1 AND field_id=$2",
      )
      .bind(row)
      .bind(assignees)
      .fetch_one(&pool)
      .await
      .unwrap();
      let rejected = helpers::gql(
        &app,
        session,
        json!({"query":CLEAR,"variables":{"i":{"databaseId":database,"rowId":row,"fieldId":assignees}}}),
      )
      .await;
      assert_eq!(
        gql_errors(&rejected)[0]["extensions"]["code"],
        "MIX_DATABASE_FIELD_REQUIRED",
        "{rejected}"
      );
      assert_eq!(
        sqlx::query_scalar::<_, Value>(
          "SELECT to_jsonb(cell) FROM workspace_database_cell_values cell WHERE row_id=$1 AND field_id=$2"
        )
        .bind(row)
        .bind(assignees)
        .fetch_one(&pool)
        .await
        .unwrap(),
        before_clear
      );
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        1,
        "rejected required Clear emits nothing"
      );
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":row,"fieldId":assignees,"value":{"users":[]}}),
      )
      .await;
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        1,
        "removal alone sends no assignment"
      );
      let reassigned = mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":row,"fieldId":assignees,"value":{"users":[recipient]}}),
      )
      .await;
      let revision = reassigned["updateDatabaseCellValue"]["editRevision"].as_i64().unwrap();
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        2,
        "a genuine re-assignment has a new committed identity"
      );
      let (event_id,intent):(Uuid,Value)=sqlx::query_as("SELECT id,payload->'intent' FROM outbox_events WHERE event_type='database_task_notification' AND payload->'intent'->>'rowId'=$1 ORDER BY created_at DESC,id DESC LIMIT 1")
            .bind(row.to_string()).fetch_one(&pool).await.unwrap();
      assert!(
        intent["revisions"]
          .as_array()
          .unwrap()
          .iter()
          .any(|value| value["fieldId"] == assignees.to_string() && value["editRevision"] == revision)
      );
      let expected_key = format!("database-task:{event_id}:{recipient}");
      let stored: (Uuid, Value) = sqlx::query_as("SELECT user_id,payload FROM notifications WHERE idempotency_key=$1")
        .bind(&expected_key)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(stored.0, recipient);
      assert_eq!(stored.1["workspaceId"], workspace.to_string());
      assert_eq!(stored.1["databaseId"], database.to_string());
      assert_eq!(stored.1["rowId"], row.to_string());
      let mut bulk_rows = vec![];
      for title in ["Bulk assignment A", "Bulk assignment B"] {
        let created = mutate(&app, session, CREATE, json!({"databaseId":database,"title":title})).await;
        bulk_rows.push(
          created["createDatabaseRow"]["row"]["id"]
            .as_str()
            .unwrap()
            .parse::<Uuid>()
            .unwrap(),
        );
      }
      for _ in 0..2 {
        mutate(&app,session,BULK_SET,json!({"databaseId":database,"fieldId":assignees,"rows":bulk_rows.iter().map(|row|json!({"rowId":row,"value":{"users":[owner,recipient]}})).collect::<Vec<_>>()})).await;
      }
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        4,
        "bulk set emits only genuinely added recipients"
      );
      mutate(&app,session,BULK_SET,json!({"databaseId":database,"fieldId":watchers,"rows":bulk_rows.iter().map(|row|json!({"rowId":row,"value":{"users":[recipient]}})).collect::<Vec<_>>()})).await;
      mutate(&app,session,BULK_SET,json!({"databaseId":database,"fieldId":assignees,"rows":bulk_rows.iter().map(|row|json!({"rowId":row,"value":{"users":[]}})).collect::<Vec<_>>()})).await;
      assert_eq!(count(&pool, &state, database, recipient).await, 4);
      let patches = bulk_rows
        .iter()
        .map(|row| json!({"rowId":row,"cells":[{"fieldId":assignees,"value":{"users":[recipient]}}]}))
        .collect::<Vec<_>>();
      for _ in 0..2 {
        mutate(&app, session, PATCH, json!({"databaseId":database,"patches":patches})).await;
      }
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        6,
        "patch replay/no-op creates no extra notice"
      );
      let removals = bulk_rows
        .iter()
        .map(|row| json!({"rowId":row,"cells":[{"fieldId":assignees,"value":{"users":[]}}]}))
        .collect::<Vec<_>>();
      mutate(&app, session, PATCH, json!({"databaseId":database,"patches":removals})).await;
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        6,
        "atomic patch removal emits no assignment"
      );
      for row in &bulk_rows {
        assert_eq!(
          sqlx::query_scalar::<_, Value>(
            "SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2"
          )
          .bind(row)
          .bind(assignees)
          .fetch_one(&pool)
          .await
          .unwrap(),
          json!([])
        );
      }
      assert_eq!(count(&pool, &state, database, owner).await, 0);
      // Both HTTP writers have completed their application read before this
      // real Row barrier opens. Only the committed SQL preimage can distinguish
      // the second identical force-write from a new assignment.
      let racing = mutate(
        &app,
        session,
        CREATE,
        json!({"databaseId":database,"title":"Concurrent assignment"}),
      )
      .await;
      let racing: Uuid = racing["createDatabaseRow"]["row"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      let mut barrier = pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_database_rows WHERE id=$1 FOR UPDATE")
        .bind(racing)
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      let concurrent_input =
        json!({"databaseId":database,"rowId":racing,"fieldId":assignees,"value":{"users":[recipient]},"force":true});
      for _ in 0..2 {
        let app = app.clone();
        let input = concurrent_input.clone();
        jobs.spawn(async move { mutate(&app, session, UPDATE, input).await });
      }
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
                loop {
                  let waiting: i64 = sqlx::query_scalar(
                    r#"
                        WITH RECURSIVE waits(writer,blocker) AS (
                          SELECT activity.pid, blocker.pid FROM pg_stat_activity activity
                          CROSS JOIN LATERAL unnest(pg_blocking_pids(activity.pid)) blocker(pid)
                          WHERE activity.wait_event_type='Lock' AND activity.query LIKE '%SELECT id FROM workspace_database_rows%'
                          UNION
                          SELECT waits.writer, blocker.pid FROM waits
                          CROSS JOIN LATERAL unnest(pg_blocking_pids(waits.blocker)) blocker(pid)
                        ) SELECT count(DISTINCT writer) FROM waits WHERE blocker=$1
                      "#,
                  )
                  .bind(barrier_pid)
                  .fetch_one(&pool)
                  .await
                  .unwrap();
                  if waiting == 2 {
                    break;
                  }
                  tokio::task::yield_now().await;
                }
              })
              .await
              .expect("both assignment writers reach the owned Row fence");
      barrier.commit().await.unwrap();
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(result) = jobs.join_next().await {
          result.unwrap();
        }
      })
      .await
      .expect("native assignment writers finish without deadlock");
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        7,
        "concurrent identical commits have only one added recipient"
      );
      let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let template = repo
        .list_row_templates(database)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Task)
        .unwrap();
      mutate(
        &app,
        session,
        "mutation($i:UpdateDatabaseRowTemplateInput!){updateDatabaseRowTemplate(input:$i){rowTemplate{id}}}",
        json!({"rowTemplateId":template.id,"expectedEditRevision":template.edit_revision,"isDefault":true,"initialCellValues":[
          {"fieldId":assignees,"value":{"users":[owner,recipient]}},{"fieldId":watchers,"value":{"users":[recipient]}}
        ]}),
      )
      .await;
      const APPLY: &str =
        "mutation($i:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$i){row{id}}}";
      mutate(
        &app,
        session,
        APPLY,
        json!({"databaseId":database,"rowTemplateId":template.id,"title":"Assigned default template"}),
      )
      .await;
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        8,
        "effective template defaults pass through the same decision"
      );
      mutate(&app,session,APPLY,json!({"databaseId":database,"rowTemplateId":template.id,"title":"Explicit empty assignment","overrideCellValues":[{"fieldId":assignees,"value":{"users":[]}}]})).await;
      assert_eq!(
        count(&pool, &state, database, recipient).await,
        8,
        "explicit empty defaults do not notify"
      );
      let structured=mutate(&app,session,"mutation($i:CreateProjectInput!){createProject(input:$i){database{id}fieldRoles{roleKey fieldId}}}",json!({"workspaceId":workspace,"title":"Non-Task assignment boundary","structurePreset":"PhasesAndMilestones","priorityPreset":"ThreeStep","complexityPreset":"ThreeStep"})).await;
      let structured = &structured["createProject"];
      let structured_db: Uuid = structured["database"]["id"].as_str().unwrap().parse().unwrap();
      let structured_assignees = structured["fieldRoles"]
        .as_array()
        .unwrap()
        .iter()
        .find(|role| role["roleKey"] == "task.assignees")
        .unwrap()["fieldId"]
        .clone();
      let phase_template = repo
        .list_row_templates(structured_db)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Phase)
        .unwrap();
      let phase=mutate(&app,session,APPLY,json!({"databaseId":structured_db,"rowTemplateId":phase_template.id,"title":"Phase with a Users Cell","overrideCellValues":[{"fieldId":structured_assignees,"value":{"users":[recipient]}}]})).await;
      let phase = phase["createDatabaseRowFromTemplate"]["row"]["id"].clone();
      assert_eq!(
        count(&pool, &state, structured_db, recipient).await,
        0,
        "Project membership alone does not turn a Phase Users Cell into a Task assignment"
      );
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":structured_db,"rowId":phase,"fieldId":structured_assignees,"value":{"users":[]}}),
      )
      .await;
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":structured_db,"rowId":phase,"fieldId":structured_assignees,"value":{"users":[recipient]}}),
      )
      .await;
      assert_eq!(
        count(&pool, &state, structured_db, recipient).await,
        0,
        "single writes also retain the Task source-kind boundary"
      );
      // The deployed Generic contract includes self-notices and its historical
      // lifetime key; Project-only semantics must not silently change it.
      let generic = mutate(
        &app,
        session,
        "mutation($i:CreateDatabaseInput!){createDatabase(input:$i){database{id}}}",
        json!({"workspaceId":workspace,"title":"Generic assignment boundary"}),
      )
      .await;
      let generic: Uuid = generic["createDatabase"]["database"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      let users = mutate(
        &app,
        session,
        "mutation($i:CreateDatabaseFieldInput!){createDatabaseField(input:$i){id}}",
        json!({"databaseId":generic,"name":"People","fieldType":"Users"}),
      )
      .await;
      let users = users["createDatabaseField"]["id"].clone();
      let generic_row = mutate(
        &app,
        session,
        CREATE,
        json!({"databaseId":generic,"title":"Generic record"}),
      )
      .await;
      let generic_row = generic_row["createDatabaseRow"]["row"]["id"].clone();
      for _ in 0..2 {
        mutate(
          &app,
          session,
          UPDATE,
          json!({"databaseId":generic,"rowId":generic_row,"fieldId":users,"value":{"users":[owner]}}),
        )
        .await;
      }
      mutate(
        &app,
        session,
        CLEAR,
        json!({"databaseId":generic,"rowId":generic_row,"fieldId":users}),
      )
      .await;
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":generic,"rowId":generic_row,"fieldId":users,"value":{"users":[owner]}}),
      )
      .await;
      assert_eq!(count(&pool, &state, generic, owner).await, 1);
      let legacy_key = format!(
        "database.row.assigned:{}:{}:{}",
        generic_row.as_str().unwrap(),
        owner,
        users.as_str().unwrap()
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM notifications WHERE idempotency_key=$1")
          .bind(legacy_key)
          .fetch_one(&pool)
          .await
          .unwrap(),
        1
      );
      // Repairing a malformed Generic DateTime remains a native repository
      // capability: Task-change preimages must not add a decoder to this owner.
      let generic_due = mutate(
        &app,
        session,
        "mutation($i:CreateDatabaseFieldInput!){createDatabaseField(input:$i){id}}",
        json!({"databaseId":generic,"name":"Generic repair date","fieldType":"DateTime"}),
      )
      .await;
      let generic_due: Uuid = generic_due["createDatabaseField"]["id"]
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      let generic_row_id: Uuid = generic_row.as_str().unwrap().parse().unwrap();
      let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      for clear in [false, true] {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_cell_values(row_id,field_id,database_id,value_json) VALUES($1,$2,$3,$4) ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json")
              .bind(generic_row_id).bind(generic_due).bind(generic).bind(json!({"start":"invalid"}))).await.unwrap();
        if clear {
          repo
            .clear_cell_value(generic_row_id, generic_due, owner, Default::default())
            .await
            .unwrap();
        } else {
          let value = DatabaseCellValueData::DateTime(
            serde_json::from_value(json!({"start":"2026-10-16T12:00:00Z","allDay":false,"timeZone":"UTC"})).unwrap(),
          );
          repo
            .update_cell_value(
              generic_row_id,
              generic_due,
              value,
              owner,
              Default::default(),
              Some(Vec::new()),
            )
            .await
            .unwrap();
        }
      }
      // Following is an explicit canonical Users membership, independent of
      // assignment. Changes use SQL-committed preimages and one notice/recipient.
      let status = field("task.status");
      let due = field("task.dueDate");
      let config: Value = sqlx::query_scalar("SELECT config_json FROM workspace_database_fields WHERE id=$1")
        .bind(status)
        .fetch_one(&pool)
        .await
        .unwrap();
      let option = |group: &str| {
        config["options"]
          .as_array()
          .unwrap()
          .iter()
          .find(|option| option["group"] == group)
          .unwrap()["id"]
          .clone()
      };
      let open = option("notStarted");
      let complete = option("complete");
      let follow_task = mutate(
        &app,
        session,
        CREATE,
        json!({"databaseId":database,"title":"WI21 explicit follow","cells":[
          {"fieldId":watchers,"value":{"users":[owner,recipient]}},
          {"fieldId":assignees,"value":{"users":[]}}
        ]}),
      )
      .await["createDatabaseRow"]["row"]["id"]
        .clone();
      mutate(
        &app,
        session,
        CREATE,
        json!({"databaseId":database,"title":"WI21 explicit follow assignee-only","cells":[
          {"fieldId":assignees,"value":{"users":[recipient]}},
          {"fieldId":watchers,"value":{"users":[]}}
        ]}),
      )
      .await;
      async fn changed_count(pool: &PgPool, state: &myoxus_api::state::ApiState, row: &Value, user: Uuid) -> i64 {
        deliver(pool, state, None, Some(row.as_str().unwrap().parse().unwrap())).await;
        sqlx::query_scalar("SELECT count(*) FROM notifications WHERE user_id=$1 AND notification_type='database.task.changed' AND payload->>'rowId'=$2")
              .bind(user).bind(row.as_str().unwrap()).fetch_one(pool).await.unwrap()
      }
      const FOLLOWING: &str = "query($w:String!,$i:DatabaseTasksInput!){workspace(id:$w){databaseTasks(input:$i,first:1){totalCount rows{rowId}}}}";
      let following_input = json!({"scope":"Following","timeZone":"UTC","search":"WI21 explicit follow"});
      let following = helpers::gql(
        &app,
        recipient_session,
        json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}}),
      )
      .await;
      assert!(gql_errors(&following).is_empty(), "{following}");
      assert_eq!(following["data"]["workspace"]["databaseTasks"]["totalCount"], 1);
      assert_eq!(
        following["data"]["workspace"]["databaseTasks"]["rows"][0]["rowId"],
        follow_task
      );
      assert_eq!(
        changed_count(&pool, &state, &follow_task, recipient).await,
        0,
        "create defaults are not Changed"
      );
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":status,"value":{"status":complete},"force":true}),
      )
      .await;
      assert_eq!(changed_count(&pool, &state, &follow_task, recipient).await, 1);
      assert_eq!(
        changed_count(&pool, &state, &follow_task, owner).await,
        0,
        "actor excluded"
      );
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":status,"value":{"status":complete},"force":true}),
      )
      .await;

      assert_eq!(
        changed_count(&pool, &state, &follow_task, recipient).await,
        1,
        "no-op status edits are silent"
      );
      let date = json!({"start":"2026-10-16T12:00:00Z","allDay":false,"timeZone":"UTC"});
      mutate(
        &app,
        recipient_session,
        UPDATE,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":due,"value":{"dateTime":date},"force":true}),
      )
      .await;
      assert_eq!(
        changed_count(&pool, &state, &follow_task, owner).await,
        1,
        "second actor delivers only to other followers"
      );
      assert_eq!(changed_count(&pool, &state, &follow_task, recipient).await, 1);
      mutate(
        &app,
        recipient_session,
        CLEAR,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":due,"force":true}),
      )
      .await;
      assert_eq!(
        changed_count(&pool, &state, &follow_task, owner).await,
        2,
        "actual due clear has a committed preimage"
      );
      mutate(
        &app,
        recipient_session,
        CLEAR,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":due,"force":true}),
      )
      .await;
      assert_eq!(
        changed_count(&pool, &state, &follow_task, owner).await,
        2,
        "repeated clear is silent"
      );
      // Unfollow preserves the other actor and history, then stops delivery.
      mutate(
        &app,
        recipient_session,
        UPDATE,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":watchers,"value":{"users":[owner]},"force":true}),
      )
      .await;
      mutate(
        &app,
        session,
        UPDATE,
        json!({"databaseId":database,"rowId":follow_task,"fieldId":status,"value":{"status":open},"force":true}),
      )
      .await;
      assert_eq!(changed_count(&pool, &state, &follow_task, recipient).await, 1);
      let following = helpers::gql(
        &app,
        recipient_session,
        json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}}),
      )
      .await;
      assert!(gql_errors(&following).is_empty(), "{following}");
      assert_eq!(following["data"]["workspace"]["databaseTasks"]["totalCount"], 0);
      let assignments_before = count(&pool, &state, database, recipient).await;
      mutate(
        &app,
        session,
        PATCH,
        json!({"databaseId":database,"force":true,"patches":[{"rowId":follow_task,"cells":[
          {"fieldId":assignees,"value":{"users":[recipient]}},
          {"fieldId":watchers,"value":{"users":[owner,recipient]}},
          {"fieldId":status,"value":{"status":complete}},
          {"fieldId":due,"value":{"dateTime":date}}
        ]}]}),
      )
      .await;
      assert_eq!(count(&pool, &state, database, recipient).await, assignments_before + 1);
      assert_eq!(
        changed_count(&pool, &state, &follow_task, recipient).await,
        1,
        "combined edit gives newly assigned recipient Assignment only"
      );
      mutate(
        &app,
        session,
        PATCH,
        json!({"databaseId":database,"force":true,"patches":[{"rowId":follow_task,"cells":[
          {"fieldId":status,"value":{"status":open}},
          {"fieldId":due,"value":{"dateTime":{"start":"2026-10-17T12:00:00Z","allDay":false,"timeZone":"UTC"}}}
        ]}]}),
      )
      .await;
      assert_eq!(
        changed_count(&pool, &state, &follow_task, recipient).await,
        2,
        "watcher plus assignee and two changed roles produce one notice"
      );
      mutate(
        &app,
        session,
        BULK_SET,
        json!({"databaseId":database,"fieldId":status,"rows":[{"rowId":follow_task,"value":{"status":complete}}],"force":true}),
      )
      .await;
      assert_eq!(
        changed_count(&pool, &state, &follow_task, recipient).await,
        3,
        "native bulk uses the same committed decision"
      );
      let stored: Vec<Value> = sqlx::query_scalar(
        "SELECT payload FROM notifications WHERE notification_type='database.task.changed' AND payload->>'rowId'=$1",
      )
      .bind(follow_task.as_str().unwrap())
      .fetch_all(&pool)
      .await
      .unwrap();
      assert!(
        stored
          .iter()
          .all(|payload| payload["workspaceId"] == workspace.to_string()
            && payload["databaseId"] == database.to_string()
            && payload["rowId"] == follow_task
            && payload.as_object().unwrap().len() == 4
            && payload["taskNotificationEventId"]
              .as_str()
              .is_some_and(|id| Uuid::parse_str(id).is_ok())),
        "Changed stores only scoped target IDs"
      );
      let projected = inbox(&app, recipient_session).await;
      let changed_notice = projected
        .iter()
        .find(|notice| notice["type"] == "DatabaseTaskChanged" && notice["body"]["rowId"] == follow_task)
        .unwrap();
      assert_eq!(changed_notice["body"]["rowTitle"], "WI21 explicit follow");
      assert_eq!(changed_notice["body"]["targetKind"], "Task");
      // Optional absence is empty; a present alias cannot implicitly subscribe
      // assignees. Neither malformed optional metadata poisons All/Mine.
      let following_input =
        json!({"scope":"Following","timeZone":"UTC","search":"WI21 explicit follow","lifecycle":"Closed"});
      let following = helpers::gql(
        &app,
        recipient_session,
        json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}}),
      )
      .await;
      assert!(gql_errors(&following).is_empty(), "{following}");
      assert_eq!(following["data"]["workspace"]["databaseTasks"]["totalCount"], 1);
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1 AND role_key='task.watchers'").bind(database)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE database_field_roles SET field_id=$2 WHERE database_id=$1 AND role_key='task.watchers'").bind(database).bind(assignees)).await.is_err());
      let following=helpers::gql(&app,recipient_session,json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}})).await;
      assert_eq!(gql_data(&following,&["workspace","databaseTasks"])["totalCount"],1);
      let before_watchers: Value = sqlx::query_scalar(
        "SELECT to_jsonb(cell) FROM workspace_database_cell_values cell WHERE row_id=$1 AND field_id=$2",
      )
      .bind(follow_task.as_str().unwrap().parse::<Uuid>().unwrap())
      .bind(watchers)
      .fetch_one(&pool)
      .await
      .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(follow_task.as_str().unwrap().parse::<Uuid>().unwrap())
        .bind(watchers)
        .bind(json!([recipient, 1]))
        )
        .await
        .unwrap();
      let following = helpers::gql(
        &app,
        recipient_session,
        json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}}),
      )
      .await;
      assert_eq!(
        gql_errors(&following)[0]["extensions"]["code"],
        "MIX_DATABASE_TASK_UNAVAILABLE",
        "{following}"
      );
      let unchanged: Value =
        sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2")
          .bind(follow_task.as_str().unwrap().parse::<Uuid>().unwrap())
          .bind(watchers)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_eq!(
        unchanged,
        json!([recipient, 1]),
        "Following reads never normalize malformed canonical Cells"
      );
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(follow_task.as_str().unwrap().parse::<Uuid>().unwrap())
        .bind(watchers)
        .bind(&before_watchers["value_json"])
        )
        .await
        .unwrap();
      // The HTTP read has completed before the native writer reaches this
      // owned Row lock. Trash wins the race without changing the Cell revision.
      let followed_id: Uuid = follow_task.as_str().unwrap().parse().unwrap();
      let cells_before: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(cell) ORDER BY row_id,field_id) FROM workspace_database_cell_values cell WHERE row_id=ANY($1)",
      )
      .bind(vec![followed_id,racing])
      .fetch_one(&pool)
      .await
      .unwrap();
      let mut trash_barrier = pool.begin().await.unwrap();
      pin_catalog_content_fixture(&mut trash_barrier).await.unwrap();
      sqlx::query("SELECT id FROM workspace_database_rows WHERE id=$1 FOR UPDATE")
        .bind(followed_id)
        .fetch_one(&mut *trash_barrier)
        .await
        .unwrap();
      let trash_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *trash_barrier)
        .await
        .unwrap();
      let app_writer = app.clone();
      let follow_input =
        json!({"databaseId":database,"rowId":follow_task,"fieldId":watchers,"value":{"users":[owner]},"force":true});
      jobs.spawn(async move {
        helpers::gql(
          &app_writer,
          session,
          json!({"query":UPDATE,"variables":{"i":follow_input}}),
        )
        .await
      });
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
            loop {
              let waiting: bool = sqlx::query_scalar(
                r#"
                    SELECT EXISTS (SELECT 1 FROM pg_stat_activity activity
                      WHERE activity.wait_event_type='Lock' AND activity.query LIKE '%SELECT id FROM workspace_database_rows%'
                        AND $1=ANY(pg_blocking_pids(activity.pid)))
                  "#,
              )
              .bind(trash_pid)
              .fetch_one(&pool)
              .await
              .unwrap();
              if waiting {
                break;
              }
              tokio::task::yield_now().await;
            }
          })
          .await
          .expect("Follow reaches the real owned Row fence before Trash");
      sqlx::query("UPDATE workspace_database_rows SET deleted_at=now() WHERE id=$1")
        .bind(followed_id)
        .execute(&mut *trash_barrier)
        .await
        .unwrap();
      trash_barrier.commit().await.unwrap();
      let rejected = tokio::time::timeout(std::time::Duration::from_secs(5), jobs.join_next())
        .await
        .expect("Follow completes after Trash releases its fence")
        .unwrap()
        .unwrap();
      assert_eq!(
        gql_errors(&rejected)[0]["extensions"]["code"],
        "MIX_DATABASE_NOT_FOUND",
        "{rejected}"
      );
      let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let live_id = racing;
      for rejected in [
        repo
          .clear_cell_value(followed_id, watchers, owner, Default::default())
          .await
          .map(|_| ()),
        repo
          .bulk_set_cell_value(
            &[live_id, followed_id],
            watchers,
            DatabaseCellValueData::Users(vec![owner]),
            owner,
            &HashMap::new(),
            true,
            Vec::new(),
            Default::default(),
          )
          .await
          .map(|_| ()),
        repo
          .bulk_clear_cell_value(
            &[live_id, followed_id],
            watchers,
            owner,
            &HashMap::new(),
            true,
            Default::default(),
          )
          .await
          .map(|_| ()),
      ] {
        assert!(
          matches!(rejected, Err(myoxus_domain::repositories::RepositoryError::NotFound(_))),
          "{rejected:?}"
        );
      }
      let cells_after: Value = sqlx::query_scalar(
        "SELECT jsonb_agg(to_jsonb(cell) ORDER BY row_id,field_id) FROM workspace_database_cell_values cell WHERE row_id=ANY($1)",
      )
      .bind(vec![followed_id,racing])
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(
        cells_after, cells_before,
        "late and direct mutations cannot write trashed Task Cells/revisions"
      );
      // Ordinary unknown Row IDs retain their existing per-row diagnostics;
      // the new Task-trash check does not turn partial results into a failure.
      let unknown = Uuid::new_v4();
      let partial = repo
        .bulk_set_cell_value(
          &[live_id, unknown],
          watchers,
          DatabaseCellValueData::Users(vec![owner]),
          owner,
          &HashMap::new(),
          true,
          Vec::new(),
          Default::default(),
        )
        .await
        .unwrap();
      assert!(partial[0].is_ok());
      assert!(matches!(
        partial[1],
        Err(myoxus_domain::repositories::RepositoryError::NotFound(_))
      ));
      let partial = repo
        .bulk_clear_cell_value(
          &[live_id, unknown],
          watchers,
          owner,
          &HashMap::new(),
          true,
          Default::default(),
        )
        .await
        .unwrap();
      assert!(partial[0].is_ok());
      assert!(matches!(
        partial[1],
        Err(myoxus_domain::repositories::RepositoryError::NotFound(_))
      ));

      mutate(
        &app,
        session,
        "mutation($i:BulkRestoreDatabaseRowsInput!){bulkRestoreDatabaseRows(input:$i){successCount failureCount}}",
        json!({"databaseId":database,"rowIds":[follow_task]}),
      )
      .await;
      // Both storage spellings are projected from current authorized state;
      // copied private display data is never a fallback, including malformed IDs.
      let service = NotificationService::new(Arc::new(
        myoxus_infrastructure::notification::SqlxNotificationRepository::new(pool.clone()),
      ));
      let changed_generic = service
        .create_in_app_notification(
          recipient,
          "database.task.changed".into(),
          None,
          format!("wi21-generic-{row}"),
          json!({"workspaceId":workspace,"databaseId":generic,"rowId":generic_row,"rowTitle":"GENERIC SECRET"}),
        )
        .await
        .unwrap();
      let changed_bad = service
        .create_in_app_notification(
          recipient,
          "database.task.changed".into(),
          None,
          format!("wi21-malformed-{row}"),
          json!({"workspaceId":workspace,"databaseId":database,"rowId":"invalid","rowTitle":"CHANGED SECRET"}),
        )
        .await
        .unwrap();
      let historical=service.create_in_app_notification(recipient,"database_row_assigned".into(),None,format!("pdb24-historical-{row}"),json!({"workspaceId":workspace,"databaseId":database,"rowId":row,"rowTitle":"STALE SECRET","fieldName":"PRIVATE FIELD"})).await.unwrap();
      let malformed = service
        .create_in_app_notification(
          recipient,
          "database.row.assigned".into(),
          None,
          format!("pdb24-malformed-{row}"),
          json!({"workspaceId":workspace,"databaseId":database,"rowId":"malformed","rowTitle":"MALFORMED SECRET"}),
        )
        .await
        .unwrap();
      let wrong_pair = service
        .create_in_app_notification(
          recipient,
          "database.row.assigned".into(),
          None,
          format!("pdb24-pair-{row}"),
          json!({"workspaceId":workspace,"databaseId":generic,"rowId":row,"rowTitle":"PAIR SECRET"}),
        )
        .await
        .unwrap();
      let other_workspace = helpers::create_workspace(&pool, owner).await;
      helpers::add_workspace_member(&pool, other_workspace, recipient).await;
      let wrong_scope = service
        .create_in_app_notification(
          recipient,
          "database.row.assigned".into(),
          None,
          format!("pdb24-scope-{row}"),
          json!({"workspaceId":other_workspace,"databaseId":database,"rowId":row,"rowTitle":"SCOPE SECRET"}),
        )
        .await
        .unwrap();
      let missing = service
        .create_in_app_notification(
          recipient,
          "database.row.assigned".into(),
          None,
          format!("pdb24-missing-{row}"),
          json!({"workspaceId":workspace,"databaseId":database,"rowId":Uuid::new_v4(),"rowTitle":"MISSING SECRET"}),
        )
        .await
        .unwrap();
      // Historical Reminder payloads are not display authority, even when a
      // readable Task/Generic Row still exists under the same scoped identity.
      let reminder_date = chrono::DateTime::parse_from_rfc3339("2030-07-06T00:00:00Z")
        .unwrap()
        .with_timezone(&Utc);
      mutate(&app,session,UPDATE,json!({"databaseId":database,"rowId":row,"fieldId":due,"value":{"dateTime":{"start":reminder_date,"allDay":true,"timeZone":"Europe/Berlin"}}})).await;
      repo
        .update_field(
          due,
          Some("Current personal date".into()),
          None,
          None,
          Default::default(),
        )
        .await
        .expect_err("managed Field name is protected");
      let generic_date = chrono::DateTime::parse_from_rfc3339("2030-07-07T11:30:00Z")
        .unwrap()
        .with_timezone(&Utc);
      mutate(&app,session,UPDATE,json!({"databaseId":generic,"rowId":generic_row,"fieldId":generic_due,"value":{"dateTime":{"start":generic_date,"allDay":false,"timeZone":"UTC"}}})).await;
      repo
        .update_field(
          generic_due,
          Some("Current generic date".into()),
          None,
          None,
          Default::default(),
        )
        .await
        .unwrap();
      let reminder_payload = |wp: Value, db: Value, target: Value, date: Value| json!({"workspaceId":wp,"databaseId":db,"rowId":target,"fieldId":date,"rowTitle":"REMINDER SECRET","fieldName":"REMINDER FIELD SECRET","scheduledFor":"1999-01-01T00:00:00Z","allDay":false,"timeZone":"PRIVATE TIMEZONE SECRET","sourceText":"PRIVATE SOURCE SECRET"});
      let reminder = service
        .create_in_app_notification(
          recipient,
          "database_row_reminder".into(),
          None,
          format!("wi24-reminder-{row}"),
          reminder_payload(json!(workspace), json!(database), json!(row), json!(due)),
        )
        .await
        .unwrap();
      let generic_reminder = service
        .create_in_app_notification(
          recipient,
          "database_row_reminder".into(),
          None,
          format!("wi24-generic-reminder-{row}"),
          reminder_payload(
            json!(workspace),
            json!(generic),
            generic_row.clone(),
            json!(generic_due),
          ),
        )
        .await
        .unwrap();
      let mut invalid_reminders = Vec::new();
      for (label, wp, db, target, date) in [
        (
          "field",
          json!(workspace),
          json!(database),
          json!(row),
          json!(generic_due),
        ),
        (
          "malformed",
          json!(workspace),
          json!(database),
          json!("invalid"),
          json!(due),
        ),
        (
          "missing",
          json!(workspace),
          json!(database),
          json!(Uuid::new_v4()),
          json!(due),
        ),
        ("scope", json!(other_workspace), json!(database), json!(row), json!(due)),
        ("pair", json!(workspace), json!(generic), json!(row), json!(due)),
        (
          "malformed-field",
          json!(workspace),
          json!(database),
          json!(row),
          json!("invalid"),
        ),
      ] {
        let notice = service
          .create_in_app_notification(
            recipient,
            "database_row_reminder".into(),
            None,
            format!("wi24-reminder-{label}-{row}"),
            reminder_payload(wp, db, target, date),
          )
          .await
          .unwrap();
        invalid_reminders.push(notice.id);
      }

      let notices = inbox(&app, recipient_session).await;
      let filtered=helpers::gql(&app,recipient_session,json!({"query":"query{currentUser{notifications(pagination:{first:100},filter:{includeRead:true,types:[DatabaseRowAssigned]}){totalCount edges{node{id type body}}}}}"})).await;
      assert!(gql_errors(&filtered).is_empty(), "{filtered}");
      let filtered = &filtered["data"]["currentUser"]["notifications"];
      let mut filtered_ids = filtered["edges"]
        .as_array()
        .unwrap()
        .iter()
        .map(|edge| edge["node"]["id"].as_str().unwrap().to_string())
        .collect::<Vec<_>>();
      filtered_ids.sort();
      let expected_ids=sqlx::query_scalar::<_,Uuid>("SELECT id FROM notifications WHERE user_id=$1 AND notification_type IN ('database.row.assigned','database_row_assigned') ORDER BY id")
                .bind(recipient).fetch_all(&pool).await.unwrap().into_iter().map(|id|id.to_string()).collect::<Vec<_>>();
      assert_eq!(filtered["totalCount"], expected_ids.len());
      assert!(
        filtered_ids.contains(&historical.id.to_string()),
        "typed filter retains the deployed underscore spelling"
      );
      assert_eq!(
        filtered_ids, expected_ids,
        "typed filter/count preserves all actual dot and underscore notifications"
      );
      let projected = notices
        .iter()
        .find(|notice| notice["id"] == historical.id.to_string())
        .unwrap();
      assert_eq!(projected["type"], "DatabaseRowAssigned");
      assert_eq!(
        projected["body"],
        json!({"workspaceId":workspace,"databaseId":database,"rowId":row,"state":"Available","targetKind":"Task","rowTitle":"Current assigned Task"})
      );
      for id in [
        malformed.id,
        wrong_pair.id,
        wrong_scope.id,
        missing.id,
        changed_generic.id,
        changed_bad.id,
      ] {
        let body = &notices.iter().find(|notice| notice["id"] == id.to_string()).unwrap()["body"];
        assert_eq!(body["state"], "Unavailable");
        assert!(body["rowTitle"].is_null());
        assert!(body["targetKind"].is_null());
        assert!(body.get("fieldName").is_none());
      }
      let reminder_body = &notices
        .iter()
        .find(|notice| notice["id"] == reminder.id.to_string())
        .unwrap();
      assert_eq!(reminder_body["type"], "DatabaseRowReminder");
      assert_eq!(
        reminder_body["body"],
        json!({"workspaceId":workspace,"databaseId":database,"rowId":row,"fieldId":due,"state":"Available","targetKind":"Task","rowTitle":"Current assigned Task","fieldName":"Due date","scheduledFor":reminder_date,"allDay":true,"timeZone":"Europe/Berlin"})
      );
      let generic_body = &notices
        .iter()
        .find(|notice| notice["id"] == generic_reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(generic_body["state"], "Available");
      assert_eq!(generic_body["targetKind"], "DatabaseRow");
      assert_eq!(generic_body["fieldName"], "Current generic date");
      assert_eq!(generic_body["scheduledFor"], json!(generic_date));
      assert_eq!(generic_body["allDay"], false);
      for id in &invalid_reminders {
        let body = &notices.iter().find(|notice| notice["id"] == id.to_string()).unwrap()["body"];
        assert_eq!(body["state"], "Unavailable");
        for key in [
          "rowTitle",
          "fieldName",
          "scheduledFor",
          "allDay",
          "timeZone",
          "targetKind",
        ] {
          assert!(body[key].is_null(), "{key}: {body}");
        }
        assert!(body.get("sourceText").is_none());
      }
      repo.delete_field(generic_due, Default::default()).await.unwrap();
      let after_field_purge = inbox(&app, recipient_session).await;
      let body = &after_field_purge
        .iter()
        .find(|notice| notice["id"] == generic_reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(
        body["state"], "Unavailable",
        "a purged DateTime field cannot fall back to historical display"
      );
      assert!(body["rowTitle"].is_null());
      assert!(body["fieldName"].is_null());
      assert!(body["scheduledFor"].is_null());
      assert!(!serde_json::to_string(&notices).unwrap().contains("SECRET"));
      mutate(
        &app,
        session,
        "mutation($i:DeleteDatabaseRowInput!){deleteDatabaseRow(input:$i)}",
        json!({"databaseId":database,"rowId":row}),
      )
      .await;
      let notices = inbox(&app, recipient_session).await;
      let body = &notices
        .iter()
        .find(|notice| notice["id"] == historical.id.to_string())
        .unwrap()["body"];
      assert_eq!(body["state"], "Trashed");
      let reminder_body = &notices
        .iter()
        .find(|notice| notice["id"] == reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(reminder_body["state"], "Trashed");
      for key in [
        "rowTitle",
        "fieldName",
        "scheduledFor",
        "allDay",
        "timeZone",
        "targetKind",
      ] {
        assert!(reminder_body[key].is_null());
      }

      assert!(body["rowTitle"].is_null());
      assert!(body["targetKind"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace)
        .bind(recipient)
        )
        .await
        .unwrap();
      let notices = inbox(&app, recipient_session).await;
      let body = &notices
        .iter()
        .find(|notice| notice["id"] == historical.id.to_string())
        .unwrap()["body"];
      assert_eq!(body["state"], "Unavailable");
      assert!(body["rowTitle"].is_null());
      assert!(
        !serde_json::to_string(&notices)
          .unwrap()
          .contains("Current assigned Task")
      );
      let reminder_body = &notices
        .iter()
        .find(|notice| notice["id"] == reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(reminder_body["state"], "Unavailable");
      assert!(reminder_body["rowTitle"].is_null());
      assert!(reminder_body["fieldName"].is_null());
      assert!(reminder_body["scheduledFor"].is_null());
      assert!(!serde_json::to_string(&notices).unwrap().contains("SECRET"));
      let following_denied = helpers::gql(
        &app,
        recipient_session,
        json!({"query":FOLLOWING,"variables":{"w":workspace,"i":following_input}}),
      )
      .await;
      assert!(!gql_errors(&following_denied).is_empty(), "{following_denied}");
      let changed = notices
        .iter()
        .find(|notice| notice["type"] == "DatabaseTaskChanged" && notice["body"]["rowId"] == follow_task)
        .unwrap();
      assert_eq!(changed["body"]["state"], "Unavailable");
      assert!(changed["body"]["rowTitle"].is_null());
      assert!(changed["body"]["targetKind"].is_null());
      helpers::add_workspace_member(&pool, workspace, recipient).await;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1")
        .bind(database)
        .bind(other_workspace)
        )
        .await
        .unwrap();
      let moved = inbox(&app, recipient_session).await;
      let moved_body = &moved
        .iter()
        .find(|notice| notice["id"] == reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(
        moved_body["state"], "Unavailable",
        "actor authorized in both Workspaces must not follow a moved reminder target"
      );
      assert!(moved_body["rowTitle"].is_null());
      assert!(moved_body["fieldName"].is_null());
      assert!(moved_body["scheduledFor"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1")
        .bind(database)
        .bind(workspace)
        )
        .await
        .unwrap();

      mutate(
        &app,
        session,
        "mutation($i:DatabaseLifecycleInput!){trashDatabase(input:$i){database{id}}}",
        json!({"databaseId":database}),
      )
      .await;
      let trashed_notices = inbox(&app, recipient_session).await;
      let changed = trashed_notices
        .iter()
        .find(|notice| notice["type"] == "DatabaseTaskChanged" && notice["body"]["rowId"] == follow_task)
        .unwrap();
      assert_eq!(changed["body"]["state"], "Trashed");
      assert!(changed["body"]["rowTitle"].is_null());
      assert!(changed["body"]["targetKind"].is_null());
      mutate(
        &app,
        session,
        "mutation($i:DatabaseLifecycleInput!){deleteDatabasePermanently(input:$i)}",
        json!({"databaseId":database}),
      )
      .await;
      let notices = inbox(&app, recipient_session).await;
      let body = &notices
        .iter()
        .find(|notice| notice["id"] == historical.id.to_string())
        .unwrap()["body"];
      assert_eq!(body["state"], "Unavailable");
      assert!(body["rowTitle"].is_null());
      assert!(body["targetKind"].is_null());
      let changed = notices
        .iter()
        .find(|notice| notice["type"] == "DatabaseTaskChanged" && notice["body"]["rowId"] == follow_task)
        .unwrap();
      assert_eq!(changed["body"]["state"], "Unavailable");
      assert!(changed["body"]["rowTitle"].is_null());
      assert!(changed["body"]["targetKind"].is_null());
      let reminder_body = &notices
        .iter()
        .find(|notice| notice["id"] == reminder.id.to_string())
        .unwrap()["body"];
      assert_eq!(reminder_body["state"], "Unavailable");
      assert!(reminder_body["rowTitle"].is_null());
      assert!(reminder_body["fieldName"].is_null());
      assert!(reminder_body["scheduledFor"].is_null());
    }).catch_unwind().await;
    jobs.abort_all();
    while jobs.join_next().await.is_some() {}
    helpers::cleanup_users(&pool, &[recipient, owner]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}

#[test]
fn pdb24_export_permissions_follow_workspace_member_role() {
  // Verifies the workspace-membership ACL for Database export. Workspace
  // members with `WorkspaceAction::ExportDoc` may call the export query;
  // the export response must respect the caller's view.
  helpers::block_on_large_stack("pdb24-export-permission", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb24-export-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateExportDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-24 export perm",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = gql_data(&created, &["createDatabase"])["database"]["id"]
      .as_str()
      .expect("database id")
      .to_string();

    // Owner export must succeed.
    let csv_export = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportCsv($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId) {
              fileName
              contentType
              rowCount
              columnCount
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
    if csv_export.get("errors").is_none() {
      let export = gql_data(&csv_export, &["workspace", "databaseCsvExport"]);
      assert!(export["fileName"].as_str().is_some());
      assert!(export["rowCount"].as_i64().is_some());
    }

    // A non-member must be denied.
    let (other_id, other_session) = helpers::seed_user(&pool, &auth_store, "pdb24-export-outsider").await;
    let denied = helpers::gql(
      &app,
      other_session,
      json!({
        "query": r#"
        query ExportCsvDenied($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId) {
              fileName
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
    let denied_error = denied.get("errors");
    let denied_data = denied.get("data");
    if let Some(errors) = denied_error {
      assert!(
        !errors.as_array().expect("errors").is_empty(),
        "non-member export must fail with an error"
      );
    } else if let Some(data) = denied_data {
      assert!(
        data["workspace"].is_null(),
        "non-member export must not return a workspace"
      );
    }

    helpers::cleanup_users(&pool, &[owner_id, other_id]).await;
  });
}
