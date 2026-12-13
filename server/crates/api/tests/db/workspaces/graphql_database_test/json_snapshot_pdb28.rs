// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database JSON snapshot export, preview, merge, replace, and portable content tests (PDB-28).

use super::*;

#[test]
fn database_json_snapshot_export_preview_and_import_roundtrip_contract() {
  helpers::block_on_large_stack("database-json-snapshot-roundtrip", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-json-contract-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let csv_input = json!({
      "workspaceId": workspace_id.to_string(),
      "databaseTitle": "Snapshot source",
      "dialect": { "delimiter": "Comma" },
      "firstRowIsHeader": true,
      "mapping": [
        { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
        { "sourceIndex": 1, "importColumn": true, "fieldName": "Done", "fieldType": "Checkbox", "isTitle": false },
        { "sourceIndex": 2, "importColumn": true, "fieldName": "Link", "fieldType": "Url", "isTitle": false }
      ]
    });
    let imported = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database { database { id title } rowCount fields { id name fieldType } }
          }
        }
      "#,
        "variables": { "file": null, "input": csv_input }
      }),
      "snapshot-source.csv",
      b"Task,Done,Link\nAlpha,true,https://example.com/a\nBeta,false,https://example.com/b\n",
    )
    .await;
    let database_id = gql_data(&imported, &["importDatabaseCsv"])["database"]["database"]["id"]
      .as_str()
      .expect("imported database id")
      .to_string();
    let score_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateNumberField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Score",
            "fieldType": "Number",
            "config": { "number": {} },
            "required": false
          }
        }
      }),
    )
    .await;
    let score_field_id = gql_data(&score_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("Score field id")
      .to_string();

    let rich_text_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRichTextField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Brief",
            "fieldType": "RichText",
            "config": { "richText": { "maxPlainTextBytes": 1024 } },
            "required": false
          }
        }
      }),
    )
    .await;
    let rich_text_field_id = gql_data(&rich_text_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("Brief field id")
      .to_string();

    let relation_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRelationField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Related",
            "fieldType": "Relation",
            "config": {
              "relation": {
                "targetDatabaseId": database_id,
                "allowMultiple": true
              }
            },
            "required": false
          }
        }
      }),
    )
    .await;
    let relation_field_id = gql_data(&relation_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("Related field id")
      .to_string();

    let formula_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFormulaField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Score x2",
            "fieldType": "Formula",
            "config": {
              "formula": {
                "expression": "[Score] * 2",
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
    let _formula_field_id = gql_data(&formula_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("Score x2 field id")
      .to_string();

    let rollup_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateRollupField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Related score",
            "fieldType": "Rollup",
            "config": {
              "rollup": {
                "sourceRelationFieldId": relation_field_id,
                "targetFieldId": score_field_id,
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
    let _rollup_field_id = gql_data(&rollup_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("Related score field id")
      .to_string();

    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query SourceRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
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
    let source_rows = gql_data(&imported_rows, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("source rows");
    let alpha_row_id = source_rows
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .and_then(|row| row["row"]["id"].as_str())
      .expect("Alpha row id")
      .to_string();
    let beta_row_id = source_rows
      .iter()
      .find(|row| row["row"]["title"] == "Beta")
      .and_then(|row| row["row"]["id"].as_str())
      .expect("Beta row id")
      .to_string();

    for (row_id, score) in [(alpha_row_id.as_str(), 4.0), (beta_row_id.as_str(), 6.0)] {
      let score_update = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation UpdateScore($input: UpdateDatabaseCellValueInput!) {
            updateDatabaseCellValue(input: $input) { fieldId }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "rowId": row_id,
              "fieldId": score_field_id,
              "value": { "number": score }
            }
          }
        }),
      )
      .await;
      let _ = gql_data(&score_update, &["updateDatabaseCellValue"]);
    }

    let rich_text_document = json!({
      "type": "doc",
      "content": [{
        "type": "paragraph",
        "content": [
          { "type": "text", "text": "Bold", "marks": [{ "type": "bold" }] },
          { "type": "text", "text": " italic", "marks": [{ "type": "italic" }] },
          { "type": "text", "text": " strike", "marks": [{ "type": "strike" }] },
          { "type": "text", "text": " code", "marks": [{ "type": "code" }] },
          { "type": "hardBreak" },
          { "type": "text", "text": "link", "marks": [{
            "type": "link", "attrs": { "href": "https://example.test/spec" }
          }] }
        ]
      }]
    });
    let rich_text_update = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateRichText($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": alpha_row_id,
            "fieldId": rich_text_field_id,
            "value": { "richText": { "document": rich_text_document.clone() } }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&rich_text_update, &["updateDatabaseCellValue"]);

    let relation_update = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation UpdateRelation($input: UpdateDatabaseCellValueInput!) {
          updateDatabaseCellValue(input: $input) { fieldId }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": alpha_row_id,
            "fieldId": relation_field_id,
            "value": { "relation": [beta_row_id] }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&relation_update, &["updateDatabaseCellValue"]);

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
    service
      .projection
      .recompute_stale_formulas(Some(workspace_id), 10, 10, "json_roundtrip_formula")
      .await
      .expect("JSON roundtrip formula recompute");
    service
      .projection
      .recompute_stale_rollups(Some(workspace_id), 10, 10, "json_roundtrip_rollup")
      .await
      .expect("JSON roundtrip rollup recompute");

    let before = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ListDatabases($workspaceId: String!) {
          workspace(id: $workspaceId) { databases(first: 20) { id } }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    let before_count = gql_data(&before, &["workspace"])["databases"]
      .as_array()
      .expect("database list before JSON preview")
      .len();

    let exported = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ExportJson($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseJsonExport(databaseId: $databaseId) {
              fileName
              contentType
              content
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
    let export = gql_data(&exported, &["workspace", "databaseJsonExport"]);
    assert_eq!(export["contentType"], "application/json");
    assert!(
      export["fileName"]
        .as_str()
        .expect("JSON export filename")
        .ends_with(".database.json"),
      "JSON export must use a product-specific snapshot extension"
    );
    let content = export["content"].as_str().expect("JSON snapshot content");
    let snapshot: Value = serde_json::from_str(content).expect("JSON snapshot must be parseable");
    assert_eq!(snapshot["schemaVersion"], DATABASE_SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(snapshot["database"]["title"], "Snapshot source");
    assert_eq!(snapshot["database"]["rows"].as_array().expect("snapshot rows").len(), 2);
    assert!(
      snapshot["database"]["fields"]
        .as_array()
        .expect("snapshot fields")
        .iter()
        .any(|field| field["name"] == "Link" && field["fieldType"] == "url"),
      "JSON snapshot must preserve supported field schema: {snapshot:#}"
    );
    let snapshot_fields = snapshot["database"]["fields"].as_array().expect("snapshot fields");
    assert!(
      snapshot_fields
        .iter()
        .any(|field| field["name"] == "Related" && field["fieldType"] == "relation"),
      "JSON snapshot must preserve Relation field schema: {snapshot:#}"
    );
    assert!(
      snapshot_fields
        .iter()
        .any(|field| field["name"] == "Score x2" && field["fieldType"] == "formula"),
      "JSON snapshot must preserve Formula field schema: {snapshot:#}"
    );
    assert!(
      snapshot_fields
        .iter()
        .any(|field| field["name"] == "Related score" && field["fieldType"] == "rollup"),
      "JSON snapshot must preserve Rollup field schema: {snapshot:#}"
    );
    assert!(
      snapshot_fields
        .iter()
        .any(|field| field["name"] == "Brief" && field["fieldType"] == "rich_text"),
      "JSON snapshot must preserve RichText field schema: {snapshot:#}"
    );
    let alpha_snapshot_row = snapshot["database"]["rows"]
      .as_array()
      .expect("snapshot rows")
      .iter()
      .find(|row| row["title"] == "Alpha")
      .expect("Alpha snapshot row");
    assert!(
      alpha_snapshot_row["cells"]
        .as_array()
        .expect("Alpha snapshot cells")
        .iter()
        .any(|cell| cell["fieldType"] == "relation"
          && cell["value"]["kind"] == "relation"
          && cell["value"]["value"].as_array().expect("relation local ids").len() == 1),
      "JSON snapshot must export same-Database relation cells with portable local row ids: {snapshot:#}"
    );
    let rich_text_snapshot_cell = alpha_snapshot_row["cells"]
      .as_array()
      .expect("Alpha snapshot cells")
      .iter()
      .find(|cell| cell["fieldType"] == "rich_text")
      .expect("RichText snapshot cell");
    assert_eq!(rich_text_snapshot_cell["value"]["kind"], "domain");
    assert_eq!(rich_text_snapshot_cell["value"]["value"]["kind"], "rich_text");
    assert_eq!(
      rich_text_snapshot_cell["value"]["value"]["value"]["plainText"],
      "Bold italic strike code\nlink"
    );
    assert_eq!(
      rich_text_snapshot_cell["value"]["value"]["value"]["document"], rich_text_document,
      "JSON snapshot must preserve every canonical RichText mark and hard break"
    );
    assert!(
      alpha_snapshot_row["projections"]
        .as_array()
        .expect("Alpha snapshot projections")
        .iter()
        .any(|cell| cell["fieldType"] == "formula"
          && cell["value"]["kind"] == "domain"
          && cell["value"]["value"]["kind"] == "formula"),
      "JSON snapshot must export Formula projections as read-only projections: {snapshot:#}"
    );
    assert!(
      alpha_snapshot_row["projections"]
        .as_array()
        .expect("Alpha snapshot projections")
        .iter()
        .any(|cell| cell["fieldType"] == "rollup"
          && cell["value"]["kind"] == "domain"
          && cell["value"]["value"]["kind"] == "rollup"),
      "JSON snapshot must export Rollup projections as read-only projections: {snapshot:#}"
    );

    let preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewJson($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
          previewDatabaseJsonImport(file: $file, input: $input) {
            schemaVersion
            title
            fieldCount
            viewCount
            rowCount
            templateCount
            errors { code path message }
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "snapshot-source.database.json",
      content.as_bytes(),
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseJsonImport"]);
    assert_eq!(preview["schemaVersion"], DATABASE_SNAPSHOT_SCHEMA_VERSION);
    assert_eq!(preview["title"], "Snapshot source");
    assert_eq!(preview["fieldCount"], 8);
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(preview["errors"].as_array().expect("preview errors").len(), 0);

    let after_preview = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ListDatabases($workspaceId: String!) {
          workspace(id: $workspaceId) { databases(first: 20) { id } }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    let after_preview_count = gql_data(&after_preview, &["workspace"])["databases"]
      .as_array()
      .expect("database list after JSON preview")
      .len();
    assert_eq!(
      after_preview_count, before_count,
      "JSON preview must not write a database"
    );

    let imported_json = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportJson($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) {
            database { database { id title } rowCount fields { id name fieldType } views { name viewKind } }
            createdFieldCount
            createdViewCount
            createdRowCount
            warnings { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "snapshot-source.database.json",
      content.as_bytes(),
    )
    .await;
    let imported_json = gql_data(&imported_json, &["importDatabaseJson"]);
    assert_ne!(
      imported_json["database"]["database"]["id"].as_str(),
      Some(database_id.as_str())
    );
    assert_eq!(imported_json["database"]["database"]["title"], "Snapshot source");
    assert_eq!(imported_json["database"]["rowCount"], 2);
    assert_eq!(imported_json["createdFieldCount"], 8);
    assert_eq!(imported_json["createdRowCount"], 2);
    let imported_json_fields = imported_json["database"]["fields"]
      .as_array()
      .expect("imported JSON fields");
    assert!(
      imported_json_fields
        .iter()
        .any(|field| field["name"] == "Link" && field["fieldType"] == "Url"),
      "JSON import must recreate supported field schema: {imported_json:#}"
    );
    let imported_relation_field_id = imported_json_fields
      .iter()
      .find(|field| field["name"] == "Related" && field["fieldType"] == "Relation")
      .and_then(|field| field["id"].as_str())
      .expect("imported Relation field id")
      .to_string();
    let imported_rich_text_field_id = imported_json_fields
      .iter()
      .find(|field| field["name"] == "Brief" && field["fieldType"] == "RichText")
      .and_then(|field| field["id"].as_str())
      .expect("imported RichText field id")
      .to_string();
    assert!(
      imported_json_fields
        .iter()
        .any(|field| field["name"] == "Score x2" && field["fieldType"] == "Formula"),
      "JSON import must recreate Formula field schema: {imported_json:#}"
    );
    assert!(
      imported_json_fields
        .iter()
        .any(|field| field["name"] == "Related score" && field["fieldType"] == "Rollup"),
      "JSON import must recreate Rollup field schema: {imported_json:#}"
    );

    let imported_database_id = imported_json["database"]["database"]["id"]
      .as_str()
      .expect("imported JSON database id");
    let imported_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ImportedRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows {
                row { title }
                cells {
                  fieldId
                  value {
                    kind
                    relation
                    relationTargets { title redacted deleted }
                    richText { plainText document }
                  }
                }
              }
            }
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
    let imported_alpha = gql_data(&imported_rows, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("imported rows")
      .iter()
      .find(|row| row["row"]["title"] == "Alpha")
      .expect("imported Alpha row")
      .clone();
    let imported_relation_cell = imported_alpha["cells"]
      .as_array()
      .expect("imported Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_relation_field_id)
      .expect("imported relation cell");
    assert_eq!(imported_relation_cell["value"]["kind"], "Relation");
    assert_eq!(
      imported_relation_cell["value"]["relation"]
        .as_array()
        .expect("relation ids")
        .len(),
      1
    );
    let imported_target = &imported_relation_cell["value"]["relationTargets"][0];
    assert_eq!(imported_target["title"], "Beta");
    assert_eq!(imported_target["redacted"], false);
    assert_eq!(imported_target["deleted"], false);
    let imported_rich_text_cell = imported_alpha["cells"]
      .as_array()
      .expect("imported Alpha cells")
      .iter()
      .find(|cell| cell["fieldId"] == imported_rich_text_field_id)
      .expect("imported RichText cell");
    assert_eq!(
      imported_rich_text_cell["value"]["richText"]["plainText"],
      "Bold italic strike code\nlink"
    );
    assert_eq!(
      imported_rich_text_cell["value"]["richText"]["document"], rich_text_document,
      "JSON import must preserve canonical RichText marks"
    );

    let mut invalid_rich_text_snapshot = snapshot.clone();
    let invalid_cell = invalid_rich_text_snapshot["database"]["rows"]
      .as_array_mut()
      .expect("mutable snapshot rows")
      .iter_mut()
      .find(|row| row["title"] == "Alpha")
      .and_then(|row| row["cells"].as_array_mut())
      .and_then(|cells| cells.iter_mut().find(|cell| cell["fieldType"] == "rich_text"))
      .expect("mutable RichText snapshot cell");
    invalid_cell["value"]["value"]["value"]["document"] = json!({
      "type": "doc",
      "content": [{ "type": "heading", "content": [] }]
    });
    let invalid_import = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportInvalidRichText($file: Upload!, $input: ImportDatabaseJsonInput!) {
          importDatabaseJson(file: $file, input: $input) { createdRowCount }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "invalid-rich-text.database.json",
      invalid_rich_text_snapshot.to_string().as_bytes(),
    )
    .await;
    assert_eq!(
      invalid_import["errors"][0]["extensions"]["code"], "MIX_DATABASE_RICH_TEXT_INVALID",
      "unsupported RichText snapshot payloads must fail at the canonical normalizer: {invalid_import:#}"
    );
    let after_invalid_import = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query ListDatabasesAfterInvalid($workspaceId: String!) {
          workspace(id: $workspaceId) { databases(first: 20) { id } }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&after_invalid_import, &["workspace"])["databases"]
        .as_array()
        .expect("database list after invalid RichText import")
        .len(),
      before_count + 1,
      "invalid RichText import must roll back the entire new Database"
    );

    let unsupported = snapshot
      .as_object()
      .map(|object| {
        let mut clone = object.clone();
        clone.insert("schemaVersion".to_string(), json!(999));
        Value::Object(clone)
      })
      .expect("snapshot object");
    let unsupported_preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation PreviewJson($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
          previewDatabaseJsonImport(file: $file, input: $input) {
            errors { code path message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "unsupported.database.json",
      unsupported.to_string().as_bytes(),
    )
    .await;
    let errors = gql_data(&unsupported_preview, &["previewDatabaseJsonImport"])["errors"]
      .as_array()
      .expect("unsupported version errors");
    assert!(
      errors
        .iter()
        .any(|error| error["code"] == "MIX_DATABASE_JSON_UNSUPPORTED_VERSION"),
      "preview must reject unsupported major JSON snapshot versions: {errors:#?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_export_includes_files_manifest_for_files_field_cells() {
  // P-DB-28: exporting a Database with a `Files` field populates
  // `filesManifest` with one entry per distinct `blob_key` and the
  // GraphQL export payload surfaces the snapshot via the standard
  // `databaseJsonExport` endpoint.
  helpers::block_on_large_stack("pdb28-files-manifest", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-files-manifest-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Create($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              views { id }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Files manifest source",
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
    let files_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateFilesField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id fieldType }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Attachments",
            "fieldType": "Files",
            "config": {
              "files": {
                "allowedMimeCategories": ["Any"],
                "maxItemCount": 5,
                "maxItemSize": 1048576,
                "previewPolicy": "Auto"
              }
            },
            "required": false
          }
        }
      }),
    )
    .await;
    let files_field_id = gql_data(&files_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("files field id")
      .to_string();
    // P-DB-28: pre-register both blob references in the workspace
    // `blobs` table so the Files-cell write passes the
    // `MIX_DATABASE_FILES_INVALID` check that enforces blob keys are
    // known to the workspace.
    for (blob_key, mime, size) in [
      ("blob-1", "text/markdown", 1234_i64),
      ("blob-2", "image/png", 98_765_i64),
    ] {
      let full_key = format!("pdb28-files-manifest/{blob_key}");
      sqlx::query(
        "INSERT INTO blobs (workspace_id, key, size, mime, status, created_at, updated_at)
         VALUES ($1, $2, $3, $4, 'completed', now(), now())
         ON CONFLICT (workspace_id, key) DO NOTHING",
      )
      .bind(workspace_id)
      .bind(&full_key)
      .bind(size)
      .bind(mime)
      .execute(&pool)
      .await
      .expect("seed blob metadata");
    }
    // Write a row with a Files cell that has two distinct blob keys.
    let create_row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation CreateRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells { fieldId value { kind } }
          }
        }"#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Sample row",
            "cells": [
              {
                "fieldId": files_field_id,
                "value": {
                  "files": {
                    "files": [
                      { "blobKey": "pdb28-files-manifest/blob-1", "name": "spec.md", "mime": "text/markdown", "size": 1234 },
                      { "blobKey": "pdb28-files-manifest/blob-2", "name": "diagram.png", "mime": "image/png", "size": 98765 }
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
    if let Some(errors) = create_row_resp.get("errors") {
      panic!("row with Files cell failed to create: {errors:#}");
    }
    let created_row = gql_data(&create_row_resp, &["createDatabaseRow"]);
    assert_eq!(created_row["cells"][0]["value"]["kind"], "Files");
    let exported = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query ExportJson($workspaceId: String!, $databaseId: ID!) {
            workspace(id: $workspaceId) {
              databaseJsonExport(databaseId: $databaseId) { content }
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
    let content = gql_data(&exported, &["workspace", "databaseJsonExport"])["content"]
      .as_str()
      .expect("export content");
    let snapshot: Value = serde_json::from_str(content).expect("JSON snapshot must parse");
    let manifest = snapshot["filesManifest"].as_array().expect("filesManifest array");
    assert_eq!(
      manifest.len(),
      2,
      "filesManifest must dedupe by blob_key and list every distinct blob: {snapshot:#}"
    );
    let blob_keys: Vec<&str> = manifest
      .iter()
      .map(|entry| entry["blobKey"].as_str().expect("blobKey"))
      .collect();
    assert_eq!(blob_keys, vec!["asset_0", "asset_1"]);
    let first = manifest
      .iter()
      .find(|entry| entry["name"] == "spec.md")
      .expect("blob-1 entry");
    assert_eq!(first["blobKey"], "asset_0");
    assert_eq!(first["name"], "spec.md");
    assert_eq!(first["mime"], "text/markdown");
    assert_eq!(first["size"], 1234);
    assert_eq!(first["fieldName"], "Attachments");
    assert!(
      first["rowId"].is_string(),
      "filesManifest entries must carry row context for diagnostics"
    );
    let _ = files_field_id;

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb38b_portable_row_and_template_content_preview_apply_and_link_contract() {
  helpers::block_on_large_stack("pdb38b-portable-content", || async {
    let _template_guard = helpers::TEMPLATE_REGISTRY_LOCK
      .get_or_init(|| std::sync::Mutex::new(()))
      .lock()
      .unwrap_or_else(|poisoned| poisoned.into_inner());
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb38b-portable-content-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
    let source_blocks = serde_json::from_value::<Vec<yjs::PortableSnapshotBlock>>(json!([
      {
        "id": "source-paragraph",
        "flavour": "myoxus:paragraph",
        "children": [],
        "props": {
          "text": {
            "$virgultum:internal:text$": true,
            "delta": [
              { "insert": "Links to " },
              {
                "insert": "Target",
                "attributes": {
                  "reference": {
                    "type": "LinkedPage",
                    "pageId": "myoxus-snapshot-document:row-content-target",
                    "mode": "page"
                  }
                }
              },
              { "insert": "." }
            ]
          }
        }
      }
    ]))
    .expect("portable source blocks");
    let source_update = yjs::snapshot_blocks_to_yjs(&source_blocks).expect("source Yjs update");
    let target_update = yjs::markdown_to_yjs("Target body", "Target content.").expect("target Yjs update");
    let template_update =
      yjs::markdown_to_yjs("Template body", "Portable template content.").expect("template Yjs update");
    let source_template_id = Uuid::new_v4();
    let snapshot = json!({
      "schemaVersion": 3,
      "exportedAt": "2026-07-12T00:00:00Z",
      "source": { "product": "myoxus", "format": "database-json-snapshot" },
      "database": {
        "id": "database_0",
        "title": "Portable content contract",
        "description": null,
        "fields": [
          { "id": "field_0", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false }
        ],
        "views": [],
        "rows": [
          {
            "id": "row_source",
            "title": "Source",
            "position": 0,
            "contentDocument": {
              "documentKey": "row-content-source",
              "title": "Source body",
              "yjsUpdateBase64": STANDARD.encode(&source_update),
              "assetKeys": []
            },
            "cells": [],
            "projections": []
          },
          {
            "id": "row_target",
            "title": "Target",
            "position": 1,
            "contentDocument": {
              "documentKey": "row-content-target",
              "title": "Target body",
              "yjsUpdateBase64": STANDARD.encode(&target_update),
              "assetKeys": []
            },
            "cells": [],
            "projections": []
          }
        ],
        "rowTemplates": [
          {
            "id": "row_template_0",
            "templateId": source_template_id,
            "rowKind": "record",
            "name": "Portable template",
            "description": null,
            "position": 0,
            "enabled": true,
            "isDefault": true,
            "contentDocument": {
              "documentKey": "row-template-content-0",
              "title": "Template body",
              "yjsUpdateBase64": STANDARD.encode(&template_update),
              "assetKeys": []
            },
            "initialCellValues": {}
          }
        ]
      },
      "databases": [],
      "filesManifest": []
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("portable snapshot serialises");
    let docs_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count documents before preview");
    let databases_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count Databases before preview");
    let templates_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM template_catalog_entries")
      .fetch_one(&pool)
      .await
      .expect("count templates before preview");

    let preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation PreviewPortableContent($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseJsonImport(file: $file, input: $input) {
              rowCount
              templateCount
              errors { code path message }
            }
          }
        "#,
        "variables": { "file": null, "input": { "workspaceId": workspace_id.to_string() } }
      }),
      "portable-content.database.json",
      &snapshot_bytes,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseJsonImport"]);
    assert_eq!(preview["rowCount"], 2);
    assert_eq!(preview["templateCount"], 1);
    assert_eq!(preview["errors"], json!([]));
    let docs_after_preview: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count documents after preview");
    let databases_after_preview: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count Databases after preview");
    let templates_after_preview: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM template_catalog_entries")
      .fetch_one(&pool)
      .await
      .expect("count templates after preview");
    assert_eq!(docs_after_preview, docs_before, "Preview must not create documents");
    assert_eq!(
      databases_after_preview, databases_before,
      "Preview must not create Databases"
    );
    assert_eq!(
      templates_after_preview, templates_before,
      "Preview must not create templates"
    );

    let imported = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportPortableContent($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              database { database { id } rowCount }
              createdRowCount
              createdTemplateCount
            }
          }
        "#,
        "variables": { "file": null, "input": { "workspaceId": workspace_id.to_string() } }
      }),
      "portable-content.database.json",
      &snapshot_bytes,
    )
    .await;
    let imported = gql_data(&imported, &["importDatabaseJson"]);
    assert_eq!(imported["createdRowCount"], 2);
    assert_eq!(imported["createdTemplateCount"], 1);
    let database_id = Uuid::parse_str(
      imported["database"]["database"]["id"]
        .as_str()
        .expect("imported Database id"),
    )
    .expect("imported Database UUID");
    let imported_rows: Vec<(String, Option<Uuid>)> =
      sqlx::query_as("SELECT title, doc_id FROM workspace_database_rows WHERE database_id = $1 ORDER BY title")
        .bind(database_id)
        .fetch_all(&pool)
        .await
        .expect("imported Row content associations");
    assert_eq!(imported_rows.len(), 2);
    let source_document_id = imported_rows
      .iter()
      .find(|(title, _)| title == "Source")
      .and_then(|(_, document_id)| *document_id)
      .expect("Source content document");
    let target_document_id = imported_rows
      .iter()
      .find(|(title, _)| title == "Target")
      .and_then(|(_, document_id)| *document_id)
      .expect("Target content document");
    assert_ne!(source_document_id, target_document_id);

    let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
    let source_persisted = doc_service
      .load_full_doc(workspace_id, source_document_id)
      .await
      .expect("load imported Source content");
    let references = yjs::extract_document_references_from_yjs(&source_persisted).expect("extract imported links");
    assert_eq!(references.occurrences.len(), 1);
    assert_eq!(
      references.occurrences[0].raw_target_doc_id,
      target_document_id.to_string()
    );
    let resource_values = yjs::collect_yjs_resource_values(&source_persisted).expect("inspect persisted resources");
    assert!(
      resource_values
        .iter()
        .all(|value| !value.starts_with("myoxus-snapshot-")),
      "reserved snapshot URIs must not persist: {resource_values:#?}"
    );

    let (row_template_id, template_document_id): (Uuid, Uuid) = sqlx::query_as(
      r#"
        SELECT rt.id, i.workspace_doc_id
        FROM workspace_database_row_templates rt
        JOIN workspace_template_instances i
          ON i.workspace_id = rt.workspace_id AND i.template_id = rt.template_id
        WHERE rt.database_id = $1
      "#,
    )
    .bind(database_id)
    .fetch_one(&pool)
    .await
    .expect("portable Row-template materialization");
    let applied = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ApplyPortableRowTemplate($input: CreateDatabaseRowFromTemplateInput!) {
            createDatabaseRowFromTemplate(input: $input) {
              row { id title contentDocument { documentId state title } }
            }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowTemplateId": row_template_id,
            "title": "Applied portable template"
          }
        }
      }),
    )
    .await;
    let applied_row = gql_data(&applied, &["createDatabaseRowFromTemplate", "row"]);
    assert_eq!(applied_row["contentDocument"]["state"], "Available");
    let applied_document_id = Uuid::parse_str(
      applied_row["contentDocument"]["documentId"]
        .as_str()
        .expect("applied content document id"),
    )
    .expect("applied content document UUID");
    assert_ne!(applied_document_id, template_document_id);
    let applied_update = doc_service
      .load_full_doc(workspace_id, applied_document_id)
      .await
      .expect("load applied template body");
    let applied_text = yjs::extract_text_from_yjs(&applied_update).expect("extract applied template body");
    assert!(
      applied_text.markdown.contains("Portable template content"),
      "applied Row-template body lost imported content: {applied_text:#?}"
    );

    // Force the repository's late duplicate-template rejection after all
    // content documents and registry records have been materialized. The
    // service must compensate every side effect outside the SQL transaction.
    let mut failing_snapshot = snapshot.clone();
    let mut duplicate_template = failing_snapshot["database"]["rowTemplates"][0].clone();
    duplicate_template["contentDocument"]["documentKey"] = json!("row-template-content-duplicate");
    failing_snapshot["database"]["rowTemplates"]
      .as_array_mut()
      .expect("failing Row-template list")
      .push(duplicate_template);
    let failing_snapshot_bytes = serde_json::to_vec(&failing_snapshot).expect("failing snapshot serialises");
    let docs_before_failure: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count documents before rollback probe");
    let databases_before_failure: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count Databases before rollback probe");
    let templates_before_failure: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM template_catalog_entries")
      .fetch_one(&pool)
      .await
      .expect("count templates before rollback probe");
    let failed_import = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation ImportInvalidPortableContent($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              database { database { id } }
            }
          }
        "#,
        "variables": { "file": null, "input": { "workspaceId": workspace_id.to_string() } }
      }),
      "invalid-portable-content.database.json",
      &failing_snapshot_bytes,
    )
    .await;
    assert!(
      !gql_errors(&failed_import).is_empty(),
      "duplicate imported Row-template ids must fail: {failed_import:#}"
    );
    let docs_after_failure: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("count documents after rollback probe");
    let databases_after_failure: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_databases WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count Databases after rollback probe");
    let templates_after_failure: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM template_catalog_entries")
      .fetch_one(&pool)
      .await
      .expect("count templates after rollback probe");
    assert_eq!(docs_after_failure, docs_before_failure, "failed Apply leaked documents");
    assert_eq!(
      databases_after_failure, databases_before_failure,
      "failed Apply leaked a Database"
    );
    assert_eq!(
      templates_after_failure, templates_before_failure,
      "failed Apply leaked Template Registry records"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_preview_reports_missing_file_manifest_diagnostics() {
  // P-DB-28: importing a snapshot whose `filesManifest` references
  // blobs that are not carried alongside the snapshot surfaces
  // `MIX_DATABASE_JSON_MISSING_FILE` diagnostics in the preview
  // response so the wizard can warn before applying the import.
  helpers::block_on_large_stack("pdb28-missing-files", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-missing-files-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    // Build a synthetic snapshot referencing one manifest entry.
    let snapshot = json!({
      "schemaVersion": 2,
      "exportedAt": "2026-07-08T00:00:00Z",
      "source": {
        "product": "myoxus",
        "format": "database-json-snapshot",
        "databaseId": "00000000-0000-0000-0000-000000000001",
        "exportedBy": "00000000-0000-0000-0000-000000000002"
      },
      "database": {
        "id": "database_0",
        "title": "Standalone snapshot",
        "description": null,
        "fields": [
          { "id": "field_0", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false }
        ],
        "views": [],
        "rows": [],
        "rowTemplates": []
      },
      "databases": [],
      "filesManifest": [
        { "blobKey": "missing-blob-1", "name": "lost.md", "mime": "text/markdown", "size": 42, "fieldName": "Attachments", "rowId": "row_0" }
      ]
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("snapshot serialises");
    let preview = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Preview($file: Upload!, $input: PreviewDatabaseJsonImportInput!) {
            previewDatabaseJsonImport(file: $file, input: $input) {
              fileManifestCount
              schemaVersion
              schemaVersionSupported
              warnings { code message }
              errors { code }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": { "workspaceId": workspace_id.to_string() }
        }
      }),
      "missing-files.json",
      &snapshot_bytes,
    )
    .await;
    let preview = gql_data(&preview, &["previewDatabaseJsonImport"]);
    assert_eq!(preview["schemaVersion"], 2);
    assert_eq!(preview["schemaVersionSupported"], true);
    assert_eq!(preview["fileManifestCount"], 1);
    let warnings = preview["warnings"].as_array().expect("warnings");
    assert!(
      warnings
        .iter()
        .any(|diag| diag["code"] == "MIX_DATABASE_JSON_MISSING_FILE"),
      "preview must surface missing-file diagnostics: {preview:#}"
    );
    assert!(
      warnings
        .iter()
        .any(|diag| diag["message"].as_str().unwrap_or("").contains("missing-blob-1")),
      "missing-file diagnostic must mention the blob_key: {preview:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_import_create_mode_rejects_when_target_required_but_omitted() {
  // P-DB-28: `mode = replace` without a targetDatabaseId must fail
  // fast with a stable error code so the wizard surfaces the
  // misconfiguration before persisting anything.
  helpers::block_on_large_stack("pdb28-target-required", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-target-required-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let snapshot = json!({
      "schemaVersion": 2,
      "exportedAt": "2026-07-08T00:00:00Z",
      "source": { "product": "myoxus", "format": "database-json-snapshot" },
      "database": {
        "id": "database_0",
        "title": "Target required snapshot",
        "description": null,
        "fields": [
          { "id": "field_0", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false }
        ],
        "views": [],
        "rows": [],
        "rowTemplates": []
      },
      "databases": [],
      "filesManifest": []
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("snapshot serialises");
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) { database { database { id } } }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "REPLACE"
          }
        }
      }),
      "missing-target.json",
      &snapshot_bytes,
    )
    .await;
    let errors = gql_errors(&resp);
    assert!(
      errors
        .iter()
        .any(|err| err["message"].as_str().unwrap_or("").contains("targetDatabaseId")),
      "missing-target import must reject the request: {errors:#?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_import_replace_requires_confirm_destructive() {
  // P-DB-28: even with a valid target, `mode = replace` without
  // `confirmDestructive = true` must be refused so the wizard can
  // surface the dangerous-mode confirmation prompt before any data
  // is dropped.
  helpers::block_on_large_stack("pdb28-confirm-destructive", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-confirm-destructive-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let target_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateTarget($input: CreateDatabaseInput!) {
            createDatabase(input: $input) { database { id } }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Destructive target",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let target_id = gql_data(&target_resp, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("target id")
      .to_string();
    let snapshot = json!({
      "schemaVersion": 2,
      "exportedAt": "2026-07-08T00:00:00Z",
      "source": { "product": "myoxus", "format": "database-json-snapshot" },
      "database": {
        "id": "database_0",
        "title": "Replacement snapshot",
        "description": null,
        "fields": [
          { "id": "field_0", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false }
        ],
        "views": [],
        "rows": [],
        "rowTemplates": []
      },
      "databases": [],
      "filesManifest": []
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("snapshot serialises");
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) { database { database { id } } }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "REPLACE",
            "targetDatabaseId": target_id
          }
        }
      }),
      "destructive.json",
      &snapshot_bytes,
    )
    .await;
    let errors = gql_errors(&resp);
    assert!(
      errors.iter().any(
        |err| err["extensions"]["code"] == "MIX_DATABASE_JSON_DESTRUCTIVE_NOT_CONFIRMED"
          || err["message"].as_str().unwrap_or("").contains("confirmDestructive")
      ),
      "destructive replace without confirmation must be refused: {errors:#?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_import_replace_with_confirm_destructive_rebuilds_target() {
  // P-DB-28: `mode = replace` with `confirmDestructive = true`
  // deletes the existing target and rebuilds it from the snapshot,
  // returning the new Database record and a `conflictWarnings` list.
  helpers::block_on_large_stack("pdb28-replace-flow", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-replace-flow-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
    let target_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateTarget($input: CreateDatabaseInput!) {
            createDatabase(input: $input) { database { id } }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Replace target",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let target_id = gql_data(&target_resp, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("target id")
      .to_string();
    // Seed an owned `database_row` document on the target DB so we verify Replace
    // hard-deletes old owned row docs after removing the target rows/database.
    let target_row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation CreateOldRow($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { id editRevision } } }"#,
        "variables": { "input": { "databaseId": target_id, "title": "Old row before replace" } }
      }),
    )
    .await;
    let target_row_id = gql_data(&target_row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("target row id")
      .to_string();
    let target_row_rev = gql_data(&target_row_resp, &["createDatabaseRow", "row"])["editRevision"]
      .as_i64()
      .expect("target row rev");
    let target_content_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"mutation CreateOldContent($input: CreateDatabaseRowContentDocumentInput!) { createDatabaseRowContentDocument(input: $input) { row { contentDocument { documentId } } } }"#,
        "variables": { "input": { "databaseId": target_id, "rowId": target_row_id, "expectedEditRevision": target_row_rev } }
      }),
    )
    .await;
    let old_owned_doc_id = Uuid::parse_str(
      gql_data(
        &target_content_resp,
        &["createDatabaseRowContentDocument", "row", "contentDocument"],
      )["documentId"]
        .as_str()
        .expect("old owned doc id"),
    )
    .expect("old owned doc uuid");
    let snapshot = json!({
      "schemaVersion": 3,
      "exportedAt": "2026-07-08T00:00:00Z",
      "source": { "product": "myoxus", "format": "database-json-snapshot" },
      "database": {
        "id": "database_0",
        "title": "Replaced title",
        "description": null,
        "fields": [
          { "id": "field_0", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false }
        ],
        "views": [],
        "rows": [{
          "id": "row_0",
          "title": "Replaced content Row",
          "position": 0,
          "contentDocument": {
            "documentKey": "replace-content-0",
            "title": "Replaced content body",
            "yjsUpdateBase64": "AAA=",
            "assetKeys": []
          },
          "cells": [],
          "projections": []
        }],
        "rowTemplates": []
      },
      "databases": [],
      "filesManifest": []
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("snapshot serialises");
    let resp = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              mode
              conflictStrategy
              dryRun
              createdFieldCount
              createdRowCount
              database { database { id title } }
              warnings { code }
              conflictWarnings { code }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "REPLACE",
            "targetDatabaseId": target_id,
            "confirmDestructive": true
          }
        }
      }),
      "replace.json",
      &snapshot_bytes,
    )
    .await;
    let result = gql_data(&resp, &["importDatabaseJson"]);
    assert_eq!(result["mode"], "REPLACE");
    assert_eq!(result["conflictStrategy"], "ABORT");
    assert_eq!(result["dryRun"], false);
    assert_eq!(result["createdFieldCount"], 1);
    assert_eq!(result["createdRowCount"], 1);
    assert_eq!(result["database"]["database"]["title"], "Replaced title");
    // Replace must result in a non-empty database id; the snapshot's
    // local id is mapped to a fresh server UUID rather than preserving
    // the original target_id.
    assert!(
      result["database"]["database"]["id"]
        .as_str()
        .map(|s| !s.is_empty())
        .unwrap_or(false),
      "replace flow must yield a valid database id: {result:#}"
    );
    let replaced_database_id = Uuid::parse_str(
      result["database"]["database"]["id"]
        .as_str()
        .expect("replaced Database id"),
    )
    .expect("replaced Database UUID");
    let (replacement_content_document, replacement_owns_content): (Option<Uuid>, bool) =
      sqlx::query_as("SELECT doc_id, owns_content_doc FROM workspace_database_rows WHERE database_id = $1")
        .bind(replaced_database_id)
        .fetch_one(&pool)
        .await
        .expect("replacement Row content");
    let replacement_doc_id = replacement_content_document.expect("Replace must materialize explicit portable content");
    assert!(
      replacement_owns_content,
      "Replace row content must be exclusively owned"
    );
    let replacement_doc_kind: String = sqlx::query_scalar("SELECT doc_kind FROM docs WHERE id = $1")
      .bind(replacement_doc_id)
      .fetch_one(&pool)
      .await
      .expect("replacement doc_kind");
    assert_eq!(replacement_doc_kind, "database_row");
    let old_owned_doc_count: i64 = sqlx::query_scalar("SELECT COUNT(*)::BIGINT FROM docs WHERE id = $1")
      .bind(old_owned_doc_id)
      .fetch_one(&pool)
      .await
      .expect("old owned doc count after replace");
    assert_eq!(
      old_owned_doc_count, 0,
      "Replace must hard-delete replaced owned database_row docs"
    );
    assert!(
      result["warnings"]
        .as_array()
        .expect("warnings")
        .iter()
        .any(|diag| diag["code"] == "MIX_DATABASE_JSON_REPLACE_REPORT"),
      "replace flow must emit a replace-report warning: {result:#}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb28_import_merge_strategies_apply_unique_id_conflicts_and_portable_content() {
  // P-DB-28/P-DB-38B: all strategies resolve the same actual UniqueId
  // collision after snapshot fields have been mapped to live fields.
  helpers::block_on_large_stack("pdb28-merge-conflict-strategies", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb28-merge-rename-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;
    // Set up target Database with a Title field and a UniqueId field,
    // plus one row carrying a stable UniqueId.
    let target_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateTarget($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              fields { id fieldType }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Merge target",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let target_id = gql_data(&target_resp, &["createDatabase", "database"])["id"]
      .as_str()
      .expect("target id")
      .to_string();
    let target_title_field = gql_data(&target_resp, &["createDatabase", "fields"])
      .as_array()
      .expect("fields")
      .iter()
      .find(|field| field["fieldType"] == "Title")
      .and_then(|field| field["id"].as_str())
      .expect("title field id")
      .to_string();
    let unique_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateUniqueField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id fieldType }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": target_id,
            "name": "UID",
            "fieldType": "UniqueId",
            "config": { "uniqueId": { "prefix": "T" } },
            "required": false
          }
        }
      }),
    )
    .await;
    let unique_field_id = gql_data(&unique_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("unique field id")
      .to_string();
    let create_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateTargetRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) {
              row { id }
              cells { fieldId value { uniqueId { prefix sequence display } } }
            }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": target_id,
            "title": "Existing alpha",
            "cells": []
          }
        }
      }),
    )
    .await;
    let existing_row_id = gql_data(&create_row, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("existing row id")
      .to_string();
    let existing_unique_id = gql_data(&create_row, &["createDatabaseRow"])["cells"]
      .as_array()
      .expect("generated cells")
      .iter()
      .find(|cell| cell["fieldId"] == unique_field_id)
      .map(|cell| &cell["value"]["uniqueId"])
      .expect("generated UniqueId cell");
    let unique_prefix = existing_unique_id["prefix"].as_str().expect("UniqueId prefix");
    let unique_sequence = existing_unique_id["sequence"].as_i64().expect("UniqueId sequence");
    let unique_display = existing_unique_id["display"].as_str().expect("UniqueId display");
    let merge_body = yjs::markdown_to_yjs("Merged body", "Portable merge content.").expect("merge Yjs update");
    // One real collision with explicit portable content exercises Abort,
    // Overwrite and Rename against an identical input.
    let snapshot = json!({
      "schemaVersion": 3,
      "exportedAt": "2026-07-08T00:00:00Z",
      "source": { "product": "myoxus", "format": "database-json-snapshot" },
      "database": {
        "id": "database_0",
        "title": "Merge snapshot",
        "description": null,
        "fields": [
          { "id": "field_title", "name": "Title", "fieldType": "title", "config": { "kind": "title" }, "position": 0, "required": true, "readOnly": false },
          { "id": "field_unique", "name": "UID", "fieldType": "unique_id", "config": { "kind": "unique_id", "prefix": "T", "startNumber": 1, "padding": 3 }, "position": 1, "required": false, "readOnly": false }
        ],
        "views": [],
        "rows": [
          {
            "id": "row_fresh_one",
            "title": "Snapshot alpha",
            "position": 0,
            "contentDocument": {
              "documentKey": "merge-row-content",
              "title": "Merged body",
              "yjsUpdateBase64": STANDARD.encode(&merge_body),
              "assetKeys": []
            },
            "cells": [],
            "projections": [{
              "fieldId": "field_unique",
              "fieldType": "unique_id",
              "value": {
                "kind": "domain",
                "value": {
                  "kind": "unique_id",
                  "value": {
                    "prefix": unique_prefix,
                    "sequence": unique_sequence,
                    "display": unique_display
                  }
                }
              }
            }]
          }
        ],
        "rowTemplates": []
      },
      "databases": [],
      "filesManifest": []
    });
    let snapshot_bytes = serde_json::to_vec(&snapshot).expect("snapshot serialises");
    let field_mapping = json!([
      { "snapshotFieldId": "field_title", "target": target_title_field },
      { "snapshotFieldId": "field_unique", "target": unique_field_id }
    ]);
    let target_uuid = Uuid::parse_str(&target_id).expect("target Database UUID");
    let rows_before_abort: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1")
        .bind(target_uuid)
        .fetch_one(&pool)
        .await
        .expect("rows before Merge+Abort");
    let docs_before_abort: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("documents before Merge+Abort");
    let abort = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) { createdRowCount }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "MERGE",
            "conflictStrategy": "ABORT",
            "targetDatabaseId": target_id,
            "fieldMapping": field_mapping
          }
        }
      }),
      "merge-abort.json",
      &snapshot_bytes,
    )
    .await;
    assert!(
      gql_errors(&abort)
        .iter()
        .any(|error| error["extensions"]["code"] == "MIX_DATABASE_JSON_CONFLICT"),
      "Merge+Abort must reject the actual UniqueId collision: {abort:#}"
    );
    let rows_after_abort: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1")
        .bind(target_uuid)
        .fetch_one(&pool)
        .await
        .expect("rows after Merge+Abort");
    let docs_after_abort: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("documents after Merge+Abort");
    assert_eq!(rows_after_abort, rows_before_abort, "Merge+Abort wrote a Row");
    assert_eq!(docs_after_abort, docs_before_abort, "Merge+Abort wrote content");

    let overwrite = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              createdRowCount
              updatedRowCount
              skippedRowCount
              conflictWarnings { code }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "MERGE",
            "conflictStrategy": "OVERWRITE",
            "targetDatabaseId": target_id,
            "fieldMapping": field_mapping
          }
        }
      }),
      "merge-overwrite.json",
      &snapshot_bytes,
    )
    .await;
    let overwrite = gql_data(&overwrite, &["importDatabaseJson"]);
    assert_eq!(overwrite["createdRowCount"], 0);
    assert_eq!(overwrite["updatedRowCount"], 1);
    assert_eq!(overwrite["skippedRowCount"], 0);
    let (overwritten_title, overwritten_document_id): (String, Option<Uuid>) =
      sqlx::query_as("SELECT title, doc_id FROM workspace_database_rows WHERE id = $1")
        .bind(Uuid::parse_str(&existing_row_id).expect("existing Row UUID"))
        .fetch_one(&pool)
        .await
        .expect("Merge+Overwrite Row");
    assert_eq!(overwritten_title, "Snapshot alpha");
    assert!(overwritten_document_id.is_some(), "Merge+Overwrite must attach content");

    let rename = gql_json_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation Import($file: Upload!, $input: ImportDatabaseJsonInput!) {
            importDatabaseJson(file: $file, input: $input) {
              mode
              conflictStrategy
              createdRowCount
              updatedRowCount
              skippedRowCount
              conflictWarnings { code message }
            }
          }
        "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "mode": "MERGE",
            "conflictStrategy": "RENAME",
            "targetDatabaseId": target_id,
            "fieldMapping": field_mapping
          }
        }
      }),
      "merge-rename.json",
      &snapshot_bytes,
    )
    .await;
    let result = gql_data(&rename, &["importDatabaseJson"]);
    assert_eq!(result["mode"], "MERGE");
    assert_eq!(result["conflictStrategy"], "RENAME");
    assert_eq!(result["createdRowCount"], 1, "Merge+Rename must append one Row");
    assert_eq!(result["updatedRowCount"], 0);
    assert_eq!(result["skippedRowCount"], 0);
    assert!(
      result["conflictWarnings"]
        .as_array()
        .is_some_and(|warnings| warnings.len() == 1 && warnings[0]["code"] == "MIX_DATABASE_JSON_CONFLICT"),
      "Merge+Rename must report the resolved conflict: {result:#}"
    );
    let renamed_content_count: i64 = sqlx::query_scalar(
      "SELECT COUNT(*) FROM workspace_database_rows WHERE database_id = $1 AND title = 'Snapshot alpha' AND doc_id IS NOT NULL",
    )
    .bind(target_uuid)
    .fetch_one(&pool)
    .await
    .expect("Merge+Rename content count");
    assert_eq!(renamed_content_count, 2, "Merge+Rename must create fresh content");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}
