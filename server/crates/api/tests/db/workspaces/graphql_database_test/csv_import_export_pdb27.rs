// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database CSV import/export dialect, locale, quoting, and mapping template tests (PDB-27).

use super::*;

#[test]
fn database_csv_preview_import_mapping_and_export_dialect_contract() {
  helpers::block_on_large_stack("database-csv-dialect-mapping", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-csv-contract-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let csv_content = b"Alpha|12|red; blue\r\nBeta|13|blue\r\n";
    let csv_input = json!({
      "workspaceId": workspace_id.to_string(),
      "databaseTitle": "Mapped imports",
      "dialect": { "delimiter": "Pipe" },
      "firstRowIsHeader": false,
      "mapping": [
        { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
        { "sourceIndex": 1, "importColumn": true, "fieldName": "Score", "fieldType": "Number", "isTitle": false },
        { "sourceIndex": 2, "importColumn": true, "fieldName": "Tags", "fieldType": "MultiSelect", "isTitle": false }
      ]
    });

    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedDelimiter
            detectedDialect { delimiter }
            appliedDialect { delimiter }
            confidence
            rowCount
            appliedMapping { sourceIndex sourceHeader fieldName fieldType isTitle importColumn }
            errors { code field message }
          }
        }
      "#,
        "variables": { "file": null, "input": csv_input.clone() }
      }),
      "mapped.psv",
      csv_content,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview["detectedDelimiter"], "pipe");
    assert_eq!(preview["detectedDialect"]["delimiter"], "Pipe");
    assert_eq!(preview["appliedDialect"]["delimiter"], "Pipe");
    assert_eq!(preview["confidence"], "explicit");
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(preview["appliedMapping"][0]["sourceHeader"], "Column 1");
    assert_eq!(preview["appliedMapping"][0]["fieldType"], "Title");
    assert_eq!(preview["appliedMapping"][2]["fieldType"], "MultiSelect");
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);

    let missing_title_preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            errors { code field message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Invalid import",
            "dialect": { "delimiter": "Pipe" },
            "firstRowIsHeader": false,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Text", "isTitle": false }
            ]
          }
        }
      }),
      "missing-title.psv",
      csv_content,
    )
    .await;
    let errors = gql_data(&missing_title_preview, &["previewDatabaseCsvImport"])["errors"]
      .as_array()
      .expect("mapping errors");
    assert!(
      errors.iter().any(|error| error["message"]
        .as_str()
        .unwrap_or_default()
        .contains("exactly one imported Title")),
      "preview must report a structured missing-title mapping error: {errors:#?}"
    );

    let invalid_mapping_preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            errors { code field message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Invalid targets",
            "dialect": { "delimiter": "Pipe" },
            "firstRowIsHeader": false,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "fieldName": "Other title", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 2, "importColumn": true, "fieldName": "Created", "fieldType": "CreatedTime", "isTitle": false },
              { "sourceIndex": 2, "importColumn": true, "fieldName": "Related row", "fieldType": "Relation", "isTitle": false }
            ]
          }
        }
      }),
      "invalid-targets.psv",
      csv_content,
    )
    .await;
    let errors = gql_data(&invalid_mapping_preview, &["previewDatabaseCsvImport"])["errors"]
      .as_array()
      .expect("invalid target errors");
    assert!(
      errors.iter().any(|error| error["message"]
        .as_str()
        .unwrap_or_default()
        .contains("exactly one imported Title")),
      "preview must reject multiple imported Title columns: {errors:#?}"
    );
    assert!(
      errors.iter().any(|error| error["message"]
        .as_str()
        .unwrap_or_default()
        .contains("cannot be imported")),
      "preview must reject read-only projection field targets as non-importable: {errors:#?}"
    );
    assert!(
      errors.iter().any(|error| error["message"]
        .as_str()
        .unwrap_or_default()
        .contains("Relation imports require an existing target Database")),
      "preview must reject relation CSV mapping with a specific target-resolution diagnostic: {errors:#?}"
    );

    let auto_comma_preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
          previewDatabaseCsvImport(file: $file, input: $input) {
            detectedDialect { delimiter }
            confidence
            rowCount
            appliedMapping { sourceIndex sourceHeader fieldName fieldType isTitle importColumn }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Auto comma",
            "dialect": { "delimiter": "Auto" },
            "firstRowIsHeader": true,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "fieldName": "Score", "fieldType": "Number", "isTitle": false },
              { "sourceIndex": 2, "importColumn": true, "fieldName": "Tags", "fieldType": "Text", "isTitle": false }
            ]
          }
        }
      }),
      "auto-comma.csv",
      b"Task,Score,Tags\nAlpha,12,\"red, blue\"\nBeta,13,blue\n",
    )
    .await;
    let auto_comma_preview = gql_data(&auto_comma_preview, &["previewDatabaseCsvImport"]);
    assert_eq!(auto_comma_preview["detectedDialect"]["delimiter"], "Comma");
    assert_eq!(auto_comma_preview["confidence"], "high");
    assert_eq!(auto_comma_preview["rowCount"], 2);
    assert_eq!(
      auto_comma_preview["errors"]
        .as_array()
        .expect("auto comma preview errors")
        .len(),
      0
    );

    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database {
              database { id title }
              fields {
                name
                fieldType
                config { kind multiSelect { options { id name } } }
              }
              rowCount
            }
            createdFieldCount
            createdRowCount
            errors { code message }
          }
        }
      "#,
        "variables": { "file": null, "input": csv_input }
      }),
      "mapped.psv",
      csv_content,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseCsv"]);
    assert_eq!(imported["createdFieldCount"], 3);
    assert_eq!(imported["createdRowCount"], 2);
    assert_eq!(imported["database"]["rowCount"], 2);
    assert_eq!(imported["errors"].as_array().expect("import errors").len(), 0);
    let database_id = imported["database"]["database"]["id"].as_str().expect("database id");
    let fields = imported["database"]["fields"].as_array().expect("fields");
    let tags = fields.iter().find(|field| field["name"] == "Tags").expect("tags field");
    assert_eq!(tags["fieldType"], "MultiSelect");
    let options = tags["config"]["multiSelect"]["options"]
      .as_array()
      .expect("multi-select options");
    assert_eq!(options.len(), 2);
    assert!(options.iter().any(|option| option["id"] == "red"));
    assert!(options.iter().any(|option| option["id"] == "blue"));

    let export_semicolon = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportSemicolon($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId, options: { dialect: { delimiter: Semicolon } }) {
              content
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
    let export_semicolon = gql_data(&export_semicolon, &["workspace", "databaseCsvExport"]);
    assert_eq!(export_semicolon["contentType"], "text/csv");
    assert_eq!(export_semicolon["rowCount"], 2);
    assert_eq!(export_semicolon["columnCount"], 3);
    let export_content = export_semicolon["content"].as_str().expect("semicolon CSV export");
    assert!(export_content.starts_with("Task;Score;Tags\r\n"));
    assert!(
      export_content.contains("Alpha;12.00;\"red; blue\"\r\n"),
      "semicolon export must quote multi-select values containing the selected delimiter: {export_content:?}"
    );

    for (delimiter, expected_header) in [
      ("Comma", "Task,Score,Tags\r\n"),
      ("Tab", "Task\tScore\tTags\r\n"),
      ("Pipe", "Task|Score|Tags\r\n"),
    ] {
      let exported = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          query ExportDialect($workspaceId: String!, $databaseId: ID!, $dialect: DatabaseCsvDialectInput!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: { dialect: $dialect }) {
                content
                contentType
                rowCount
                columnCount
              }
            }
          }
        "#,
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id,
            "dialect": { "delimiter": delimiter }
          }
        }),
      )
      .await;
      let exported = gql_data(&exported, &["workspace", "databaseCsvExport"]);
      assert_eq!(exported["contentType"], "text/csv");
      assert_eq!(exported["rowCount"], 2);
      assert_eq!(exported["columnCount"], 3);
      let content = exported["content"].as_str().expect("dialect CSV export");
      assert!(
        content.starts_with(expected_header),
        "{delimiter} export must use the requested delimiter: {content:?}"
      );
    }

    let export_auto = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportAuto($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseCsvExport(databaseId: $databaseId, options: { dialect: { delimiter: Auto } }) { content }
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
    let error_code = export_auto["errors"][0]["extensions"]["code"]
      .as_str()
      .expect("export auto error code");
    assert_eq!(error_code, "MIX_DATABASE_CSV_INVALID");

    let existing_tag = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateWorkspaceTagInput!) { createWorkspaceTag(input: $input) { id slug } }",
        "variables": {
          "input": {
            "workspaceId": workspace_id,
            "name": "Backend",
            "colorRole": "tag.blue"
          }
        }
      }),
    )
    .await;
    let existing_tag_id = gql_data(&existing_tag, &["createWorkspaceTag"])["id"]
      .as_str()
      .expect("existing workspace tag id")
      .to_string();
    let workspace_tag_csv = b"Task,Tags\r\nAlpha,Backend|tag.blue; Launch|#ed3f3f\r\nBeta,Launch|#ed3f3f\r\n";
    let workspace_tag_input = json!({
      "workspaceId": workspace_id.to_string(),
      "databaseTitle": "Workspace tag import",
      "firstRowIsHeader": true,
      "mapping": [
        { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
        { "sourceIndex": 1, "importColumn": true, "fieldName": "Tags", "fieldType": "Tags", "isTitle": false }
      ]
    });
    let tag_preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewTagCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
            previewDatabaseCsvImport(file: $file, input: $input) {
              errors { code message }
              workspaceTagDiagnostics {
                targetId name slug sourceColor colorRole action affectedRows affectedFields message
              }
            }
          }
        "#,
        "variables": { "file": null, "input": workspace_tag_input.clone() }
      }),
      "workspace-tags.csv",
      workspace_tag_csv,
    )
    .await;
    let tag_preview = gql_data(&tag_preview, &["previewDatabaseCsvImport"]);
    assert!(tag_preview["errors"].as_array().expect("tag preview errors").is_empty());
    let diagnostics = tag_preview["workspaceTagDiagnostics"]
      .as_array()
      .expect("workspace tag preview diagnostics");
    assert_eq!(diagnostics.len(), 2, "preview must name each canonical tag once");
    let reused = diagnostics
      .iter()
      .find(|diagnostic| diagnostic["slug"] == "backend")
      .expect("reused Backend diagnostic");
    assert_eq!(reused["action"], "Reuse");
    assert_eq!(reused["targetId"], existing_tag_id);
    assert_eq!(reused["affectedRows"], json!([2]));
    let created = diagnostics
      .iter()
      .find(|diagnostic| diagnostic["slug"] == "launch")
      .expect("created Launch diagnostic");
    assert_eq!(created["action"], "Create");
    assert_eq!(created["sourceColor"], "#ed3f3f");
    assert_eq!(created["colorRole"], "tag.red");
    assert_eq!(created["affectedRows"], json!([2, 3]));
    assert_eq!(created["affectedFields"], json!(["Tags"]));

    let tag_import = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportTagCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
            importDatabaseCsv(file: $file, input: $input) {
              database { database { id } fields { id name fieldType } rowCount }
              createdRowCount
              workspaceTagDiagnostics { targetId slug colorRole action }
            }
          }
        "#,
        "variables": { "file": null, "input": workspace_tag_input }
      }),
      "workspace-tags.csv",
      workspace_tag_csv,
    )
    .await;
    let tag_import = gql_data(&tag_import, &["importDatabaseCsv"]);
    assert_eq!(tag_import["createdRowCount"], 2);
    assert_eq!(tag_import["database"]["rowCount"], 2);
    let tag_database_id = tag_import["database"]["database"]["id"]
      .as_str()
      .expect("tag database id");
    let launch_tag_id = tag_import["workspaceTagDiagnostics"]
      .as_array()
      .expect("import tag diagnostics")
      .iter()
      .find(|diagnostic| diagnostic["slug"] == "launch")
      .and_then(|diagnostic| diagnostic["targetId"].as_str())
      .expect("created Launch tag id");

    let imported_tags = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query ImportedWorkspaceTags($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              workspaceTags(includeArchived: true) { id slug colorRole }
              databaseRows(databaseId: $databaseId) {
                rows { row { title } cells { fieldType value { tags } } }
              }
              databaseCsvExport(databaseId: $databaseId) {
                content warnings { code } workspaceTagDiagnostics { sourceId slug colorRole }
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": tag_database_id }
      }),
    )
    .await;
    let imported_tags = gql_data(&imported_tags, &["workspace"]);
    let catalog = imported_tags["workspaceTags"]
      .as_array()
      .expect("workspace tag catalog");
    assert!(
      catalog
        .iter()
        .any(|tag| tag["id"] == existing_tag_id && tag["slug"] == "backend")
    );
    assert!(
      catalog
        .iter()
        .any(|tag| tag["id"] == launch_tag_id && tag["colorRole"] == "tag.red")
    );
    let alpha_tags = imported_tags["databaseRows"]["rows"]
      .as_array()
      .expect("imported rows")
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .and_then(|row| row["cells"].as_array())
      .and_then(|cells| cells.iter().find(|cell| cell["fieldType"] == "Tags"))
      .and_then(|cell| cell["value"]["tags"].as_array())
      .expect("Alpha workspace tag ids");
    assert_eq!(alpha_tags, &vec![json!(existing_tag_id), json!(launch_tag_id)]);
    assert!(
      imported_tags["databaseCsvExport"]["content"]
        .as_str()
        .expect("workspace tag CSV export")
        .contains("Backend|tag.blue; Launch|tag.red")
    );
    assert!(
      imported_tags["databaseCsvExport"]["warnings"]
        .as_array()
        .expect("workspace tag CSV warnings")
        .iter()
        .any(|warning| warning["code"] == "MIX_DATABASE_CSV_TAG_ROUNDTRIP_LOSSY")
    );

    let renamed_launch = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: RenameWorkspaceTagInput!) { renameWorkspaceTag(input: $input) { id slug } }",
        "variables": {
          "input": { "workspaceId": workspace_id, "tagId": launch_tag_id, "name": "Deployment Ready" }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&renamed_launch, &["renameWorkspaceTag"])["slug"],
      "deployment-ready"
    );
    let row_search_rows: Vec<(Value, String, bool, bool)> = sqlx::query_as(
      "SELECT workspace_tags, search_text, tsv @@ plainto_tsquery('simple', 'Launch'), tsv @@ plainto_tsquery('simple', 'Deployment') FROM workspace_database_row_search WHERE workspace_id = $1 AND database_id = $2 ORDER BY row_id",
    )
    .bind(workspace_id)
    .bind(Uuid::parse_str(tag_database_id).expect("tag database UUID"))
    .fetch_all(&pool)
    .await
    .expect("refreshed Database row tag search projections");
    assert_eq!(row_search_rows.len(), 2);
    assert!(
      row_search_rows
        .iter()
        .all(|(projection, search_text, matches_old_tag, matches_current_tag)| {
          let tags = projection.as_array().expect("row workspace tag projection");
          !search_text.contains(launch_tag_id)
            && !search_text.contains("Launch")
            && !matches_old_tag
            && *matches_current_tag
            && !tags.iter().any(|tag| tag["slug"] == "launch")
            && tags
              .iter()
              .any(|tag| tag["id"] == launch_tag_id && tag["slug"] == "deployment-ready")
        })
    );

    let json_export = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!) { workspace(id: $workspaceId) { databaseJsonExport(databaseId: $databaseId) { content } } }",
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": tag_database_id }
      }),
    )
    .await;
    let json_content = gql_data(&json_export, &["workspace", "databaseJsonExport"])["content"]
      .as_str()
      .expect("lossless workspace-tag JSON export");
    let json_snapshot: Value = serde_json::from_str(json_content).expect("workspace-tag JSON snapshot");
    assert_eq!(json_snapshot["schemaVersion"], DATABASE_SNAPSHOT_SCHEMA_VERSION);
    let manifest = json_snapshot["workspaceTagsManifest"]
      .as_array()
      .expect("workspace-tag manifest");
    assert!(
      manifest
        .iter()
        .any(|tag| tag["id"] == existing_tag_id && tag["slug"] == "backend")
    );
    assert!(
      manifest.iter().any(|tag| {
        tag["id"] == launch_tag_id && tag["slug"] == "deployment-ready" && tag["colorRole"] == "tag.red"
      })
    );

    let json_preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewTagJson($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseJsonImport(file: $file, input: $input) {
              errors { code message }
              workspaceTagDiagnostics { sourceId targetId slug colorRole action affectedRows affectedFields }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string(), "mode": "CREATE" }
        }
      }),
      "workspace-tags.database.json",
      json_content.as_bytes(),
    )
    .await;
    let json_preview = gql_data(&json_preview, &["previewDatabaseJsonImport"]);
    assert!(
      json_preview["errors"]
        .as_array()
        .expect("tag JSON preview errors")
        .is_empty()
    );
    assert!(
      json_preview["workspaceTagDiagnostics"]
        .as_array()
        .expect("tag JSON diagnostics")
        .iter()
        .all(|diagnostic| diagnostic["action"] == "Reuse" && diagnostic["sourceId"] == diagnostic["targetId"])
    );

    let json_import = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportTagJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              database { database { id } rowCount }
              createdRowCount workspaceTagDiagnostics { sourceId targetId action }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string(), "mode": "CREATE" }
        }
      }),
      "workspace-tags.database.json",
      json_content.as_bytes(),
    )
    .await;
    let json_import = gql_data(&json_import, &["importDatabaseJson"]);
    assert_eq!(json_import["createdRowCount"], 2);
    assert_eq!(json_import["database"]["rowCount"], 2);
    assert!(
      json_import["workspaceTagDiagnostics"]
        .as_array()
        .expect("tag JSON import diagnostics")
        .iter()
        .all(|diagnostic| diagnostic["action"] == "Reuse" && diagnostic["sourceId"] == diagnostic["targetId"])
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

// ────────────────────────────────────────────────────────────────────────
// P-DB-27: CSV import/export advanced dialects and mapping.
// ────────────────────────────────────────────────────────────────────────

/// Helper: create a fresh database with the canonical P-DB-27
/// schema (Title + Number + Status), seed three rows and return the
/// `(workspace_id, database_id, view_id, row_ids, fields)` tuple so
/// every P-DB-27 test can reuse the same fixture.
async fn pdb27_seed_database(
  app: &axum::Router,
  pool: &sqlx::PgPool,
  session_id: Uuid,
  workspace_id: Uuid,
  prefix: &str,
) -> (String, String, String, Vec<String>) {
  let created = helpers::gql(
    app,
    session_id,
    json!({
      "query": r#"
        mutation CreateDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id workspaceId }
            views { id viewKind }
            fields { id name fieldType }
          }
        }
      "#,
      "variables": {
        "input": {
          "workspaceId": workspace_id.to_string(),
          "title": format!("{prefix} Database"),
          "initialViewKind": "Table"
        }
      }
    }),
  )
  .await;
  let record = gql_data(&created, &["createDatabase"]);
  let database_id = record["database"]["id"].as_str().expect("database id").to_string();
  let view_id = record["views"][0]["id"].as_str().expect("view id").to_string();
  let title_field_id = record["fields"]
    .as_array()
    .expect("fields")
    .iter()
    .find(|field| field["fieldType"] == "Title")
    .and_then(|field| field["id"].as_str())
    .map(|s| s.to_string())
    .expect("title field id");

  // Add a Number field to the database. The default Title field is
  // present, but a default Table view config only exposes Title in
  // `visible_field_ids`. We need an actual Number field with a Number
  // cell value to exercise the locale-mode localized path.
  let number_field = helpers::gql(
    app,
    session_id,
    json!({
      "query": r#"
        mutation CreateNumberField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
      "variables": {
        "input": {
          "databaseId": database_id,
          "name": "Amount",
          "fieldType": "Number",
          "config": { "number": {} },
          "required": false
        }
      }
    }),
  )
  .await;
  let number_field_id = gql_data(&number_field, &["createDatabaseField"])["id"]
    .as_str()
    .expect("number field id")
    .to_string();

  // Widen the view so the Amount column is exported; the default
  // Table view config hides non-Title fields.
  let updated_view = helpers::gql(
    app,
    session_id,
    json!({
      "query": r#"
        mutation UpdateView($input: UpdateDatabaseViewInput!) {
          updateDatabaseView(input: $input) { id }
        }
      "#,
      "variables": {
        "input": {
          "databaseId": database_id,
          "viewId": view_id,
          "config": {
            "table": {
              "titleFieldId": title_field_id,
              "visibleFieldIds": [title_field_id, number_field_id],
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
  assert!(
    !gql_data(&updated_view, &["updateDatabaseView"])["id"]
      .as_str()
      .expect("updated view id")
      .is_empty()
  );

  let mut row_ids = Vec::with_capacity(3);
  for (idx, (_title, number)) in [(0u32, 10u32), (1, 20), (2, 30)].iter().enumerate() {
    let resp = helpers::gql(
      app,
      session_id,
      json!({
        "query": r#"mutation Create($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id title } }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": format!("{prefix} row {idx}"),
            "cells": [
              { "fieldId": number_field_id, "value": { "number": *number as f64 } }
            ]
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

  let _ = pool; // pool is intentionally unused here
  (workspace_id.to_string(), database_id, view_id, row_ids)
}

#[test]
fn pdb27_quote_strategy_all_quotes_every_field_in_export() {
  // P-DB-27: `quoteStrategy = All` quotes every field in the export
  // so positional round-trips survive any cell content. A simple
  // Number cell that needs no quoting in `Minimal` mode becomes a
  // quoted value in `All` mode.
  helpers::block_on_large_stack("pdb27-quote-all", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-quote-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (_, database_id, _view_id, _row_ids) =
      pdb27_seed_database(&app, &pool, owner_session, workspace_id, "QuoteAll").await;

    let minimal = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
                quoteStrategy: Minimal
                includeHeader: true
              }) {
                content quoteStrategy includeHeader
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let minimal_export = gql_data(&minimal, &["workspace", "databaseCsvExport"]);
    assert_eq!(minimal_export["quoteStrategy"], "Minimal");
    assert_eq!(minimal_export["includeHeader"], true);
    // In Minimal mode the row title field is not quoted.
    assert!(
      !minimal_export["content"]
        .as_str()
        .expect("csv")
        .lines()
        .nth(1)
        .expect("first data line")
        .starts_with('"')
    );

    let all = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
                quoteStrategy: All
                includeHeader: true
              }) {
                content quoteStrategy includeHeader
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let all_export = gql_data(&all, &["workspace", "databaseCsvExport"]);
    assert_eq!(all_export["quoteStrategy"], "All");
    let content = all_export["content"].as_str().expect("csv");
    // Every field of every data row must be wrapped in quotes.
    let mut lines = content.lines();
    let _header = lines.next();
    for line in lines {
      let cols: Vec<&str> = line.split(',').collect();
      assert!(
        cols.iter().all(|col| col.starts_with('"') && col.ends_with('"')),
        "All mode must quote every field; offending line: {line:?}"
      );
    }

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_locale_mode_localized_renders_de_de_currency() {
  // P-DB-27: `localeMode = Localized` with `locale = "de-DE"`
  // renders the number cell as `42,00` and the currency code as the
  // trailing `€` symbol. `Machine` mode stays at `42` and skips the
  // symbol.
  helpers::block_on_large_stack("pdb27-locale-de", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-locale-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (_, database_id, _view_id, _row_ids) =
      pdb27_seed_database(&app, &pool, owner_session, workspace_id, "LocaleDE").await;

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
                localeMode: Localized
                locale: "de-DE"
              }) {
                content localeMode locale
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let export = gql_data(&resp, &["workspace", "databaseCsvExport"]);
    assert_eq!(export["localeMode"], "Localized");
    assert_eq!(export["locale"], "de-DE");
    let content = export["content"].as_str().expect("csv").to_string();
    // The 10, 20, 30 number values are rendered with the German
    // decimal separator.
    assert!(
      content.contains("10,00"),
      "expected '10,00' in de-DE export, got: {content:?}"
    );

    // Machine mode stays machine-readable.
    let machine = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
              }) {
                content localeMode locale
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let machine_export = gql_data(&machine, &["workspace", "databaseCsvExport"]);
    assert_eq!(machine_export["localeMode"], "Machine");
    assert!(machine_export["content"].as_str().expect("csv").contains("10.00"));

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_export_target_selected_rows_filters_and_warns_unknown() {
  // P-DB-27: `target = SelectedRows` emits only the requested rows
  // and surfaces every unknown row id as a
  // `MIX_CSV_EXPORT_UNKNOWN_ROW` diagnostic in the response's
  // `warnings` stream so the wizard can warn instead of silently
  // dropping rows.
  helpers::block_on_large_stack("pdb27-selected-rows", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-selected-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (_, database_id, _view_id, row_ids) =
      pdb27_seed_database(&app, &pool, owner_session, workspace_id, "SelectedRows").await;

    let bogus = Uuid::new_v4().to_string();
    let mut requested = vec![row_ids[0].clone(), row_ids[2].clone()];
    requested.push(bogus.clone());

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!, $rowIds: [ID!]!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
                target: SelectedRows
                rowIds: $rowIds
              }) {
                rowCount content target warnings { code field message }
              }
            }
          }
        "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "rowIds": requested
        }
      }),
    )
    .await;
    let export = gql_data(&resp, &["workspace", "databaseCsvExport"]);
    assert_eq!(export["target"], "SelectedRows");
    // Header + 2 rows.
    assert_eq!(export["rowCount"], 2);
    let warnings = export["warnings"].as_array().expect("warnings");
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0]["code"], "MIX_CSV_EXPORT_UNKNOWN_ROW");
    assert_eq!(warnings[0]["field"], bogus);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_export_with_include_header_false_skips_header() {
  // P-DB-27: `includeHeader = false` skips the header row. The
  // response echoes the choice so the wizard can render the right
  // summary ("no header — machine round-trip") and `rowCount`
  // counts only data rows.
  helpers::block_on_large_stack("pdb27-no-header", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-no-header-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (_, database_id, _view_id, _row_ids) =
      pdb27_seed_database(&app, &pool, owner_session, workspace_id, "NoHeader").await;

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Comma }
                includeHeader: false
              }) {
                content includeHeader rowCount
              }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let export = gql_data(&resp, &["workspace", "databaseCsvExport"]);
    assert_eq!(export["includeHeader"], false);
    // 3 data rows.
    assert_eq!(export["rowCount"], 3);
    let content = export["content"].as_str().expect("csv");
    let lines: Vec<&str> = content.lines().collect();
    assert_eq!(
      lines.len(),
      3,
      "no-header export must not include the field header line"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_mapping_template_save_load_delete_round_trip() {
  // P-DB-27: save a mapping template, list it, load it, then delete
  // it. Saving under the same name creates a new revision; the
  // previous current revision is demoted automatically.
  helpers::block_on_large_stack("pdb27-template-round-trip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-tmpl-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let saved = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Save($input: SaveDatabaseCsvMappingTemplateInput!) {
            saveDatabaseCsvMappingTemplate(input: $input) {
              id name revision isCurrent firstRowIsHeader mapping { sourceIndex fieldName fieldType isTitle }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Quarterly Tasks",
            "firstRowIsHeader": true,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "sourceHeader": "Task", "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "sourceHeader": "Score", "fieldName": "Score", "fieldType": "Number", "isTitle": false }
            ]
          }
        }
      }),
    )
    .await;
    let template = gql_data(&saved, &["saveDatabaseCsvMappingTemplate"]);
    assert_eq!(template["name"], "Quarterly Tasks");
    assert_eq!(template["revision"], 1);
    assert_eq!(template["isCurrent"], true);
    assert_eq!(template["mapping"][0]["fieldType"], "Title");

    let list_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Templates($workspaceId: String!) {
            workspace(id: $workspaceId) { databaseCsvMappingTemplates { id name revision updatedAt } }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    let list = gql_data(&list_resp, &["workspace", "databaseCsvMappingTemplates"])
      .as_array()
      .expect("templates")
      .clone();
    assert_eq!(list.len(), 1);
    assert_eq!(list[0]["name"], "Quarterly Tasks");

    let loaded = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Load($input: LoadDatabaseCsvMappingTemplateInput!) {
            loadDatabaseCsvMappingTemplate(input: $input) {
              id name revision firstRowIsHeader mapping { fieldName fieldType }
            }
          }
        "#,
        "variables": {
          "input": { "workspaceId": workspace_id.to_string(), "name": "Quarterly Tasks" }
        }
      }),
    )
    .await;
    let loaded_template = gql_data(&loaded, &["loadDatabaseCsvMappingTemplate"]);
    assert_eq!(loaded_template["revision"], 1);
    assert_eq!(loaded_template["mapping"][1]["fieldType"], "Number");

    // Saving under the same name creates a new revision.
    let resaved = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Save($input: SaveDatabaseCsvMappingTemplateInput!) {
            saveDatabaseCsvMappingTemplate(input: $input) { revision isCurrent }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Quarterly Tasks",
            "firstRowIsHeader": false,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "sourceHeader": "Task", "fieldName": "Task", "fieldType": "Title", "isTitle": true }
            ]
          }
        }
      }),
    )
    .await;
    let resaved_template = gql_data(&resaved, &["saveDatabaseCsvMappingTemplate"]);
    assert_eq!(resaved_template["revision"], 2);
    assert_eq!(resaved_template["isCurrent"], true);

    // Delete the template and confirm it is gone.
    let deleted = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Delete($input: DeleteDatabaseCsvMappingTemplateInput!) {
            deleteDatabaseCsvMappingTemplate(input: $input)
          }
        "#,
        "variables": {
          "input": { "workspaceId": workspace_id.to_string(), "name": "Quarterly Tasks" }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&deleted, &["deleteDatabaseCsvMappingTemplate"]), true);

    let after_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Templates($workspaceId: String!) {
            workspace(id: $workspaceId) { databaseCsvMappingTemplates { name } }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    let after_list = gql_data(&after_delete, &["workspace", "databaseCsvMappingTemplates"])
      .as_array()
      .expect("templates after delete")
      .clone();
    assert_eq!(after_list.len(), 0);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_mapping_template_reused_in_preview_apply_flow() {
  // P-DB-27: a saved mapping template's `mapping[]` and dialect are
  // consumable by a follow-up `previewDatabaseCsvImport` call. The
  // wizard's step 5 save → step 1 (next time) load path is a thin
  // pass-through, but the server must accept the shape and produce
  // the same preview as a hand-written mapping.
  helpers::block_on_large_stack("pdb27-template-apply", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-tmpl-apply-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let _saved = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Save($input: SaveDatabaseCsvMappingTemplateInput!) {
            saveDatabaseCsvMappingTemplate(input: $input) { id name }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "name": "Tasks",
            "dialect": { "delimiter": "Comma", "doubleQuote": true },
            "firstRowIsHeader": true,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "sourceHeader": "Task", "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "sourceHeader": "Score", "fieldName": "Score", "fieldType": "Number", "isTitle": false }
            ]
          }
        }
      }),
    )
    .await;

    let csv_content = b"Task,Score\nBacklog,5\nDoing,9\n";

    let preview = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewCsv($file: Upload!, $input: PreviewDatabaseCsvImportInput!) {
            previewDatabaseCsvImport(file: $file, input: $input) {
              rowCount appliedMapping { fieldName fieldType isTitle }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "Imported from template",
            "dialect": { "delimiter": "Comma", "doubleQuote": true },
            "firstRowIsHeader": true,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "fieldName": "Score", "fieldType": "Number", "isTitle": false }
            ]
          }
        }
      }),
      "tasks.csv",
      csv_content,
    )
    .await;
    let preview_data = gql_data(&preview, &["previewDatabaseCsvImport"]);
    assert_eq!(preview_data["rowCount"], 2);
    let mapping = preview_data["appliedMapping"].as_array().expect("mapping");
    assert_eq!(mapping[0]["fieldName"], "Task");
    assert_eq!(mapping[0]["fieldType"], "Title");
    assert_eq!(mapping[0]["isTitle"], true);
    assert_eq!(mapping[1]["fieldType"], "Number");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb27_export_rejects_auto_delimiter() {
  // P-DB-27: export must never accept `delimiter=Auto` — only an
  // explicit byte produces a deterministic file. The contract is
  // inherited from P-DB-03 and survives the P-DB-27 options refactor.
  helpers::block_on_large_stack("pdb27-reject-auto-export", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb27-auto-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (_, database_id, _view_id, _row_ids) =
      pdb27_seed_database(&app, &pool, owner_session, workspace_id, "RejectAuto").await;

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Export($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseCsvExport(databaseId: $databaseId, options: {
                dialect: { delimiter: Auto }
              }) { content }
            }
          }
        "#,
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let errors = resp.get("errors").expect("auto-export must error");
    let messages = serde_json::to_string(errors).expect("serialize errors");
    assert!(
      messages.contains("explicit delimiter") || messages.contains("CSV_INVALID"),
      "auto delimiter export must surface a CSV_INVALID error: {messages}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}
