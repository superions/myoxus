// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database project profile, task capture, task hierarchy, and blocker graph tests.

use super::*;

#[test]
fn database_project_contract_foundation_roundtrips_rich_text_tags_and_progress_view() {
  helpers::block_on_large_stack("database-project-contract-foundation", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) =
      helpers::seed_user(&pool, &auth_store, "database-project-contract-foundation-owner").await;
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
            "title": "Project Contract Foundation",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let created_database = gql_data(&created, &["createDatabase"]);
    let database_id = created_database["database"]["id"].as_str().expect("database id");
    let title_field_id = created_database["fields"]
      .as_array()
      .expect("created fields")
      .iter()
      .find(|field| field["fieldType"] == "Title")
      .and_then(|field| field["id"].as_str())
      .expect("title field id");

    async fn create_foundation_field(
      app: &axum::Router,
      owner_session: Uuid,
      database_id: &str,
      name: &str,
      field_type: &str,
      config: Value,
    ) -> Value {
      let response = helpers::gql(
        app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) {
              id
              fieldType
              config {
                kind
                richText { maxPlainTextBytes }
                tags { maxCount }
                percent { minValue maxValue }
              }
            }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "name": name,
              "fieldType": field_type,
              "config": config
            }
          }
        }),
      )
      .await;
      gql_data(&response, &["createDatabaseField"]).clone()
    }

    let rich_text_field = create_foundation_field(
      &app,
      owner_session,
      database_id,
      "Description",
      "RichText",
      json!({ "richText": { "maxPlainTextBytes": 512 } }),
    )
    .await;
    let rich_text_field_id = rich_text_field["id"].as_str().expect("RichText field id");
    assert_eq!(rich_text_field["fieldType"], "RichText");
    assert_eq!(rich_text_field["config"]["kind"], "RichText");
    assert_eq!(rich_text_field["config"]["richText"]["maxPlainTextBytes"], 512);

    let tags_field = create_foundation_field(
      &app,
      owner_session,
      database_id,
      "Tags",
      "Tags",
      json!({ "tags": { "maxCount": 3 } }),
    )
    .await;
    let tags_field_id = tags_field["id"].as_str().expect("Tags field id");
    assert_eq!(tags_field["fieldType"], "Tags");
    assert_eq!(tags_field["config"]["tags"]["maxCount"], 3);

    let progress_field = create_foundation_field(
      &app,
      owner_session,
      database_id,
      "Progress",
      "Percent",
      json!({ "percent": { "minValue": 0, "maxValue": 100 } }),
    )
    .await;
    let progress_field_id = progress_field["id"].as_str().expect("Percent field id");

    let status_field = create_foundation_field(
      &app,
      owner_session,
      database_id,
      "Status",
      "Status",
      json!({ "status": {
        "defaultOptionId": "todo",
        "options": [
          { "id": "todo", "name": "To do", "position": 0, "colorRole": "database.status.todo", "group": "NotStarted" },
          { "id": "doing", "name": "Doing", "position": 1, "colorRole": "database.status.inProgress", "group": "Active" },
          { "id": "done", "name": "Done", "position": 2, "colorRole": "database.status.done", "group": "Complete" }
        ]
      } }),
    )
    .await;
    let status_field_id = status_field["id"].as_str().expect("Status field id");

    async fn create_workspace_tag(
      app: &axum::Router,
      owner_session: Uuid,
      workspace_id: Uuid,
      name: &str,
      color_role: &str,
    ) -> String {
      let response = helpers::gql(
        app,
        owner_session,
        json!({
          "query": "mutation($input: CreateWorkspaceTagInput!) { createWorkspaceTag(input: $input) { id } }",
          "variables": {
            "input": {
              "workspaceId": workspace_id,
              "name": name,
              "colorRole": color_role
            }
          }
        }),
      )
      .await;
      gql_data(&response, &["createWorkspaceTag"])["id"]
        .as_str()
        .expect("workspace tag id")
        .to_string()
    }

    let first_tag = create_workspace_tag(&app, owner_session, workspace_id, "Backend", "tag.blue").await;
    let second_tag = create_workspace_tag(&app, owner_session, workspace_id, "Release", "tag.green").await;
    let row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateProjectFoundationRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) {
            row { id title }
            cells {
              fieldId
              fieldType
              value {
                kind
                richText { plainText document }
                tags
                percent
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
                "fieldId": rich_text_field_id,
                "value": {
                  "richText": {
                    "document": {
                      "type": "doc",
                      "content": [{
                      "type": "paragraph",
                        "content": [
                          { "type": "text", "text": "Ship " },
                          {
                            "type": "text",
                            "text": "the foundation",
                            "marks": [
                              { "type": "bold" },
                              { "type": "link", "attrs": { "href": "https://example.test/spec" } }
                            ]
                          }
                        ]
                      }]
                    }
                  }
                }
              },
              { "fieldId": tags_field_id, "value": { "tags": [first_tag, second_tag] } },
              { "fieldId": status_field_id, "value": { "status": "doing" } },
              { "fieldId": progress_field_id, "value": { "percent": 35 } }
            ]
          }
        }
      }),
    )
    .await;
    let row = gql_data(&row, &["createDatabaseRow"]);
    let row_id = row["row"]["id"].as_str().expect("row id");
    assert!(
      row["cells"]
        .as_array()
        .expect("row cells")
        .iter()
        .any(|cell| cell["fieldType"] == "RichText" && cell["value"]["richText"]["plainText"] == "Ship the foundation"),
      "RichText cell must roundtrip through GraphQL: {row:#}"
    );
    let rich_text_cell = row["cells"]
      .as_array()
      .expect("row cells")
      .iter()
      .find(|cell| cell["fieldType"] == "RichText")
      .expect("RichText cell");
    assert_eq!(
      rich_text_cell["value"]["richText"]["document"]["content"][0]["content"][1]["marks"][0]["type"],
      "bold"
    );
    assert_eq!(
      rich_text_cell["value"]["richText"]["document"]["content"][0]["content"][1]["marks"][1]["attrs"]["href"],
      "https://example.test/spec"
    );
    let invalid_rich_text = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": { "input": {
          "databaseId": database_id,
          "rowId": row_id,
          "fieldId": rich_text_field_id,
          "value": { "richText": { "document": {
            "type": "doc",
            "content": [{ "type": "heading", "attrs": { "level": 1 }, "content": [] }]
          } } }
        } }
      }),
    )
    .await;
    assert_eq!(
      invalid_rich_text["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_RICH_TEXT_INVALID"
    );
    let persisted_rich_text: Value =
      sqlx::query_scalar("SELECT value_json FROM workspace_database_cell_values WHERE row_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(row_id).expect("row UUID"))
        .bind(Uuid::parse_str(rich_text_field_id).expect("field UUID"))
        .fetch_one(&pool)
        .await
        .expect("persisted RichText cell");
    assert_eq!(
      persisted_rich_text["plainText"], "Ship the foundation",
      "unsupported RichText must not partially replace the prior value"
    );
    let csv_export = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RichTextCsv($workspaceId: String!, $databaseId: ID!) {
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
    let rich_text_csv = gql_data(&csv_export, &["workspace", "databaseCsvExport"])["content"]
      .as_str()
      .expect("RichText CSV content");
    assert!(
      rich_text_csv.contains("Ship the foundation"),
      "CSV export must use the server plain-text projection: {rich_text_csv}"
    );
    assert!(
      !rich_text_csv.contains("marks") && !rich_text_csv.contains("https://example.test/spec"),
      "CSV export must not leak canonical RichText JSON or mark metadata: {rich_text_csv}"
    );

    let csv_rich_text_import = gql_csv_upload(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation ImportRichTextCsv($file: Upload!, $input: ImportDatabaseCsvInput!) {
          importDatabaseCsv(file: $file, input: $input) {
            database { database { id } fields { id name fieldType } }
            errors { code message }
          }
        }
      "#,
        "variables": {
          "file": null,
          "input": {
            "workspaceId": workspace_id.to_string(),
            "databaseTitle": "CSV RichText projection",
            "firstRowIsHeader": true,
            "mapping": [
              { "sourceIndex": 0, "importColumn": true, "fieldName": "Task", "fieldType": "Title", "isTitle": true },
              { "sourceIndex": 1, "importColumn": true, "fieldName": "Description", "fieldType": "RichText", "isTitle": false }
            ]
          }
        }
      }),
      "rich-text.csv",
      b"Task,Description\nImported task,Plain **source** text\n",
    )
    .await;
    let imported_rich_text = gql_data(&csv_rich_text_import, &["importDatabaseCsv"]);
    assert_eq!(
      imported_rich_text["errors"]
        .as_array()
        .expect("RichText CSV errors")
        .len(),
      0,
      "RichText CSV import must succeed: {csv_rich_text_import:#}"
    );
    let csv_database_id = imported_rich_text["database"]["database"]["id"]
      .as_str()
      .expect("RichText CSV database id");
    let csv_field_id = imported_rich_text["database"]["fields"]
      .as_array()
      .expect("RichText CSV fields")
      .iter()
      .find(|field| field["fieldType"] == "RichText")
      .and_then(|field| field["id"].as_str())
      .expect("RichText CSV field id");
    let csv_rows = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RichTextCsvRows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              rows { cells { fieldId value { richText { plainText document } } } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": csv_database_id
        }
      }),
    )
    .await;
    let csv_cell = gql_data(&csv_rows, &["workspace"])["databaseRows"]["rows"][0]["cells"]
      .as_array()
      .expect("RichText CSV cells")
      .iter()
      .find(|cell| cell["fieldId"] == csv_field_id)
      .expect("RichText CSV cell");
    assert_eq!(csv_cell["value"]["richText"]["plainText"], "Plain **source** text");
    assert_eq!(
      csv_cell["value"]["richText"]["document"]["content"][0]["content"][0],
      json!({ "type": "text", "text": "Plain **source** text" }),
      "CSV import must construct canonical plain RichText without interpreting markup"
    );
    assert!(
      row["cells"]
        .as_array()
        .expect("row cells")
        .iter()
        .any(|cell| cell["fieldType"] == "Tags" && cell["value"]["tags"].as_array().expect("tags").len() == 2),
      "Tags cell must roundtrip through GraphQL: {row:#}"
    );

    let third_tag = create_workspace_tag(&app, owner_session, workspace_id, "Frontend", "tag.red").await;
    let archived_first = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: WorkspaceTagLifecycleInput!) { archiveWorkspaceTag(input: $input) { id archived } }",
        "variables": { "input": { "workspaceId": workspace_id, "tagId": first_tag } }
      }),
    )
    .await;
    assert_eq!(gql_data(&archived_first, &["archiveWorkspaceTag"])["archived"], true);

    let retain_archived_while_editing = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { value { tags } } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": tags_field_id,
            "value": { "tags": [first_tag, second_tag, third_tag] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_data(&retain_archived_while_editing, &["updateDatabaseCellValue"])["value"]["tags"],
      json!([first_tag, second_tag, third_tag])
    );

    let remove_archived = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { value { tags } } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": tags_field_id,
            "value": { "tags": [second_tag, third_tag] }
          }
        }
      }),
    )
    .await;
    let _ = gql_data(&remove_archived, &["updateDatabaseCellValue"]);

    let readd_archived = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseCellValueInput!) { updateDatabaseCellValue(input: $input) { fieldId } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "rowId": row_id,
            "fieldId": tags_field_id,
            "value": { "tags": [first_tag, second_tag, third_tag] }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      readd_archived["errors"][0]["extensions"]["code"],
      "MIX_WORKSPACE_TAG_ARCHIVED_WRITE"
    );

    let progress_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateProgressView($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) {
            id
            viewKind
            config {
              kind
              progress {
                titleFieldId
                progressFieldId
                groupFieldId
                visibleFieldIds
                sort { fieldId direction }
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Progress",
            "viewKind": "Progress",
            "config": {
              "progress": {
                "titleFieldId": title_field_id,
                "progressFieldId": progress_field_id,
                "groupFieldId": status_field_id,
                "visibleFieldIds": [title_field_id, progress_field_id, status_field_id, rich_text_field_id],
                "sort": [{ "fieldId": progress_field_id, "direction": "Desc" }],
                "filter": []
              }
            }
          }
        }
      }),
    )
    .await;
    let progress_view = gql_data(&progress_view, &["createDatabaseView"]);
    assert_eq!(progress_view["viewKind"], "Progress");
    assert_eq!(progress_view["config"]["kind"], "Progress");
    assert_eq!(
      progress_view["config"]["progress"]["progressFieldId"],
      progress_field_id
    );
    assert_eq!(progress_view["config"]["progress"]["groupFieldId"], status_field_id);
    let progress_view_id = progress_view["id"].as_str().expect("progress view id");

    let done_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDoneProgressRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id title } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Task B",
            "cells": [
              { "fieldId": status_field_id, "value": { "status": "done" } },
              { "fieldId": progress_field_id, "value": { "percent": 100 } }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&done_row, &["createDatabaseRow"])["row"]["title"], "Task B");

    let draft_row = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDraftProgressRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id title } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Task C",
            "cells": [
              { "fieldId": status_field_id, "value": { "status": "doing" } }
            ]
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&draft_row, &["createDatabaseRow"])["row"]["title"], "Task C");

    let progress_summary = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query DatabaseProgress($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            databaseProgress(databaseId: $databaseId, viewId: $viewId) {
              viewId
              progressFieldId
              groupFieldId
              totalCount
              completedCount
              incompleteCount
              blockedCount
              overdueCount
              averageProgress
              groups {
                key
                totalCount
                completedCount
                incompleteCount
                blockedCount
                overdueCount
                averageProgress
              }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": progress_view_id
        }
      }),
    )
    .await;
    let summary = &gql_data(&progress_summary, &["workspace"])["databaseProgress"];
    assert_eq!(summary["viewId"], progress_view_id);
    assert_eq!(summary["progressFieldId"], progress_field_id);
    assert_eq!(summary["groupFieldId"], status_field_id);
    assert_eq!(summary["totalCount"], 3);
    assert_eq!(summary["completedCount"], 1);
    assert_eq!(summary["incompleteCount"], 2);
    assert_eq!(summary["blockedCount"], 0);
    assert_eq!(summary["overdueCount"], 0);
    assert_eq!(summary["averageProgress"], 45.0);
    let groups = summary["groups"].as_array().expect("progress groups");
    let complete_group = groups
      .iter()
      .find(|group| group["key"] == "complete")
      .expect("complete progress group");
    assert_eq!(complete_group["totalCount"], 1);
    assert_eq!(complete_group["completedCount"], 1);
    assert_eq!(complete_group["averageProgress"], 100.0);
    let active_group = groups
      .iter()
      .find(|group| group["key"] == "active")
      .expect("active progress group");
    assert_eq!(active_group["totalCount"], 2);
    assert_eq!(active_group["completedCount"], 0);
    assert_eq!(active_group["averageProgress"], 17.5);

    let invalid_progress_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation InvalidProgressView($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Invalid Progress",
            "viewKind": "Progress",
            "config": {
              "progress": {
                "titleFieldId": title_field_id,
                "progressFieldId": tags_field_id,
                "visibleFieldIds": [title_field_id, tags_field_id]
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_progress_view["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_VIEW_CONFIG_INVALID"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_project_creation_builds_profile_roles_presets_and_views() {
  helpers::block_on_large_stack("database-project-create-contract", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-project-create").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let response = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateProject($input: CreateProjectInput!) {
          createProject(input: $input) {
            database {
              id
              profileKind
              profileStructurePreset
              profileConfig
              title
            }
            fields {
              id
              name
              fieldType
              required
              config {
                kind
                select { options { id name position colorRole } }
                status { defaultOptionId options { id group position colorRole } }
                currency { defaultCurrency allowCurrencyOverride minValue maxValue }
                percent { minValue maxValue }
                relation { targetDatabaseId allowMultiple maxTargets }
                uniqueId { prefix startNumber padding }
              }
            }
            views {
              id
              name
              viewKind
              config {
                kind
                kanban { titleFieldId groupFieldId visibleFieldIds }
                table { titleFieldId visibleFieldIds }
                list { titleFieldId visibleFieldIds }
                progress { titleFieldId progressFieldId groupFieldId visibleFieldIds }
                calendar { titleFieldId dateFieldId visibleFieldIds }
                timeline { titleFieldId startFieldId endFieldId visibleFieldIds zoom }
                gallery { titleFieldId coverFieldId visibleFieldIds }
              }
            }
            fieldRoles { roleKey rowKindScope fieldId required config }
            viewRoles { roleKey viewId required }
          }
        }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Product Platform",
            "priorityPreset": "FiveStep",
            "complexityPreset": "ThreeStep",
            "structurePreset": "PhasesAndMilestones"
          }
        }
      }),
    )
    .await;
    let record = gql_data(&response, &["createProject"]);
    let database_id = record["database"]["id"].as_str().expect("database id");
    assert_eq!(record["database"]["profileKind"], "Project");
    assert_eq!(record["database"]["profileStructurePreset"], "phases_and_milestones");
    assert_eq!(record["database"]["profileConfig"]["priorityPreset"], "fiveStep");
    assert_eq!(record["database"]["profileConfig"]["complexityPreset"], "threeStep");
    assert_eq!(record["database"]["profileConfig"]["rowIdRole"], "task.id");

    let fields = record["fields"].as_array().expect("project fields");
    let field_by_name = fields
      .iter()
      .map(|field| (field["name"].as_str().expect("field name"), field))
      .collect::<std::collections::BTreeMap<_, _>>();
    let expected_fields = [
      ("Task", "Title", true),
      ("Description", "RichText", true),
      ("Status", "Status", true),
      ("Priority", "Select", true),
      ("Tags", "Tags", true),
      ("Owner", "User", true),
      ("Assignees", "Users", true),
      ("Assigned by", "User", true),
      ("Progress", "Percent", true),
      ("Task ID", "UniqueId", false),
      ("Complexity", "Select", false),
      ("Effort", "Duration", false),
      ("Cost", "Currency", false),
      ("Start date", "DateTime", false),
      ("Due date", "DateTime", false),
      ("Completed at", "DateTime", false),
      ("Attachments", "Files", false),
      ("Linked document", "DocumentLink", false),
      ("Parent", "Relation", false),
      ("Dependencies", "Relation", false),
      ("Blocked by", "Relation", false),
      ("Watchers", "Users", false),
      ("Acceptance criteria", "RichText", false),
      ("Phase", "Relation", true),
      ("Milestone", "Relation", true),
    ];
    assert_eq!(field_by_name.len(), expected_fields.len());
    for (name, field_type, required) in expected_fields {
      let field = field_by_name
        .get(name)
        .unwrap_or_else(|| panic!("missing Project field {name}"));
      assert_eq!(
        field["fieldType"], field_type,
        "Project field {name} must use the semantic field kind"
      );
      assert_eq!(
        field["required"], required,
        "Project field {name} requiredness must match its semantic roles"
      );
    }

    let priority_options = field_by_name["Priority"]["config"]["select"]["options"]
      .as_array()
      .expect("priority options")
      .iter()
      .map(|option| option["id"].as_str().expect("priority option id"))
      .collect::<Vec<_>>();
    assert_eq!(
      priority_options,
      vec![
        "priority.lowest",
        "priority.low",
        "priority.normal",
        "priority.high",
        "priority.critical"
      ]
    );
    let complexity_options = field_by_name["Complexity"]["config"]["select"]["options"]
      .as_array()
      .expect("complexity options")
      .iter()
      .map(|option| option["id"].as_str().expect("complexity option id"))
      .collect::<Vec<_>>();
    assert_eq!(
      complexity_options,
      vec!["complexity.simple", "complexity.moderate", "complexity.complex"]
    );
    assert_eq!(
      field_by_name["Cost"]["config"]["currency"]["defaultCurrency"], "EUR",
      "Project cost must inherit the server/Admin localization default currency"
    );
    assert_eq!(
      field_by_name["Cost"]["config"]["currency"]["allowCurrencyOverride"],
      true
    );
    assert_eq!(field_by_name["Task ID"]["config"]["uniqueId"]["prefix"], "TASK-");
    assert_eq!(
      field_by_name["Status"]["config"]["status"]["defaultOptionId"],
      "status.todo"
    );

    for relation_name in ["Parent", "Dependencies", "Blocked by", "Phase", "Milestone"] {
      assert_eq!(
        field_by_name[relation_name]["config"]["relation"]["targetDatabaseId"], database_id,
        "{relation_name} must be a self-database relation in the Project profile"
      );
    }

    let roles = record["fieldRoles"].as_array().expect("project field roles");
    let role_by_key = roles
      .iter()
      .map(|role| (role["roleKey"].as_str().expect("role key"), role))
      .collect::<std::collections::BTreeMap<_, _>>();
    let expected_roles = [
      ("task.title", "task", true),
      ("task.description", "task", true),
      ("task.status", "task", true),
      ("task.priority", "task", true),
      ("task.tags", "task", true),
      ("task.owner", "task", true),
      ("task.assignees", "task", true),
      ("task.assignedBy", "task", true),
      ("task.progress", "task", true),
      ("task.publicId", "task", false),
      ("task.complexity", "task", false),
      ("task.effort", "task", false),
      ("task.cost", "task", false),
      ("task.startDate", "task", false),
      ("task.dueDate", "task", false),
      ("task.completedAt", "task", false),
      ("task.attachments", "task", false),
      ("task.document", "task", false),
      ("task.parent", "task", false),
      ("task.dependencies", "task", false),
      ("task.blockedBy", "task", false),
      ("task.watchers", "task", false),
      ("task.acceptanceCriteria", "task", false),
      ("task.phase", "task", true),
      ("task.milestone", "task", true),
      ("phase.title", "phase", true),
      ("phase.description", "phase", false),
      ("phase.status", "phase", false),
      ("phase.startDate", "phase", false),
      ("phase.dueDate", "phase", false),
      ("milestone.title", "milestone", true),
      ("milestone.description", "milestone", false),
      ("milestone.status", "milestone", false),
      ("milestone.dueDate", "milestone", false),
      ("milestone.phase", "milestone", true),
    ];
    assert_eq!(role_by_key.len(), expected_roles.len() + 1);
    for (role_key, scope, required) in expected_roles {
      let role = role_by_key
        .get(role_key)
        .unwrap_or_else(|| panic!("missing Project role {role_key}"));
      assert_eq!(role["rowKindScope"], scope, "Project role {role_key} scope");
      assert_eq!(
        role["required"], required,
        "Project role {role_key} requiredness must match the catalog"
      );
      assert!(
        role["fieldId"].as_str().is_some_and(|value| !value.is_empty()),
        "Project role {role_key} must map to an explicit field id"
      );
    }
    assert_eq!(role_by_key["task.assignedBy"]["config"]["manualEdit"], false);
    assert_eq!(
      role_by_key["task.completedAt"]["config"]["maintainedBy"],
      "statusCompletionPolicy"
    );

    let views = record["views"].as_array().expect("project views");
    let view_by_name = views
      .iter()
      .map(|view| (view["name"].as_str().expect("view name"), view))
      .collect::<std::collections::BTreeMap<_, _>>();
    let view_roles = record["viewRoles"].as_array().expect("project view roles");
    for (name, kind) in [
      ("Kanban", "Kanban"),
      ("Table", "Table"),
      ("List", "List"),
      ("Progress", "Progress"),
      ("Calendar", "Calendar"),
      ("Timeline", "Timeline"),
      ("Gallery", "Gallery"),
    ] {
      assert_eq!(
        view_by_name
          .get(name)
          .unwrap_or_else(|| panic!("missing Project view {name}"))["viewKind"],
        kind
      );
    }
    for (name, role_key) in [
      ("Table", "project.table"),
      ("Kanban", "project.kanban"),
      ("List", "project.list"),
      ("Progress", "project.progress"),
      ("Calendar", "project.calendar"),
      ("Timeline", "project.timeline"),
      ("Gallery", "project.gallery"),
    ] {
      let role = view_roles
        .iter()
        .find(|role| role["roleKey"] == role_key)
        .unwrap_or_else(|| panic!("missing Project view role {role_key}"));
      assert_eq!(role["viewId"], view_by_name[name]["id"]);
      assert_eq!(role["required"], true);
    }
    assert_eq!(
      view_by_name["Kanban"]["config"]["kanban"]["groupFieldId"], field_by_name["Status"]["id"],
      "Project Kanban must group by task.status"
    );
    assert_eq!(
      view_by_name["Kanban"]["config"]["kanban"]["visibleFieldIds"],
      json!([
        field_by_name["Task"]["id"],
        field_by_name["Description"]["id"],
        field_by_name["Status"]["id"],
        field_by_name["Priority"]["id"],
        field_by_name["Assignees"]["id"],
        field_by_name["Due date"]["id"],
        field_by_name["Progress"]["id"],
      ]),
      "new Project Kanban must persist task.description directly after task.title"
    );
    assert_eq!(
      view_by_name["Calendar"]["config"]["calendar"]["dateFieldId"], field_by_name["Due date"]["id"],
      "Project Calendar must use task.dueDate"
    );
    assert_eq!(
      view_by_name["Timeline"]["config"]["timeline"]["startFieldId"], field_by_name["Start date"]["id"],
      "Project Timeline must use task.startDate"
    );
    assert_eq!(
      view_by_name["Timeline"]["config"]["timeline"]["endFieldId"], field_by_name["Due date"]["id"],
      "Project Timeline must use task.dueDate as its end field"
    );
    assert_eq!(
      view_by_name["Gallery"]["config"]["gallery"]["coverFieldId"], field_by_name["Attachments"]["id"],
      "Project Gallery must use task.attachments as its cover field"
    );
    assert_eq!(
      view_by_name["Progress"]["config"]["progress"]["progressFieldId"], field_by_name["Progress"]["id"],
      "Project Progress must use task.progress"
    );
    assert_eq!(
      view_by_name["Progress"]["config"]["progress"]["groupFieldId"], field_by_name["Phase"]["id"],
      "Project Progress defaults to phase grouping when phases are enabled"
    );

    let progress_view_id = view_by_name["Progress"]["id"].as_str().expect("Progress view id");
    let renamed_progress = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseViewInput!) { updateDatabaseView(input: $input) { id name } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": progress_view_id,
            "name": "Delivery overview"
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_errors(&renamed_progress)[0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );

    let incompatible_kind = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: UpdateDatabaseViewInput!) { updateDatabaseView(input: $input) { id viewKind } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": progress_view_id,
            "viewKind": "Table"
          }
        }
      }),
    )
    .await;
    assert_eq!(
      incompatible_kind["errors"][0]["extensions"]["code"], "MIX_DATABASE_FORBIDDEN",
      "required semantic view roles must reject incompatible kind changes"
    );

    let reordered_ids = views
      .iter()
      .rev()
      .map(|view| view["id"].as_str().expect("Project view id"))
      .collect::<Vec<_>>();
    let reordered = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: ReorderDatabaseViewsInput!) { reorderDatabaseViews(input: $input) { id } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewIds": reordered_ids
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_errors(&reordered)[0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );
    let stable_roles = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!) { workspace(id: $workspaceId) { database(databaseId: $databaseId) { viewRoles { roleKey viewId } } } }",
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let stable_roles = gql_data(&stable_roles, &["workspace", "database", "viewRoles"])
      .as_array()
      .expect("stable Project view roles");
    assert!(stable_roles.iter().all(|role| {
      view_roles
        .iter()
        .any(|original| original["roleKey"] == role["roleKey"] && original["viewId"] == role["viewId"])
    }));

    let created_task = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseRowInput!) { createDatabaseRow(input: $input) { row { rowKind title } } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Project task without template"
          }
        }
      }),
    )
    .await;
    let created_task = gql_data(&created_task, &["createDatabaseRow", "row"]);
    assert_eq!(created_task["rowKind"], "task");
    assert_eq!(created_task["title"], "Project task without template");

    let replacement_progress = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: CreateDatabaseViewInput!) { createDatabaseView(input: $input) { id viewKind } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Delivery progress",
            "viewKind": "Progress",
            "config": {
              "progress": {
                "titleFieldId": field_by_name["Task"]["id"],
                "progressFieldId": field_by_name["Progress"]["id"],
                "groupFieldId": field_by_name["Phase"]["id"],
                "visibleFieldIds": [field_by_name["Task"]["id"], field_by_name["Progress"]["id"]],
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
      gql_errors(&replacement_progress)[0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );
    let replacement_progress_id = progress_view_id;
    let required_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DeleteDatabaseViewInput!) { deleteDatabaseView(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_by_name["Progress"]["id"]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      required_delete["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );
    let replaced_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DeleteDatabaseViewInput!) { deleteDatabaseView(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_by_name["Progress"]["id"],
            "replacementViewId": replacement_progress_id
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_errors(&replaced_delete)[0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );
    let replaced_roles = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!) { workspace(id: $workspaceId) { database(databaseId: $databaseId) { viewRoles { roleKey viewId } } } }",
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id
        }
      }),
    )
    .await;
    let progress_role = gql_data(&replaced_roles, &["workspace", "database", "viewRoles"])
      .as_array()
      .expect("replaced view roles")
      .iter()
      .find(|role| role["roleKey"] == "project.progress")
      .expect("replaced Progress role");
    assert_eq!(progress_role["viewId"], replacement_progress_id);

    let optional_field_id = field_by_name["Complexity"]["id"].as_str().expect("Complexity field id");
    let deleted_optional_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DeleteDatabaseFieldInput!) { deleteDatabaseField(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "fieldId": optional_field_id
          }
        }
      }),
    )
    .await;
    assert_eq!(
      gql_errors(&deleted_optional_field)[0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );
    let optional_role_count: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM database_field_roles WHERE database_id = $1 AND field_id = $2")
        .bind(Uuid::parse_str(database_id).expect("database UUID"))
        .bind(Uuid::parse_str(optional_field_id).expect("field UUID"))
        .fetch_one(&pool)
        .await
        .expect("optional role count");
    assert_eq!(
      optional_role_count, 1,
      "protected optional field retains its semantic role"
    );

    let required_field_delete = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "mutation($input: DeleteDatabaseFieldInput!) { deleteDatabaseField(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "fieldId": field_by_name["Status"]["id"]
          }
        }
      }),
    )
    .await;
    assert_eq!(
      required_field_delete["errors"][0]["extensions"]["code"], "MIX_DATABASE_FORBIDDEN",
      "required semantic roles must be rejected before the repository delete"
    );

    let generic = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateGenericDatabase($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id profileKind profileStructurePreset profileConfig }
            views { id viewKind }
            fieldRoles { roleKey }
            viewRoles { roleKey }
          }
        }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Generic database",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let generic = gql_data(&generic, &["createDatabase"]);
    assert_eq!(generic["database"]["profileKind"], "Generic");
    assert!(generic["database"]["profileStructurePreset"].is_null());
    assert!(
      generic["fieldRoles"].as_array().is_some_and(Vec::is_empty),
      "generic Database creation must not silently create Project roles"
    );
    assert!(
      generic["viewRoles"].as_array().is_some_and(Vec::is_empty),
      "generic Database creation must not silently create Project view roles"
    );
    let generic_table_id = generic["views"][0]["id"].as_str().expect("generic Table view id");
    let cross_database_role = execute_catalog_pinned_content_fixture(
      &pool,
      sqlx::query(
        "UPDATE database_view_roles SET view_id = $1 WHERE database_id = $2 AND role_key = 'project.progress'",
      )
      .bind(Uuid::parse_str(generic_table_id).expect("generic Table UUID"))
      .bind(Uuid::parse_str(database_id).expect("Project database UUID")),
    )
    .await;
    assert!(
      cross_database_role.is_err(),
      "managed structure protection rejects replacing the Progress binding with a foreign View"
    );
    let kind_mismatched_role = execute_catalog_pinned_content_fixture(
      &pool,
      sqlx::query(
        "UPDATE database_view_roles SET view_id = $1 WHERE database_id = $2 AND role_key = 'project.progress'",
      )
      .bind(Uuid::parse_str(view_by_name["Kanban"]["id"].as_str().expect("Kanban view id")).expect("Kanban UUID"))
      .bind(Uuid::parse_str(database_id).expect("Project database UUID")),
    )
    .await;
    assert!(
      kind_mismatched_role.is_err(),
      "managed structure protection rejects replacing the Progress binding with a Kanban View"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_workspace_tasks_page_native_projects_and_bind_cursor_identity() {
  helpers::block_on_large_stack("database-workspace-tasks", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner, session) = helpers::seed_user(&pool, &auth_store, "workspace-tasks-owner").await;
    let (outsider, outsider_session) = helpers::seed_user(&pool, &auth_store, "workspace-tasks-outsider").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let mut projects = Vec::new();
      for (title, priority) in [("Delivery Alpha", "FiveStep"), ("Delivery Beta", "ThreeStep")] {
        let created = helpers::gql(&app, session, json!({
          "query": "mutation($input: CreateProjectInput!) { createProject(input: $input) { database { id } fieldRoles { roleKey fieldId rowKindScope } } }",
          "variables": { "input": { "workspaceId": workspace, "title": title, "priorityPreset": priority, "structurePreset": "TasksOnly" } }
        })).await;
        projects.push(gql_data(&created, &["createProject"]).clone());
      }
      for (index, project) in projects.iter().enumerate() {
        let database_id: Uuid = project["database"]["id"].as_str().expect("Project ID").parse().expect("UUID");
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_rows (id,database_id,title,position,row_kind,created_by,updated_by) SELECT gen_random_uuid(),$1,'Inventory task ' || n::text,n,'task',$2,$2 FROM generate_series(1,53) n")
          .bind(database_id).bind(owner)).await.expect("generated Task fixture beyond first page");
        let assignees = project["fieldRoles"].as_array().expect("roles").iter().find(|r| r["roleKey"] == "task.assignees").expect("assignees role")["fieldId"].as_str().expect("field ID").parse::<Uuid>().expect("UUID");
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_cell_values (row_id,database_id,field_id,value_json) SELECT id,database_id,$2,$3 FROM workspace_database_rows WHERE database_id=$1")
          .bind(database_id).bind(assignees).bind(if index == 0 { json!([owner]) } else { json!([]) })).await.expect("Task assignment fixture");
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_rows (id,database_id,title,position,row_kind,created_by) VALUES (gen_random_uuid(),$1,'Excluded phase',100,'phase',$2),(gen_random_uuid(),$1,'Excluded milestone',101,'milestone',$2)")
          .bind(database_id).bind(owner)).await.expect("non-Task fixture");
      }
      let mut expected_options = Vec::new();
      for project in &projects {
        let database_id: Uuid = project["database"]["id"].as_str().expect("Project ID").parse().expect("UUID");
        let role_id = |key: &str| project["fieldRoles"].as_array().expect("roles").iter().find(|role| role["roleKey"] == key).expect("semantic role")["fieldId"].as_str().expect("field ID").parse::<Uuid>().expect("UUID");
        let status_field=role_id("task.status");let priority_field=role_id("task.priority");
        let status_config: Value = sqlx::query_scalar("SELECT config_json FROM workspace_database_fields WHERE id=$1").bind(status_field).fetch_one(&pool).await.expect("status config");
        let priority_config: Value = sqlx::query_scalar("SELECT config_json FROM workspace_database_fields WHERE id=$1").bind(priority_field).fetch_one(&pool).await.expect("priority config");
        let status=status_config["options"][0].clone();let priority=priority_config["options"].as_array().expect("priority options").last().expect("native priority").clone();
        let row_id: Uuid = sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND row_kind='task' ORDER BY id LIMIT 1").bind(database_id).fetch_one(&pool).await.expect("metadata Task");
        for (field,option) in [(status_field,&status),(priority_field,&priority)] {
          execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_cell_values(row_id,database_id,field_id,value_json) VALUES($1,$2,$3,$4)").bind(row_id).bind(database_id).bind(field).bind(&option["id"])).await.expect("native metadata Cell");
        }
        expected_options.push((row_id.to_string(),status,priority));
      }
      // A persisted Task-kind Row in a Generic Database must still be excluded:
      // removing only the profile predicate would otherwise pass kind guards.
      let generic=Uuid::new_v4();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_databases(id,workspace_id,title,created_by,updated_by) VALUES($1,$2,'Generic Task control',$3,$3)").bind(generic).bind(workspace).bind(owner)).await.expect("Generic Database fixture");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_rows(id,database_id,title,position,row_kind,created_by) VALUES(gen_random_uuid(),$1,'Excluded Generic Task',0,'task',$2)").bind(generic).bind(owner)).await.expect("Generic Task-kind partition control");
      let query = "query($workspaceId:String!,$input:DatabaseTasksInput!,$first:Int,$after:String) { workspace(id:$workspaceId) { databaseTasks(input:$input,first:$first,after:$after) { totalCount projectCount nextCursor rows { workspaceId databaseId rowId title projectTitle status { id name colorRole group } assignees { id name } due { start allDay timeZone } priority { id name } canEdit hasDue } } } }";
      let input = json!({"scope":"All","timeZone":"Europe/Berlin"});
      let first = helpers::gql(&app, session, json!({"query":query,"variables":{"workspaceId":workspace,"input":input,"first":100}})).await;
      let first = gql_data(&first, &["workspace", "databaseTasks"]);
      assert_eq!(first["totalCount"],106);
      assert_eq!(first["projectCount"],2);
      assert_eq!(first["rows"].as_array().expect("page rows").len(),100);
      assert!(first["rows"].as_array().expect("rows").iter()
        .filter(|row|!expected_options.iter().any(|(id,_,_)|row["rowId"]==*id))
        .all(|row|row["status"]["id"]=="status.todo" && row["status"]["group"]=="NotStarted"),
        "absent Status Cells project their native default consistently with Task detail");
      for (row_id,status,priority) in &expected_options {
        let row=first["rows"].as_array().expect("rows").iter().find(|r| r["rowId"] == *row_id).expect("native option Task in first page");
        assert_eq!(row["status"]["id"],status["id"]);assert_eq!(row["status"]["name"],status["name"]);assert_eq!(row["status"]["colorRole"],status["colorRole"]);assert_eq!(row["status"]["group"],"NotStarted");
        assert_eq!(row["priority"]["id"],priority["id"]);assert_eq!(row["priority"]["name"],priority["name"]);
      }
      let assigned=first["rows"].as_array().expect("rows").iter().filter(|r| r["projectTitle"] == "Delivery Alpha").collect::<Vec<_>>();
      assert!(assigned.iter().all(|r| r["assignees"].as_array().expect("assignees").len()==1 && r["assignees"][0]["id"] == owner.to_string() && !r["assignees"][0]["name"].as_str().expect("authorized display name").is_empty()));
      let cursor = first["nextCursor"].as_str().expect("second page cursor");
      let next = helpers::gql(&app, session, json!({"query":query,"variables":{"workspaceId":workspace,"input":input,"first":100,"after":cursor}})).await;
      let next = gql_data(&next, &["workspace", "databaseTasks"]);
      assert_eq!(next["rows"].as_array().expect("last page").len(),6);
      assert!(next["nextCursor"].is_null());
      let first_ids: BTreeSet<_> = first["rows"].as_array().expect("first rows").iter().map(|r| r["rowId"].as_str().expect("row ID")).collect();
      assert!(next["rows"].as_array().expect("next rows").iter().all(|r| !first_ids.contains(r["rowId"].as_str().expect("row ID"))));
      let mine = helpers::gql(&app,session,json!({"query":query,"variables":{"workspaceId":workspace,"input":{"scope":"Mine","timeZone":"Europe/Berlin"},"first":100}})).await;
      assert_eq!(gql_data(&mine,&["workspace","databaseTasks"])["totalCount"],53);
      let changed = helpers::gql(&app,session,json!({"query":query,"variables":{"workspaceId":workspace,"input":{"scope":"Mine","timeZone":"Europe/Berlin"},"after":cursor}})).await;
      assert_eq!(gql_errors(&changed)[0]["extensions"]["code"],"MIX_DATABASE_QUERY_INVALID");
      let denied = helpers::gql(&app,outsider_session,json!({"query":query,"variables":{"workspaceId":workspace,"input":input}})).await;
      assert!(!gql_errors(&denied).is_empty(),"no foreign workspace count or rows");
      let foreign_workspace = helpers::create_workspace(&pool,outsider).await;
      let foreign = helpers::gql(&app,outsider_session,json!({"query":"mutation($input:CreateProjectInput!){createProject(input:$input){database{id}}}","variables":{"input":{"workspaceId":foreign_workspace,"title":"Private foreign Project","structurePreset":"TasksOnly"}}})).await;
      let foreign_project = gql_data(&foreign,&["createProject","database","id"]).as_str().expect("foreign Project ID").to_string();
      let foreign_task = helpers::gql(&app,outsider_session,json!({"query":"mutation($input:CreateDatabaseRowInput!){createDatabaseRow(input:$input){row{id}}}","variables":{"input":{"databaseId":foreign_project,"title":"Private foreign Task"}}})).await;
      assert!(gql_data(&foreign_task,&["createDatabaseRow","row","id"]).is_string());
      let selected = helpers::gql(&app,session,json!({"query":query,"variables":{"workspaceId":workspace,"input":{"scope":"All","timeZone":"Europe/Berlin","projectIds":[foreign_project]}}})).await;
      assert_eq!(gql_data(&selected,&["workspace","databaseTasks"])["totalCount"],0);
      // Fixed actor calendar clock crosses Berlin's spring DST boundary: the
      // local day is 23 hours, and all-day starts keep their Cell timezone.
      use myoxus_domain::database::{DatabaseTasksRead, DatabaseTasksQuery, DatabaseTaskScope, DatabaseTaskDuePreset};
      let project_id: Uuid = projects[0]["database"]["id"].as_str().expect("Project ID").parse().expect("UUID");
      let due_field: Uuid = projects[0]["fieldRoles"].as_array().expect("roles").iter().find(|r| r["roleKey"] == "task.dueDate").expect("due role")["fieldId"].as_str().expect("field ID").parse().expect("UUID");
      let task_ids: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND row_kind='task' ORDER BY id LIMIT 6").bind(project_id).fetch_all(&pool).await.expect("date fixture Rows");
      for (id,(start,all_day)) in task_ids.iter().zip([
        ("2026-03-28T23:00:00Z",true), ("2026-03-29T22:00:00Z",false),
        ("2026-03-27T23:00:00Z",true), ("2026-03-29T11:59:00Z",false),
        ("2026-04-04T22:00:00Z",false), ("2026-04-04T21:59:00Z",false),
      ]) {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_cell_values (row_id,database_id,field_id,value_json) VALUES ($1,$2,$3,$4)").bind(id).bind(project_id).bind(due_field).bind(json!({"start":start,"end":null,"allDay":all_day,"timeZone":"Europe/Berlin"}))).await.expect("mixed all-day/timed fixture");
      }
      let clock = "2026-03-29T12:00:00Z".parse::<chrono::DateTime<Utc>>().expect("clock");
      let read = DatabaseTasksRead {
        workspace_id:workspace,actor_id:owner,
        query:DatabaseTasksQuery { scope:DatabaseTaskScope::All,time_zone:"Europe/Berlin".into(),..Default::default() },
        evaluated_at:clock,local_today:chrono::NaiveDate::from_ymd_opt(2026,3,29).expect("date"),
        local_window_end:chrono::NaiveDate::from_ymd_opt(2026,4,5).expect("date"),
        today_start:"2026-03-28T23:00:00Z".parse().expect("start"),
        today_end:"2026-03-29T22:00:00Z".parse().expect("end"),
        window_end:"2026-04-04T22:00:00Z".parse().expect("window"),after:None,limit:500,can_edit:true,
      };
      let repository = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      for (preset,count) in [(DatabaseTaskDuePreset::Today,2),(DatabaseTaskDuePreset::Overdue,2),(DatabaseTaskDuePreset::NextSevenDays,4),(DatabaseTaskDuePreset::Unscheduled,100)] {
        let mut filtered=read.clone();filtered.query.due=Some(preset);
        let result=repository.list_workspace_tasks(filtered).await.expect("calendar Task query");
        assert_eq!(result.total_count,count,"calendar preset {preset:?}");
      }
      let dated=repository.list_workspace_tasks(read.clone()).await.expect("dated ordering");
      assert_eq!(dated.rows[0].row_id,task_ids[2],"earliest typed due start first");
      assert!(dated.rows[6..].iter().all(|r| r.due.is_none()),"undated Rows last");
      let mut continuation=read.clone();continuation.limit=2;
      continuation.after=Some(myoxus_domain::database::DatabaseTasksCursor {workspace_id:workspace,actor_id:owner,query:read.query.clone(),evaluated_at:clock,due_start:dated.rows[1].due.as_ref().map(|d|d.start),row_id:dated.rows[1].row_id,sort_key:None});
      let continued=repository.list_workspace_tasks(continuation).await.expect("dated keyset");
      assert_eq!(continued.rows[0].row_id,dated.rows[2].row_id);
      // Guarded definitions cannot be corrupted by SQL even with content admission.
      let role_before: Value=sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(role)) FROM database_field_roles role WHERE database_id=$1").bind(project_id).fetch_one(&pool).await.unwrap();
      for role_key in ["task.status","task.assignees","task.priority","task.dueDate"] {
        assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1 AND role_key=$2").bind(project_id).bind(role_key)).await.is_err());
      }
      let role_after: Value=sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(role)) FROM database_field_roles role WHERE database_id=$1").bind(project_id).fetch_one(&pool).await.unwrap();
      assert_eq!(role_before,role_after);
      let malformed = projects[0]["fieldRoles"].as_array().expect("roles").iter().find(|r| r["roleKey"] == "task.status").expect("status role")["fieldId"].as_str().expect("field ID").parse::<Uuid>().expect("UUID");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO workspace_database_cell_values (row_id,database_id,field_id,value_json) SELECT id,database_id,$1,'\"unknown-legacy-status\"'::jsonb FROM workspace_database_rows WHERE database_id=$2 AND row_kind='task' ORDER BY id DESC LIMIT 1")
        .bind(malformed).bind(projects[0]["database"]["id"].as_str().expect("Project ID").parse::<Uuid>().expect("UUID"))).await.expect("unknown legacy status fixture");
      let unavailable = helpers::gql(&app,session,json!({"query":query,"variables":{"workspaceId":workspace,"input":input}})).await;
      assert_eq!(gql_errors(&unavailable)[0]["extensions"]["code"],"MIX_DATABASE_TASK_UNAVAILABLE");
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner, outsider], body).await;
  });
}

#[test]
fn project_task_canonical_trash_and_semantic_dates_without_schedule_views() {
  helpers::block_on_large_stack("project-task-canonical-detail", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth_store, "task-detail-owner").await;
    let (outsider, outsider_session) = helpers::seed_user(&pool, &auth_store, "task-detail-outsider").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let project = helpers::gql(&app, session, json!({
        "query":"mutation($input:CreateProjectInput!){createProject(input:$input){database{id} fieldRoles{roleKey fieldId}}}",
        "variables":{"input":{"workspaceId":workspace,"title":"Canonical Task dates","structurePreset":"TasksOnly"}}
      })).await;
      let project = gql_data(&project, &["createProject"]);
      let database = project["database"]["id"].as_str().expect("Project ID");
      let role = |key: &str| project["fieldRoles"].as_array().expect("roles").iter()
        .find(|role| role["roleKey"] == key).expect("semantic role")["fieldId"].as_str().expect("field ID");
      let start = role("task.startDate");
      let due = role("task.dueDate");
      // The managed definition remains intact; this journey never opens a scheduling View.
      let scheduling_before: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_database_views WHERE database_id=$1 AND view_kind IN ('timeline','gantt')")
        .bind(database.parse::<Uuid>().unwrap()).fetch_one(&pool).await.unwrap();
      assert!(scheduling_before > 0);
      let date = |instant: &str| json!({"dateTime":{"start":instant,"allDay":false,"timeZone":"Europe/Berlin"}});
      let invalid = helpers::gql(&app, session, json!({
        "query":"mutation($input:CreateDatabaseRowInput!){createDatabaseRow(input:$input){row{id}}}",
        "variables":{"input":{"databaseId":database,"title":"Rejected pair","cells":[
          {"fieldId":start,"value":date("2026-10-25T02:00:00Z")},
          {"fieldId":due,"value":date("2026-10-25T01:00:00Z")}
        ]}}
      })).await;
      assert_eq!(gql_errors(&invalid)[0]["extensions"]["code"], "MIX_DATABASE_CELL_VALUE_INVALID");
      let templates = helpers::gql(&app, session, json!({
        "query":"query($workspace:String!,$database:ID!){workspace(id:$workspace){databaseRowTemplates(databaseId:$database){rowTemplate{id rowKind}}}}",
        "variables":{"workspace":workspace,"database":database}
      })).await;
      let template = gql_data(&templates,&["workspace","databaseRowTemplates"]).as_array().expect("native templates")
        .iter().find(|binding| binding["rowTemplate"]["rowKind"] == "task").expect("native Task template")["rowTemplate"]["id"].clone();
      let invalid_template = helpers::gql(&app, session, json!({
        "query":"mutation($input:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$input){row{id}}}",
        "variables":{"input":{"databaseId":database,"rowTemplateId":template,"title":"Rejected template pair","overrideCellValues":[
          {"fieldId":start,"value":date("2026-10-25T02:00:00Z")},
          {"fieldId":due,"value":date("2026-10-25T01:00:00Z")}
        ]}}
      })).await;
      assert_eq!(gql_errors(&invalid_template)[0]["extensions"]["code"], "MIX_DATABASE_CELL_VALUE_INVALID");
      let rejected_count: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM workspace_database_rows WHERE database_id=$1 AND title LIKE 'Rejected%'")
        .bind(database.parse::<Uuid>().unwrap()).fetch_one(&pool).await.expect("failed creates leave no Rows");
      assert_eq!(rejected_count,0);
      let created = helpers::gql(&app, session, json!({
        "query":"mutation($input:CreateDatabaseRowInput!){createDatabaseRow(input:$input){row{id editRevision contentDocument{documentId}}}}",
        "variables":{"input":{"databaseId":database,"title":"Canonical dates","cells":[
          {"fieldId":start,"value":date("2026-10-25T00:30:00Z")},
          {"fieldId":due,"value":date("2026-10-25T01:30:00Z")}
        ]}}
      })).await;
      let row = gql_data(&created, &["createDatabaseRow", "row"]);
      let row_id = row["id"].as_str().expect("Task ID");
      assert!(row["contentDocument"].is_null());
      let update = "mutation($input:UpdateDatabaseCellValueInput!){updateDatabaseCellValue(input:$input){editRevision}}";
      let rejected = helpers::gql(&app, session, json!({"query":update,"variables":{"input":{
        "databaseId":database,"rowId":row_id,"fieldId":due,"value":date("2026-10-24T23:30:00Z"),"expectedEditRevision":1
      }}})).await;
      assert_eq!(gql_errors(&rejected)[0]["extensions"]["code"], "MIX_DATABASE_CELL_VALUE_INVALID");
      let repo = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let row_uuid = row_id.parse::<Uuid>().expect("UUID");
      let due_uuid = due.parse::<Uuid>().expect("UUID");
      let invalid_value = DatabaseCellValueData::DateTime(DatabaseDateTimeValue {
        start: chrono::DateTime::parse_from_rfc3339("2026-10-24T23:30:00Z").unwrap().with_timezone(&Utc),
        end: None, all_day: false, time_zone: "Europe/Berlin".to_string(),
      });
      // Bypass application preflight and prove rollback of values and all
      // revisions for every transactional writer, not merely an error result.
      let before = serde_json::to_value(repo.get_row(row_uuid).await.expect("baseline read")).unwrap();
      let errors = [
        repo.update_cell_value(row_uuid, due_uuid, invalid_value.clone(), owner, Default::default(), None).await.unwrap_err(),
        repo.bulk_set_cell_value(&[row_uuid], due_uuid, invalid_value.clone(), owner,
          &HashMap::new(), false, vec![], Default::default()).await.unwrap_err(),
        repo.bulk_apply_cell_patches(database.parse().unwrap(), &[(row_uuid,due_uuid,Some(invalid_value))],
          owner, &HashMap::new(), false, vec![], Default::default()).await.unwrap_err(),
      ];
      for error in errors {
        assert!(matches!(error, myoxus_domain::repositories::RepositoryError::Validation(ref message)
          if message == "Project Task due date must not precede its start date"), "{error:?}");
      }
      let after = serde_json::to_value(repo.get_row(row_uuid).await.expect("rollback readback")).unwrap();
      assert_eq!(after,before,"all rejected writes preserve the original Row, Cells and Cell revisions");
      let priority = role("task.priority");
      let status = role("task.status");
      let priority_config: Value = sqlx::query_scalar("SELECT config_json FROM workspace_database_fields WHERE id=$1")
        .bind(priority.parse::<Uuid>().unwrap()).fetch_one(&pool).await.unwrap();
      let status_config: Value = sqlx::query_scalar("SELECT config_json FROM workspace_database_fields WHERE id=$1")
        .bind(status.parse::<Uuid>().unwrap()).fetch_one(&pool).await.unwrap();
      let status_option = status_config["options"][1].clone();
      for (field, value) in [(priority,json!({"select":priority_config["options"][1]["id"]})),
        (status,json!({"status":status_option["id"]}))] {
        let response=helpers::gql(&app,session,json!({"query":update,"variables":{"input":{
          "databaseId":database,"rowId":row_id,"fieldId":field,"value":value
        }}})).await;
        assert!(gql_errors(&response).is_empty(),"native property edit: {response}");
      }
      let activity=helpers::gql(&app,session,json!({
        "query":"query($w:String!,$r:ID!){workspace(id:$w){databaseRowActivity(rowId:$r,skip:0,take:50){eventType payload}}}",
        "variables":{"w":workspace,"r":row_id}
      })).await;
      let activity=gql_data(&activity,&["workspace","databaseRowActivity"]).as_array().expect("native activity");
      let priority_events=activity.iter().filter(|event| event["payload"]["fieldId"] == priority).collect::<Vec<_>>();
      assert_eq!(priority_events.len(),1,"a Project priority change must not also emit status history");
      assert_eq!(priority_events[0]["eventType"],"cell.changed");
      let status_event=activity.iter().find(|event| event["eventType"] == "row.status_changed").expect("native status activity");
      assert_eq!(status_event["payload"]["value"],status_option["id"],"persisted option identity remains intact");
      assert_eq!(status_event["payload"]["valueLabel"],status_option["name"]);
      let delete_revision=repo.get_row(row_uuid).await.unwrap().unwrap().row.edit_revision;
      let query = "query($workspace:String!,$database:ID!,$row:ID!,$trash:Boolean!){workspace(id:$workspace){databaseRow(databaseId:$database,rowId:$row,includeTrashed:$trash){row{id title editRevision deletedAt contentDocument{documentId}} cells{fieldId value{dateTime{start}}}}}}";
      let deleted = helpers::gql(&app, session, json!({
        "query":"mutation($input:DeleteDatabaseRowInput!){deleteDatabaseRow(input:$input)}",
        "variables":{"input":{"databaseId":database,"rowId":row_id,"expectedEditRevision":delete_revision}}
      })).await;
      assert!(gql_errors(&deleted).is_empty(), "{deleted}");
      let vars = json!({"workspace":workspace,"database":database,"row":row_id,"trash":true});
      let trash = helpers::gql(&app, session, json!({"query":query,"variables":vars})).await;
      let canonical = gql_data(&trash, &["workspace","databaseRow"]);
      assert_eq!(canonical["row"]["id"],row_id);
      assert!(!canonical["row"]["deletedAt"].is_null());
      assert!(canonical["row"]["contentDocument"].is_null());
      assert_eq!(canonical["cells"].as_array().expect("original Cells").len(), repo.get_row(row_uuid).await.expect("canonical repository read").expect("original Row").cells.len());
      let mut live_vars=vars.clone();live_vars["trash"]=json!(false);
      let live=helpers::gql(&app,session,json!({"query":query,"variables":live_vars})).await;
      assert!(gql_data(&live,&["workspace","databaseRow"]).is_null());
      let denied=helpers::gql(&app,outsider_session,json!({"query":query,"variables":vars})).await;
      assert!(!gql_errors(&denied).is_empty());
      assert!(denied["data"]["workspace"]["databaseRow"].is_null());
      let restored=helpers::gql(&app,session,json!({
        "query":"mutation($input:BulkRestoreDatabaseRowsInput!){bulkRestoreDatabaseRows(input:$input){transactionCommitted successCount failureCount}}",
        "variables":{"input":{"databaseId":database,"rowIds":[row_id],"expectedEditRevisions":[{
          "rowId":row_id,"expectedEditRevision":canonical["row"]["editRevision"]
        }]}}
      })).await;
      assert_eq!(gql_data(&restored,&["bulkRestoreDatabaseRows","successCount"]),1);
      let live=helpers::gql(&app,session,json!({"query":query,"variables":live_vars})).await;
      let live=gql_data(&live,&["workspace","databaseRow"]);
      assert_eq!(live["row"]["id"],row_id);assert!(live["row"]["deletedAt"].is_null());
      assert_eq!(live["cells"],canonical["cells"]);
      assert!(live["row"]["contentDocument"].is_null());
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner, outsider], body).await;
  });
}

#[test]
fn project_task_status_configuration_preserves_usage_and_serializes_native_writers() {
  helpers::block_on_large_stack("project-task-status-config", || async {
    use myoxus_domain::database::{DatabaseCellValue, DatabaseStatusGroup};
    use myoxus_domain::repositories::RepositoryError;
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth_store, "task-status-config-owner").await;
    let writer_pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let schema_pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let project = helpers::gql(&app, session, json!({
        "query":"mutation($input:CreateProjectInput!){createProject(input:$input){database{id} fieldRoles{roleKey fieldId}}}",
        "variables":{"input":{"workspaceId":workspace,"title":"Status configuration","structurePreset":"TasksOnly"}}
      })).await;
      let project = gql_data(&project, &["createProject"]);
      let database: Uuid = project["database"]["id"].as_str().unwrap().parse().unwrap();
      let status: Uuid = project["fieldRoles"].as_array().unwrap().iter().find(|role|role["roleKey"]=="task.status").unwrap()["fieldId"].as_str().unwrap().parse().unwrap();
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let native = repo.get_database(database).await.unwrap().unwrap();
      let status_field = native.fields.iter().find(|field|field.id==status).unwrap();
      let DatabaseFieldConfig::Status(config) = status_field.config.clone() else {panic!("native Status")};
      let todo = config.default_option_id.clone();
      let active = config.options.iter().find(|option|option.group==DatabaseStatusGroup::Active).unwrap().id.clone();
      let response = helpers::gql(&app,session,json!({
        "query":"mutation($i:CreateDatabaseRowInput!){createDatabaseRow(input:$i){row{id}}}",
        "variables":{"i":{"databaseId":database,"title":"Live task","cells":[{"fieldId":status,"value":{"status":todo}}]}}
      })).await;
      let task:Uuid=gql_data(&response,&["createDatabaseRow","row","id"]).as_str().unwrap().parse().unwrap();
      let snapshot=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      let before=serde_json::to_value(repo.get_row(task).await.unwrap()).unwrap();
      // Every structural mutation is denied, including harmless presentation changes and Force.
      for mutation in 0..4 {
        let mut next=config.clone();
        match mutation {
          0=>next.options.retain(|option|option.id!=todo),
          1=>next.options[0].group=DatabaseStatusGroup::Complete,
          2=>next.options[0].name="Renamed".into(),
          _=>next.options.reverse(),
        }
        let response=helpers::gql(&app,session,json!({
          "query":"mutation($i:UpdateDatabaseFieldInput!){updateDatabaseField(input:$i){id}}",
          "variables":{"i":{"databaseId":database,"fieldId":status,"force":true,"config":{"status":{
            "defaultOptionId":next.default_option_id,"options":next.options.iter().map(|option|json!({"id":option.id,"name":option.name,"group":format!("{:?}",option.group),"colorRole":option.color_role,"position":option.position})).collect::<Vec<_>>()
          }}}}
        })).await;
        assert_eq!(gql_errors(&response)[0]["extensions"]["code"],"MIX_DATABASE_FORBIDDEN");
        assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),snapshot);
        assert_eq!(serde_json::to_value(repo.get_row(task).await.unwrap()).unwrap(),before);
      }
      let templates=helpers::gql(&app,session,json!({
        "query":"query($w:String!,$d:ID!){workspace(id:$w){databaseRowTemplates(databaseId:$d){rowTemplate{id rowKind}}}}",
        "variables":{"w":workspace,"d":database}
      })).await;
      let template=gql_data(&templates,&["workspace","databaseRowTemplates"]).as_array().unwrap().iter().find(|binding|binding["rowTemplate"]["rowKind"]=="task").expect("native Task template")["rowTemplate"]["id"].as_str().unwrap().parse::<Uuid>().unwrap();
      let template_before=serde_json::to_value(repo.get_row_template(template).await.unwrap()).unwrap();
      let rejected_template=helpers::gql(&app,session,json!({
        "query":"mutation($i:UpdateDatabaseRowTemplateInput!){updateDatabaseRowTemplate(input:$i){rowTemplate{id}}}",
        "variables":{"i":{"rowTemplateId":template,"expectedEditRevision":repo.get_row_template(template).await.unwrap().unwrap().edit_revision,"initialCellValues":[{"fieldId":status,"value":{"status":"gone"}}]}}
      })).await;
      assert_eq!(gql_errors(&rejected_template)[0]["extensions"]["code"],"MIX_DATABASE_ROW_TEMPLATE_CELL_VALUE_INVALID");
      assert_eq!(serde_json::to_value(repo.get_row_template(template).await.unwrap()).unwrap(),template_before);
      // Invalid queued values still fail at every locked native write boundary.
      let stale=DatabaseCellValueData::Status("gone".into());
      let errors=[
        repo.update_cell_value(task,status,stale.clone(),owner,Default::default(),None).await.unwrap_err(),
        repo.bulk_set_cell_value(&[task],status,stale.clone(),owner,&HashMap::new(),true,vec![],Default::default()).await.unwrap_err(),
        repo.bulk_apply_cell_patches(database,&[(task,status,Some(stale.clone()))],owner,&HashMap::new(),true,vec![],Default::default()).await.unwrap_err(),
        repo.create_row(database,Uuid::new_v4(),DatabaseRowKind::Task,"Stale Task".into(),owner,vec![DatabaseCellValue{
          row_id:Uuid::nil(),field_id:status,field_type:DatabaseFieldType::Status,value:stale,updated_by:Some(owner),edit_revision:1,updated_at:Utc::now(),
        }],Default::default()).await.unwrap_err(),
      ];
      for error in errors {assert!(matches!(error,RepositoryError::Validation(ref message) if message=="database project task status value invalid"),"{error:?}");}
      assert_eq!(serde_json::to_value(repo.get_row(task).await.unwrap()).unwrap(),before);
      // A native Row writer owns Status SHARE while waiting on Row UPDATE.
      let mut blocker=pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_database_rows WHERE id=$1 FOR UPDATE").bind(task).fetch_one(&mut *blocker).await.unwrap();
      let blocker_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *blocker).await.unwrap();
      let writer_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&writer_pool).await.unwrap();
      let writer_repo=PgDatabaseRepository::new(writer_pool.clone(),crate::helpers::database_starter_catalog());
      jobs.spawn(async move {(0,writer_repo.update_cell_value(task,status,DatabaseCellValueData::Status(active),owner,Default::default(),None).await.map(|_|()))});
      tokio::time::timeout(std::time::Duration::from_secs(5),async {
        loop {if sqlx::query_scalar::<_,bool>("SELECT $2=ANY(pg_blocking_pids($1))").bind(writer_pid).bind(blocker_pid).fetch_one(&pool).await.unwrap(){break;}tokio::time::sleep(std::time::Duration::from_millis(10)).await;}
      }).await.expect("native writer reaches Row after locking Status");
      let schema_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&schema_pool).await.unwrap();
      let schema_repo=PgDatabaseRepository::new(schema_pool.clone(),crate::helpers::database_starter_catalog());
      jobs.spawn(async move {(1,schema_repo.update_field(status,None,Some(DatabaseFieldConfig::Status(config)),None,Default::default()).await.map(|_|()))});
      tokio::time::timeout(std::time::Duration::from_secs(5),async {
        loop {if sqlx::query_scalar::<_,bool>("SELECT $2=ANY(pg_blocking_pids($1))").bind(schema_pid).bind(writer_pid).fetch_one(&pool).await.unwrap(){break;}tokio::time::sleep(std::time::Duration::from_millis(10)).await;}
      }).await.expect("native schema writer serializes behind current Status use");
      blocker.commit().await.unwrap();
      let mut outcomes=BTreeMap::new();
      for _ in 0..2 {let(kind,result)=tokio::time::timeout(std::time::Duration::from_secs(5),jobs.join_next()).await.unwrap().unwrap().unwrap();outcomes.insert(kind,result);}
      outcomes.remove(&0).unwrap().expect("current native status value remains writable");
      outcomes.remove(&1).unwrap().expect_err("native managed schema remains protected");
      assert_eq!(repo.get_database(database).await.unwrap().unwrap().fields.iter().find(|field|field.id==status).unwrap().edit_revision,status_field.edit_revision);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1").bind(database).fetch_one(&pool).await.unwrap(),1);
    }).catch_unwind().await;
    jobs.shutdown().await;
    writer_pool.close().await;
    schema_pool.close().await;
    finish_database_fixture(&pool, &[owner], body).await;
  });
}

#[test]
fn task_capture_atomic_receipt_retry_conflict_and_purge() {
  helpers::block_on_large_stack("task-capture-receipt", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner, session) = helpers::seed_user(&pool, &auth_store, "task-capture-owner").await;
    let (foreign_owner, _) = helpers::seed_user(&pool, &auth_store, "task-capture-foreign").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let foreign_workspace = helpers::create_workspace(&pool, foreign_owner).await;
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth_store.clone();
      let services = DatabaseServices::new(repo.clone(), DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)), DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled());
      let project = services.definition.create_project(owner, myoxus_application::database::CreateDatabaseProject {
        workspace_id: workspace, title: "Capture destination".into(), description: None,
        priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
        default_currency: "EUR".into(),
      }).await.expect("native Project");
      let source = Uuid::new_v4();
      let foreign_source = Uuid::new_v4();
      for (id, ws, actor) in [(source, workspace, owner), (foreign_source, foreign_workspace, foreign_owner)] {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO docs(id,external_id,workspace_id,title,created_by,updated_by) VALUES($1,$2,$3,'Original',$4,$4)")
          .bind(id).bind(format!("origin-{id}")).bind(ws).bind(actor)).await.expect("source doc");
      }
      let assignee_field = project.field_roles.iter().find(|r| r.role_key == "task.assignees").expect("assignees").field_id;
      let priority_field = project.field_roles.iter().find(|r| r.role_key == "task.priority").expect("priority").field_id;
      let priority = match &project.fields.iter().find(|f| f.id == priority_field).expect("priority field").config {
        DatabaseFieldConfig::Select(c) => c.options[0].id.clone(),
        _ => panic!("priority select config"),
      };
      let request = Uuid::new_v4();
      let input = json!({"workspaceId":workspace,"databaseId":project.database.id,"requestId":request,
        "sourceExternalId":format!("origin-{source}"),"sourceDocumentId":source,"blockId":"paragraph-1","title":"  Captured Task  ","cells":[{"fieldId":assignee_field,"value":{"users":[]}},{"fieldId":priority_field,"value":{"select":priority}}]});
      let mutation = "mutation($input:CreateDatabaseTaskFromSourceInput!){createDatabaseTaskFromSource(input:$input){requestId rowId databaseId editRevision state replayed source{documentId externalId state title} record{row{id rowKind title contentDocument{documentId} source{documentId state}}}}}";
      // Keep the valid local key: an unresolvable foreign key would reject
      // even without the immutable UUID equality guard. Rejection must not
      // consume this request before its corrected admission and replay below.
      let admission_counts_sql = "SELECT (SELECT count(*) FROM workspace_database_rows WHERE database_id=$1), (SELECT count(*) FROM workspace_database_cell_values WHERE database_id=$1), (SELECT count(*) FROM database_row_source_links source JOIN workspace_database_rows row ON row.id=source.row_id WHERE row.database_id=$1), (SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$2 AND workspace_id=$3)";
      let before_admission: (i64,i64,i64,i64) = sqlx::query_as(admission_counts_sql)
        .bind(project.database.id).bind(owner).bind(workspace).fetch_one(&pool).await.expect("empty capture admission inventory");
      assert_eq!(before_admission,(0,0,0,0));
      let mut mismatched_identity=input.clone();mismatched_identity["sourceDocumentId"]=json!(foreign_source);
      let identity_rejected=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":mismatched_identity}})).await;
      let identity_errors=gql_errors(&identity_rejected);
      assert_eq!(identity_errors.len(),1);
      assert_eq!(identity_errors[0]["extensions"]["code"],"MIX_DATABASE_FORBIDDEN");
      assert!(identity_rejected["data"]["createDatabaseTaskFromSource"].is_null());
      let after_rejection: (i64,i64,i64,i64) = sqlx::query_as(admission_counts_sql)
        .bind(project.database.id).bind(owner).bind(workspace).fetch_one(&pool).await.expect("rejected source identity inventory");
      assert_eq!(after_rejection,before_admission,"wrong immutable UUID must create no Row, Cells, source link or receipt");
      // Simulate an unknown outcome by discarding the first response; a retry
      // races the same admitted request and must read the exact original Row.
      let (first, retry) = futures_util::join!(
        helpers::gql(&app, session, json!({"query":mutation,"variables":{"input":input}})),
        helpers::gql(&app, session, json!({"query":mutation,"variables":{"input":input}})));
      let a = gql_data(&first, &["createDatabaseTaskFromSource"]);
      let b = gql_data(&retry, &["createDatabaseTaskFromSource"]);
      assert_eq!(a["rowId"], b["rowId"]);
      assert_eq!(a["requestId"],request.to_string());
      assert_eq!(b["requestId"],request.to_string());
      assert_ne!(a["replayed"], b["replayed"]);
      assert_eq!(a["record"]["row"]["title"], "Captured Task");
      assert_eq!(a["record"]["row"]["rowKind"], "task");
      assert!(a["record"]["row"]["contentDocument"].is_null());
      assert_eq!(a["record"]["row"]["source"]["documentId"], source.to_string());
      let row_id = Uuid::parse_str(a["rowId"].as_str().unwrap()).unwrap();
      let mut normalized = input.clone(); normalized["title"] = json!("Captured Task");
      normalized["cells"].as_array_mut().expect("cells").reverse();
      let normalized_retry = helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":normalized}})).await;
      assert_eq!(gql_data(&normalized_retry,&["createDatabaseTaskFromSource"])["rowId"], row_id.to_string());
      let counts: (i64,i64,i64) = sqlx::query_as("SELECT (SELECT count(*) FROM workspace_database_rows WHERE database_id=$1), (SELECT count(*) FROM database_row_source_links WHERE row_id=$2), (SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$3 AND workspace_id=$4)")
        .bind(project.database.id).bind(row_id).bind(owner).bind(workspace).fetch_one(&pool).await.expect("capture counts");
      assert_eq!(counts, (1,1,1));
      let backlinks: i64 = sqlx::query_scalar("SELECT count(*) FROM database_document_references WHERE row_id=$1 AND reference_kind='task_source' AND resolved_target_doc_id=$2")
        .bind(row_id).bind(source).fetch_one(&pool).await.unwrap();
      assert_eq!(backlinks, 1);
      let mut changed = input.clone(); changed["title"] = json!("Different work");
      let conflict = helpers::gql(&app, session, json!({"query":mutation,"variables":{"input":changed}})).await;
      assert_eq!(gql_errors(&conflict)[0]["extensions"]["code"], "MIX_DATABASE_TASK_CAPTURE_REQUEST_CONFLICT");
      let mut foreign = input.clone(); foreign["requestId"]=json!(Uuid::new_v4());
      foreign["sourceDocumentId"]=json!(foreign_source); foreign["sourceExternalId"]=json!(format!("origin-{foreign_source}"));
      let rejected = helpers::gql(&app, session, json!({"query":mutation,"variables":{"input":foreign}})).await;
      assert_eq!(gql_errors(&rejected)[0]["extensions"]["code"], "MIX_DATABASE_FORBIDDEN");
      let receipt_query = "query($ws:String!,$req:ID!){workspace(id:$ws){databaseTaskCaptureReceipt(requestId:$req){rowId state source{documentId externalId title state}}}}";
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET blocked=true WHERE id=$1").bind(source)).await.unwrap();
      let source_revoked = helpers::gql(&app,session,json!({"query":receipt_query,"variables":{"ws":workspace,"req":request}})).await;
      assert_eq!(gql_errors(&source_revoked)[0]["extensions"]["code"],"MIX_DATABASE_FORBIDDEN");
      assert!(source_revoked["data"]["workspace"]["databaseTaskCaptureReceipt"].is_null());
      let mut blocked_input=input.clone(); blocked_input["requestId"]=json!(Uuid::new_v4());
      let blocked=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":blocked_input}})).await;
      assert_eq!(gql_errors(&blocked)[0]["extensions"]["code"],"MIX_DATABASE_FORBIDDEN");
      let blocked_receipts:i64=sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE workspace_id=$1 AND actor_id=$2")
        .bind(workspace).bind(owner).fetch_one(&pool).await.unwrap();
      assert_eq!(blocked_receipts,1);
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET blocked=false,workspace_id=$2 WHERE id=$1").bind(source).bind(foreign_workspace)).await.unwrap();
      let moved=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      let moved_source=&gql_data(&moved,&["createDatabaseTaskFromSource"])["source"];
      assert_eq!(moved_source["documentId"],source.to_string()); assert_eq!(moved_source["state"],"Unavailable");
      assert!(moved_source["externalId"].is_null()); assert!(moved_source["title"].is_null());
      let detail=helpers::gql(&app,session,json!({"query":"query($ws:String!,$db:ID!,$row:ID!){workspace(id:$ws){databaseRow(databaseId:$db,rowId:$row){row{source{documentId externalId title state}}}}}","variables":{"ws":workspace,"db":project.database.id,"row":row_id}})).await;
      let detail_source=&gql_data(&detail,&["workspace","databaseRow"])["row"]["source"];
      assert_eq!(detail_source["state"],"Unavailable"); assert!(detail_source["externalId"].is_null()); assert!(detail_source["title"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET workspace_id=$2 WHERE id=$1").bind(source).bind(workspace)).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2").bind(workspace).bind(owner)).await.unwrap();
      let destination_revoked=helpers::gql(&app,session,json!({"query":receipt_query,"variables":{"ws":workspace,"req":request}})).await;
      assert_eq!(gql_errors(&destination_revoked)[0]["extensions"]["code"],"MIX_DATABASE_FORBIDDEN");
      assert!(destination_revoked["data"]["workspace"]["databaseTaskCaptureReceipt"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Owner' WHERE workspace_id=$1 AND user_id=$2").bind(workspace).bind(owner)).await.unwrap();
      // A storage-layer invalid initial Cell fails after receipt admission;
      // rollback must remove that admission and all native Row writes.
      let failed_request = Uuid::new_v4();
      let failed = repo.create_task_capture("Rollback".into(), vec![myoxus_domain::database::DatabaseCellValue {
        row_id: Uuid::new_v4(), field_id: Uuid::new_v4(), field_type: DatabaseFieldType::Text,
        value: DatabaseCellValueData::Text("invalid field".into()), updated_by: Some(owner), edit_revision:1,updated_at:Utc::now(),
      }], myoxus_domain::database::DatabaseTaskCaptureReceipt {
        actor_id:owner,workspace_id:workspace,request_id:failed_request,fingerprint:"rollback".into(),database_id:project.database.id,
        row_id:Uuid::new_v4(),edit_revision:1,source:myoxus_domain::database::DatabaseTaskSource {
          source_workspace_id:workspace,document_id:source,external_id:format!("origin-{source}"),block_id:None,selection_anchor:None,
        },
      }, myoxus_domain::database::DatabaseEditPrecondition::default().in_workspace(workspace)).await;
      assert!(failed.is_err());
      assert!(repo.get_task_capture_receipt(owner,workspace,failed_request).await.unwrap().is_none());
      let rows: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1").bind(project.database.id).fetch_one(&pool).await.unwrap();
      assert_eq!(rows,1);
      let racing_request=Uuid::new_v4();
      let mut left=input.clone(); left["requestId"]=json!(racing_request); left["title"]=json!("First competing capture");
      let mut right=left.clone(); right["title"]=json!("Different competing capture");
      let (left_result,right_result)=futures_util::join!(
        helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":left}})),
        helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":right}})));
      let errors=[gql_errors(&left_result),gql_errors(&right_result)];
      assert_eq!(errors.iter().filter(|e| e.is_empty()).count(),1);
      assert_eq!(errors.iter().find(|e| !e.is_empty()).unwrap()[0]["extensions"]["code"],"MIX_DATABASE_TASK_CAPTURE_REQUEST_CONFLICT");
      let racing_counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM workspace_database_rows WHERE database_id=$1),(SELECT count(*) FROM database_task_capture_receipts WHERE workspace_id=$2 AND actor_id=$3),(SELECT count(*) FROM database_row_source_links s JOIN workspace_database_rows r ON r.id=s.row_id WHERE r.database_id=$1)")
        .bind(project.database.id).bind(workspace).bind(owner).fetch_one(&pool).await.unwrap();
      assert_eq!(racing_counts,(2,2,2));
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET deleted_at=now() WHERE id=$1").bind(project.database.id)).await.unwrap();
      let root_trash=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      let root_result=gql_data(&root_trash,&["createDatabaseTaskFromSource"]);
      assert_eq!(root_result["rowId"],row_id.to_string()); assert_eq!(root_result["state"],"Trashed"); assert!(root_result["record"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET deleted_at=NULL WHERE id=$1").bind(project.database.id)).await.unwrap();
      let root_restored=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      let restored_result=gql_data(&root_restored,&["createDatabaseTaskFromSource"]);
      assert_eq!(restored_result["rowId"],row_id.to_string()); assert_eq!(restored_result["state"],"Available");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET deleted_at=now() WHERE id=$1").bind(row_id)).await.unwrap();
      let trashed=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      assert_eq!(gql_data(&trashed,&["createDatabaseTaskFromSource"])["state"],"Trashed");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM docs WHERE id=$1").bind(source)).await.unwrap();
      let unavailable=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      assert_eq!(gql_data(&unavailable,&["createDatabaseTaskFromSource"])["source"]["state"],"Unavailable");
      let replacement=Uuid::new_v4();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("INSERT INTO docs(id,external_id,workspace_id,title,created_by,updated_by) VALUES($1,$2,$3,'Replacement must stay private',$4,$4)")
        .bind(replacement).bind(format!("origin-{source}")).bind(workspace).bind(owner)).await.unwrap();
      let reused=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      let reused_source=&gql_data(&reused,&["createDatabaseTaskFromSource"])["source"];
      assert_eq!(reused_source["documentId"],source.to_string()); assert_eq!(reused_source["state"],"Unavailable");
      assert!(reused_source["externalId"].is_null()); assert!(reused_source["title"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_databases WHERE id=$1").bind(project.database.id)).await.unwrap();
      let purged=helpers::gql(&app,session,json!({"query":mutation,"variables":{"input":input}})).await;
      let result=gql_data(&purged,&["createDatabaseTaskFromSource"]);
      assert_eq!(result["state"],"Missing"); assert_eq!(result["rowId"],row_id.to_string()); assert!(result["record"].is_null());
      let readback=helpers::gql(&app,session,json!({"query":"query($ws:String!,$req:ID!){workspace(id:$ws){databaseTaskCaptureReceipt(requestId:$req){rowId state}}}","variables":{"ws":workspace,"req":request}})).await;
      assert_eq!(gql_data(&readback,&["workspace","databaseTaskCaptureReceipt"])["rowId"],row_id.to_string());
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner, foreign_owner], body).await;
    let receipt_count: i64 =
      sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=ANY($1)")
        .bind(&[owner, foreign_owner][..])
        .fetch_one(&pool)
        .await
        .expect("receipt cleanup boundary");
    assert_eq!(receipt_count, 0);
  });
}

#[test]
fn task_capture_serializes_status_schema_and_workspace_root_lock_order() {
  helpers::block_on_large_stack("task-capture-lock-order", || async {
    async fn wait_for_blocker(pool: &PgPool, pid: i32, expected: i32) {
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
          let waiting: bool = sqlx::query_scalar("SELECT $2 = ANY(pg_blocking_pids($1))")
            .bind(pid)
            .bind(expected)
            .fetch_one(pool)
            .await
            .expect("known SQL blocker");
          if waiting {
            break;
          }
          tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
      })
      .await
      .expect("capture/schema writer must reach the known blocker");
    }
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner, _) = helpers::seed_user(&pool, &auth_store, "task-capture-lock-owner").await;
    let writer_pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let schema_pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      helpers::create_workspace_root_doc(&pool, workspace, owner).await;
      let source = helpers::create_doc(&pool, workspace, owner).await;
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth_store.clone();
      let services = DatabaseServices::new(repo.clone(),DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions.clone())),DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled());
      let project = services.definition.create_project(owner,myoxus_application::database::CreateDatabaseProject {
        workspace_id:workspace,title:"Capture lock ordering".into(),description:None,
        priority_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        complexity_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        structure_preset:myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,default_currency:"EUR".into(),
      }).await.unwrap();
      let database=project.database.id;
      let status=project.field_roles.iter().find(|r|r.role_key=="task.status").unwrap().field_id;
      let base=project.fields.iter().find(|f|f.id==status).unwrap().config.clone();
      let writer_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&writer_pool).await.unwrap();
      let schema_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&schema_pool).await.unwrap();
      let mut blocker=pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_database_fields WHERE id=$1 FOR UPDATE").bind(status).fetch_one(&mut *blocker).await.unwrap();
      let blocker_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *blocker).await.unwrap();
      let schema_repo=PgDatabaseRepository::new(schema_pool.clone(), crate::helpers::database_starter_catalog());
      jobs.spawn(async move {(0,schema_repo.update_field(status,None,Some(base),None,Default::default()).await.map(|_|()).map_err(|e|e.to_string()))});
      wait_for_blocker(&pool,schema_pid,blocker_pid).await;
      let capture_request=Uuid::new_v4();let row=Uuid::new_v4();
      let capture_repo=PgDatabaseRepository::new(writer_pool.clone(), crate::helpers::database_starter_catalog());
      jobs.spawn(async move {(1,capture_repo.create_task_capture("Rejected stale status".into(),vec![myoxus_domain::database::DatabaseCellValue {
        row_id:row,field_id:status,field_type:DatabaseFieldType::Status,value:DatabaseCellValueData::Status("capture-removable".into()),
        updated_by:Some(owner),edit_revision:1,updated_at:Utc::now(),
      }],myoxus_domain::database::DatabaseTaskCaptureReceipt {
        actor_id:owner,workspace_id:workspace,request_id:capture_request,fingerprint:"stale-status".into(),database_id:database,row_id:row,edit_revision:1,
        source:myoxus_domain::database::DatabaseTaskSource {source_workspace_id:workspace,document_id:source,external_id:source.to_string(),block_id:None,selection_anchor:None},
      }, myoxus_domain::database::DatabaseEditPrecondition::default().in_workspace(workspace)).await.map(|_|()).map_err(|e|e.to_string()))});
      wait_for_blocker(&pool,writer_pid,schema_pid).await;
      blocker.commit().await.unwrap();
      let mut outcomes=BTreeMap::new();
      for _ in 0..2 {let (kind,result)=tokio::time::timeout(std::time::Duration::from_secs(5),jobs.join_next()).await.unwrap().unwrap().unwrap();outcomes.insert(kind,result);}
      outcomes.remove(&0).unwrap().expect_err("native structural writer remains protected");
      let rejected=outcomes.remove(&1).unwrap().unwrap_err();
      assert!(rejected.contains("status"),"{rejected}");
      let counts:(i64,i64,i64)=sqlx::query_as("SELECT (SELECT count(*) FROM workspace_database_rows WHERE database_id=$1),(SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$2 AND workspace_id=$3),(SELECT count(*) FROM database_row_source_links WHERE row_id=$4)")
        .bind(database).bind(owner).bind(workspace).bind(row).fetch_one(&pool).await.unwrap();
      assert_eq!(counts,(0,0,0),"schema-first capture rejection has zero committed effects");
      // Match the real move-manifest order: root first, then Database. Capture
      // must wait at the root without already holding the destination lock.
      let mut mover=pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM docs WHERE id=$1 FOR UPDATE").bind(workspace).fetch_one(&mut *mover).await.unwrap();
      let mover_pid:i32=sqlx::query_scalar("SELECT pg_backend_pid()").fetch_one(&mut *mover).await.unwrap();
      let capture_service=DatabaseServices::new(Arc::new(PgDatabaseRepository::new(writer_pool.clone(), crate::helpers::database_starter_catalog())),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),Arc::new(PermissionService::new(permissions)),DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled());
      let root_request=Uuid::new_v4();
      jobs.spawn(async move {(2,capture_service.editing.create_task_from_source(owner,myoxus_application::database::DatabaseTaskCaptureInput {
        workspace_id:workspace,database_id:database,request_id:root_request,source_document_id:workspace,source_external_id:workspace.to_string(),
        block_id:None,selection_anchor:None,title:"Authorized root-origin capture".into(),cells:vec![],
      }).await.map(|r|{assert!(!r.replayed);assert_eq!(r.receipt.source.document_id,workspace);}).map_err(|e|e.to_string()))});
      wait_for_blocker(&pool,writer_pid,mover_pid).await;
      sqlx::query("SELECT id FROM workspace_databases WHERE id=$1 FOR UPDATE NOWAIT").bind(database)
        .fetch_one(&mut *mover).await.expect("root-blocked capture must not own the Database lock");
      mover.commit().await.unwrap();
      let (_,result)=tokio::time::timeout(std::time::Duration::from_secs(5),jobs.join_next()).await.unwrap().unwrap().unwrap();
      result.expect("root-origin capture completes after manifest locks release");
      assert!(repo.get_task_capture_receipt(owner,workspace,root_request).await.unwrap().is_some());
    }).catch_unwind().await;
    jobs.shutdown().await;
    writer_pool.close().await;
    schema_pool.close().await;
    finish_database_fixture(&pool, &[owner], body).await;
  });
}

#[test]
fn task_references_preserve_explicit_scope_order_lifecycle_and_current_acl() {
  helpers::block_on_large_stack("task-reference-batch", || async {
    async fn project(app: &axum::Router, session: Uuid, workspace: Uuid, title: &str) -> Uuid {
      let response = helpers::gql(
        app,
        session,
        json!({"query":"mutation($input:CreateProjectInput!){createProject(input:$input){database{id}}}",
        "variables":{"input":{"workspaceId":workspace,"title":title,"structurePreset":"TasksOnly"}}}),
      )
      .await;
      gql_data(&response, &["createProject", "database", "id"])
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
    }
    async fn row(app: &axum::Router, session: Uuid, database: Uuid, title: &str, cells: Value) -> Uuid {
      let response = helpers::gql(
        app,
        session,
        json!({"query":"mutation($input:CreateDatabaseRowInput!){createDatabaseRow(input:$input){row{id}}}",
        "variables":{"input":{"databaseId":database,"title":title,"cells":cells}}}),
      )
      .await;
      gql_data(&response, &["createDatabaseRow", "row", "id"])
        .as_str()
        .unwrap()
        .parse()
        .unwrap()
    }
    let (app, pool, auth) = helpers::setup_app().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "task-reference-owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth, "task-reference-reader").await;
    let (foreign_owner, foreign_session) = helpers::seed_user(&pool, &auth, "task-reference-foreign-owner").await;
    let body=AssertUnwindSafe(async {
      let workspace=helpers::create_workspace(&pool,owner).await;
      let foreign_workspace=helpers::create_workspace(&pool,foreign_owner).await;
      helpers::add_workspace_member(&pool,workspace,reader).await;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace).bind(reader)).await.unwrap();
      let database=project(&app,session,workspace,"Reference Project").await;
      let other=project(&app,session,workspace,"Trashed Reference Project").await;
      let broken=project(&app,session,workspace,"Unrelated malformed Project").await;
      let foreign=project(&app,foreign_session,foreign_workspace,"Private foreign Project").await;
      let repo=PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let schema=repo.get_database(database).await.unwrap().unwrap();
      let role=|key:&str|schema.field_roles.iter().find(|r|r.role_key==key).expect("native role").field_id;
      let status=role("task.status");let assignees=role("task.assignees");let due=role("task.dueDate");
      let DatabaseFieldConfig::Status(status_config)=&schema.fields.iter().find(|f|f.id==status).unwrap().config else {panic!("Status")};
      let complete=status_config.options.iter().find(|o|o.group==myoxus_domain::database::DatabaseStatusGroup::Complete).unwrap().id.clone();
      let live=row(&app,session,database,"Live referenced Task",json!([
        {"fieldId":assignees,"value":{"users":[reader]}},
        {"fieldId":due,"value":{"dateTime":{"start":"2026-11-01T12:00:00Z","allDay":false,"timeZone":"UTC"}}}
      ])).await;
      let closed=row(&app,session,database,"Closed referenced Task",json!([{"fieldId":status,"value":{"status":complete}}])).await;
      let trash=row(&app,session,database,"Trashed referenced Task",json!([])).await;
      let root_trash=row(&app,session,other,"Task in trashed Project",json!([])).await;
      let broken_row=row(&app,session,broken,"Unavailable schema Task",json!([])).await;
      let private=row(&app,foreign_session,foreign,"Private foreign Task",json!([])).await;
      let generic=helpers::gql(&app,session,json!({"query":"mutation($w:ID!){createDatabase(input:{workspaceId:$w,title:\"Generic records\",initialViewKind:Table}){database{id}}}","variables":{"w":workspace}})).await;
      let generic:Uuid=gql_data(&generic,&["createDatabase","database","id"]).as_str().unwrap().parse().unwrap();
      let record=row(&app,session,generic,"Ordinary record",json!([])).await;
      // Imported/stale foreign user IDs must not become visible assignee data.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(live).bind(assignees).bind(json!([reader,foreign_owner]))).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET deleted_at=now() WHERE id=$1").bind(trash)).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET deleted_at=now() WHERE id=$1").bind(other)).await.unwrap();
      let broken_record=repo.get_database(broken).await.unwrap().unwrap();
      let mut broken_installation=broken_record.database.managed_installation.clone().unwrap();
      broken_installation.readiness=myoxus_domain::database::DatabaseManagedSchemaReadiness::Unavailable;
      broken_installation.reason_code=Some("MANAGED_STRUCTURE_MISMATCH".into());
      repo.commit_managed_schema(broken,&broken_record,None,broken_installation).await.expect("native unavailable admission fixture");
      let query="query($w:String!,$targets:[DatabaseTaskReferenceInput!]!){workspace(id:$w){databaseTaskReferences(targets:$targets){workspaceId databaseId rowId state task{workspaceId databaseId rowId title projectTitle editRevision deletedAt canEdit status{id group} assignees{id name} due{start allDay timeZone}}}}}";
      let target=|scope:Uuid,db:Uuid,id:Uuid|json!({"workspaceId":scope,"databaseId":db,"rowId":id});
      let targets=vec![target(workspace,database,closed),target(workspace,database,live),target(workspace,database,trash),
        target(workspace,other,root_trash),target(workspace,database,live),target(foreign_workspace,foreign,private),
        target(workspace,foreign,private),target(workspace,other,live),target(workspace,generic,record),
        json!({"workspaceId":"invalid-scope","databaseId":database,"rowId":live}),
        json!({"workspaceId":workspace,"databaseId":"invalid-db","rowId":"invalid-row"}),
        target(workspace,database,Uuid::new_v4()),target(workspace,broken,broken_row)];
      let response=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"targets":targets}})).await;
      let results=gql_data(&response,&["workspace","databaseTaskReferences"]).as_array().unwrap();
      assert_eq!(results.len(),targets.len());
      for (index,(result,input)) in results.iter().zip(&targets).enumerate() {
        for key in ["workspaceId","rowId"] {assert_eq!(result[key],input[key],"preserve input position and target identity");}
        assert_eq!(result["databaseId"],if index==7 {json!(database)} else {input["databaseId"].clone()},"authorized same-workspace Task readback uses its canonical owner");
      }
      assert_eq!(results[7],results[1],"a stale same-workspace container hint resolves the existing Task");
      assert_eq!(results[0]["state"],"Available");assert_eq!(results[0]["task"]["status"]["group"],"Complete");
      assert_eq!(results[1]["task"]["title"],"Live referenced Task");assert_eq!(results[1],results[4]);
      assert_eq!(results[1]["task"]["assignees"].as_array().unwrap().len(),1);
      assert_eq!(results[1]["task"]["assignees"][0]["id"],reader.to_string());
      assert_eq!(results[1]["task"]["due"]["timeZone"],"UTC");
      for result in &results[2..4] {assert_eq!(result["state"],"Trashed");assert_eq!(result["task"]["canEdit"],false);}
      for (index,result) in results.iter().enumerate().skip(5).filter(|(index,_)|*index!=7) {let _=index;assert_eq!(result["state"],"Unavailable");assert!(result["task"].is_null());}
      let healthy=helpers::gql(&app,reader_session,json!({"query":query,"variables":{"w":workspace,"targets":[target(workspace,database,live)]}})).await;
      let healthy=&gql_data(&healthy,&["workspace","databaseTaskReferences"])[0];
      assert_eq!(healthy["state"],"Available","unrequested corrupt Project must not affect explicit reads");
      assert_eq!(healthy["task"]["canEdit"],false);
      let at_limit=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"targets":vec![target(workspace,database,live);500]}})).await;
      assert_eq!(gql_data(&at_limit,&["workspace","databaseTaskReferences"]).as_array().unwrap().len(),500);
      let too_many=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"targets":vec![target(workspace,database,live);501]}})).await;
      assert_eq!(gql_errors(&too_many)[0]["extensions"]["code"],"MIX_DATABASE_QUERY_INVALID");
      let empty=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"targets":[]}})).await;
      assert_eq!(gql_data(&empty,&["workspace","databaseTaskReferences"]),&json!([]));
      let direct=repo.list_workspace_task_references(myoxus_domain::database::DatabaseTaskReferencesRead {
        workspace_id:workspace,targets:vec![(database,live);500],
      }).await.unwrap();
      assert_eq!(direct.len(),1,"native pair projection never materializes duplicate/all-project Rows");
      assert!(repo.list_workspace_task_references(myoxus_domain::database::DatabaseTaskReferencesRead {workspace_id:workspace,targets:vec![(database,live);501]}).await.is_err());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=to_jsonb('unknown-reference-status'::text) WHERE row_id=$1 AND field_id=$2")
        .bind(closed).bind(status)).await.unwrap();
      let malformed=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"targets":[target(workspace,database,live),target(workspace,database,closed)]}})).await;
      let malformed=gql_data(&malformed,&["workspace","databaseTaskReferences"]);
      assert_eq!(malformed[0]["state"],"Available");assert_eq!(malformed[1]["state"],"Unavailable");assert!(malformed[1]["task"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET status='Pending' WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace).bind(reader)).await.unwrap();
      let revoked=helpers::gql(&app,reader_session,json!({"query":query,"variables":{"w":workspace,"targets":[target(workspace,database,live)]}})).await;
      assert!(!gql_errors(&revoked).is_empty());assert!(revoked["data"]["workspace"].is_null());
      assert!(!revoked.to_string().contains("Live referenced Task"));
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner, reader, foreign_owner], body).await;
  });
}

#[test]
fn captured_task_source_lifecycle_remains_independent_and_workspace_scoped() {
  helpers::block_on_large_stack("capture-independent-source-lifecycle", || async {
    let (app, pool, auth) = helpers::setup_app().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "capture-source-lifecycle-owner").await;
    let body=AssertUnwindSafe(async {
      let workspace=helpers::create_workspace(&pool,owner).await;
      let target_workspace=helpers::create_workspace(&pool,owner).await;
      let source=helpers::create_doc(&pool,workspace,owner).await;
      let created=helpers::gql(&app,session,json!({
        "query":"mutation($input:CreateProjectInput!){createProject(input:$input){database{id}}}",
        "variables":{"input":{"workspaceId":workspace,"title":"Independent capture lifecycle","structurePreset":"TasksOnly"}}
      })).await;
      let database:Uuid=gql_data(&created,&["createProject","database","id"]).as_str().unwrap().parse().unwrap();
      let captured=helpers::gql(&app,session,json!({
        "query":"mutation($input:CreateDatabaseTaskFromSourceInput!){createDatabaseTaskFromSource(input:$input){rowId source{documentId state}}}",
        "variables":{"input":{"workspaceId":workspace,"databaseId":database,"requestId":Uuid::new_v4(),
          "sourceDocumentId":source,"sourceExternalId":source,"blockId":"retained-block","selectionAnchor":"retained-anchor","title":"Independent Task"}}
      })).await;
      let row:Uuid=gql_data(&captured,&["createDatabaseTaskFromSource","rowId"]).as_str().unwrap().parse().unwrap();
      let services=DatabaseServices::new(Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog())),DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(auth.clone())),DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),myoxus_application::database::DatabaseServiceDependencies::disabled());
      let exported=services.import_export.export_json(owner,database).await.unwrap();
      let snapshot:Value=serde_json::from_str(&exported.content).unwrap();
      assert_eq!(snapshot["schemaVersion"],4);
      assert_eq!(snapshot["database"]["rows"][0]["rowKind"],"task");
      assert_eq!(snapshot["database"]["rows"][0]["source"]["documentId"],source.to_string());
      assert_eq!(snapshot["database"]["rows"][0]["source"]["blockId"],"retained-block");
      assert!(!exported.content.contains("requestId"));assert!(!exported.content.contains("fingerprint"));
      let receipts_before:i64=sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$1").bind(owner).fetch_one(&pool).await.unwrap();
      for scope in [workspace,target_workspace] {
        let imported=services.import_export.import_json_with_options(owner,scope,exported.content.as_bytes(),Default::default(),None).await.unwrap();
        let imported_row:Uuid=sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1").bind(imported.database.database.id).fetch_one(&pool).await.unwrap();
        let reference=services.views.list_workspace_task_references(owner,scope,vec![myoxus_domain::database::DatabaseTaskReferenceTarget {
          workspace_id:scope.to_string(),database_id:imported.database.database.id.to_string(),row_id:imported_row.to_string(),
        }]).await.unwrap();
        assert_eq!(reference[0].state,myoxus_domain::database::DatabaseTaskReferenceState::Available,"Task semantics survive JSON roundtrip");
        assert_eq!(reference[0].task.as_ref().unwrap().title,"Independent Task");
        let (origin,projection)=services.editing.task_source(owner,scope,imported_row).await.unwrap().unwrap();
        assert_eq!(origin.document_id,source);assert_eq!(origin.source_workspace_id,workspace);
        assert_eq!(projection.is_some(),scope==workspace,"ordinary cross-workspace import cannot rebind source");
        let indexed=helpers::gql(&app,session,json!({
          "query":"query($w:String!){workspace(id:$w){documentGraph(input:{direction:Both,first:20}){databaseReferences{rowId referenceKind targetDocId targetWorkspaceId}}}}",
          "variables":{"w":scope},
        })).await;
        let refs=gql_data(&indexed,&["workspace","documentGraph","databaseReferences"]).as_array().unwrap();
        let refs=refs.iter().filter(|reference|reference["rowId"]==imported_row.to_string()&&reference["referenceKind"]=="TaskSource").collect::<Vec<_>>();
        assert_eq!(refs.len(),1,"import publishes its source into the native graph without an index job");
        assert_eq!(refs[0]["targetWorkspaceId"],workspace.to_string());
        if scope==workspace {
          assert_eq!(refs[0]["targetDocId"],source.to_string());
          let backlinks=helpers::gql(&app,session,json!({
            "query":"query($w:String!,$source:ID!){workspace(id:$w){documentLinks(input:{docId:$source,direction:Incoming,first:20}){databaseReferences{rowId referenceKind}}}}",
            "variables":{"w":scope,"source":source},
          })).await;
          let backlinks=gql_data(&backlinks,&["workspace","documentLinks","databaseReferences"]).as_array().unwrap();
          assert_eq!(backlinks.iter().filter(|reference|reference["rowId"]==imported_row.to_string()&&reference["referenceKind"]=="TaskSource").count(),1,"source backlinks immediately include the imported Task");
        } else {
          assert!(refs[0]["targetDocId"].is_null(),"retained foreign origin remains neutral in the native graph");
        }

      }
      let receipts_after:i64=sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$1").bind(owner).fetch_one(&pool).await.unwrap();
      assert_eq!(receipts_after,receipts_before,"import never copies or replays actor admission receipts");
      let mut legacy=snapshot.clone();legacy["schemaVersion"]=json!(3);
      let legacy_row=legacy["database"]["rows"][0].as_object_mut().unwrap();legacy_row.remove("rowKind");legacy_row.remove("source");
      let legacy_import=services.import_export.import_json_with_options(owner,workspace,&serde_json::to_vec(&legacy).unwrap(),Default::default(),None).await.unwrap();
      let legacy_kind:String=sqlx::query_scalar("SELECT row_kind FROM workspace_database_rows WHERE database_id=$1").bind(legacy_import.database.database.id).fetch_one(&pool).await.unwrap();
      assert_eq!(legacy_kind,"record","old snapshot default remains unchanged");
      let mut invalid=snapshot.clone();invalid["database"]["rows"][0]["rowKind"]=json!("record");
      assert!(services.import_export.import_json_with_options(owner,workspace,&serde_json::to_vec(&invalid).unwrap(),Default::default(),None).await.is_err(),"source association cannot turn a Record into a Task");
      let generic=services.definition.create_database(owner,workspace,"Generic merge target".into(),None,myoxus_application::database::InitialDatabaseViewKind::Table).await.unwrap();
      let before:i64=sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1").bind(generic.database.id).fetch_one(&pool).await.unwrap();
      let merge=myoxus_domain::database::DatabaseJsonImportOptions {mode:myoxus_domain::database::DatabaseJsonImportMode::Merge,target_workspace_id:Some(workspace),target_database_id:Some(generic.database.id),..Default::default()};
      assert!(services.import_export.import_json_with_options(owner,workspace,exported.content.as_bytes(),merge,None).await.is_err(),"Project Task cannot enter Generic through Merge");
      let after:i64=sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1").bind(generic.database.id).fetch_one(&pool).await.unwrap();assert_eq!(before,after);
      let mut invalid_profile=snapshot.clone();invalid_profile["database"]["profileKind"]=json!("generic");invalid_profile["database"]["fieldRoles"]=json!([]);invalid_profile["database"]["viewRoles"]=json!([]);
      assert!(services.import_export.import_json_with_options(owner,workspace,&serde_json::to_vec(&invalid_profile).unwrap(),Default::default(),None).await.is_err(),"Generic snapshot cannot carry native Task kind");
      let source_before_preset=serde_json::to_value(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).get_task_source(row).await.unwrap()).unwrap();
      for kind in ["phase","milestone"] {
        let mut incompatible=snapshot.clone();incompatible["database"]["rows"][0]["rowKind"]=json!(kind);
        incompatible["database"]["rows"][0].as_object_mut().unwrap().remove("source");
        let bytes=serde_json::to_vec(&incompatible).unwrap();
        let preview=services.import_export.preview_json_import(owner,workspace,&bytes).await.unwrap();
        assert!(preview.errors.iter().any(|error|error.path.as_deref()==Some("$.database.rows[0].rowKind")),"TasksOnly must reject {kind} at shared preview boundary");
        for mode in [myoxus_domain::database::DatabaseJsonImportMode::Create,myoxus_domain::database::DatabaseJsonImportMode::Replace] {
          let replacing=mode==myoxus_domain::database::DatabaseJsonImportMode::Replace;
          let options=myoxus_domain::database::DatabaseJsonImportOptions {mode,target_workspace_id:replacing.then_some(workspace),target_database_id:replacing.then_some(database),confirm_destructive:replacing,..Default::default()};
          assert!(services.import_export.import_json_with_options(owner,workspace,&bytes,options,None).await.is_err(),"TasksOnly {mode:?} must reject {kind}");
        }
      }
      let phased=services.definition.create_project(owner,myoxus_application::database::CreateDatabaseProject {
        workspace_id:workspace,title:"Phases source for preset admission".into(),description:None,
        priority_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        complexity_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        structure_preset:myoxus_domain::database::DatabaseProjectStructurePreset::Phases,default_currency:"EUR".into(),
      }).await.unwrap();
      let phased_export=services.import_export.export_json(owner,phased.database.id).await.unwrap();
      let mut valid_phase:Value=serde_json::from_str(&phased_export.content).unwrap();
      valid_phase["database"]["rows"]=json!([{"id":"source-phase","title":"Allowed source phase","rowKind":"phase","position":0,"cells":[],"projections":[]}]);
      let phase_bytes=serde_json::to_vec(&valid_phase).unwrap();
      assert!(services.import_export.preview_json_import(owner,workspace,&phase_bytes).await.unwrap().errors.is_empty(),"source Phases preset genuinely admits Phase");
      let phase_merge=myoxus_domain::database::DatabaseJsonImportOptions {mode:myoxus_domain::database::DatabaseJsonImportMode::Merge,target_workspace_id:Some(workspace),target_database_id:Some(database),..Default::default()};
      let rejected=services.import_export.import_json_with_options(owner,workspace,&phase_bytes,phase_merge,None).await.unwrap_err();
      assert_eq!(rejected.message,"managed content import source/target descriptor mismatch","Merge must reject a descriptor from a different structure");
      let preserved:(String,String)=sqlx::query_as("SELECT row_kind,title FROM workspace_database_rows WHERE id=$1 AND database_id=$2").bind(row).bind(database).fetch_one(&pool).await.unwrap();
      assert_eq!(preserved,("task".into(),"Independent Task".into()));
      let preserved_count:i64=sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1").bind(database).fetch_one(&pool).await.unwrap();assert_eq!(preserved_count,1);
      assert_eq!(serde_json::to_value(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).get_task_source(row).await.unwrap()).unwrap(),source_before_preset,"preset rejection preserves existing captured Task/source");
      let overwrite=myoxus_domain::database::DatabaseJsonImportOptions {mode:myoxus_domain::database::DatabaseJsonImportMode::Merge,
        conflict_strategy:myoxus_domain::database::DatabaseJsonConflictStrategy::Overwrite,target_workspace_id:Some(workspace),target_database_id:Some(database),field_mapping:Default::default(),..Default::default()};
      let original_source=serde_json::to_value(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).get_task_source(row).await.unwrap()).unwrap();
      let original_receipt:Value=sqlx::query_scalar("SELECT source_json FROM database_task_capture_receipts WHERE row_id=$1").bind(row).fetch_one(&pool).await.unwrap();
      let mut redacted_same=snapshot.clone();
      for key in ["externalId","blockId","selectionAnchor"] {redacted_same["database"]["rows"][0]["source"].as_object_mut().unwrap().remove(key);}
      let same=services.import_export.import_json_with_options(owner,workspace,&serde_json::to_vec(&redacted_same).unwrap(),overwrite.clone(),None).await.unwrap();
      assert_eq!(same.updated_row_count,1,"UniqueId must exercise actual overwrite, not append");
      assert_eq!(serde_json::to_value(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).get_task_source(row).await.unwrap()).unwrap(),original_source,"redacted equal origin preserves existing navigation and anchors");
      let other_source=helpers::create_doc(&pool,workspace,owner).await;
      let mut retarget=snapshot.clone();retarget["database"]["rows"][0]["title"]=json!("Retarget attempt must rollback");
      retarget["database"]["rows"][0]["source"]["documentId"]=json!(other_source);retarget["database"]["rows"][0]["source"]["externalId"]=json!(other_source.to_string());
      assert!(services.import_export.import_json_with_options(owner,workspace,&serde_json::to_vec(&retarget).unwrap(),overwrite,None).await.is_err(),"Merge cannot edit an immutable captured origin");
      assert_eq!(serde_json::to_value(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).get_task_source(row).await.unwrap()).unwrap(),original_source);
      let retained_receipt:Value=sqlx::query_scalar("SELECT source_json FROM database_task_capture_receipts WHERE row_id=$1").bind(row).fetch_one(&pool).await.unwrap();assert_eq!(retained_receipt,original_receipt);
      let title:String=sqlx::query_scalar("SELECT title FROM workspace_database_rows WHERE id=$1").bind(row).fetch_one(&pool).await.unwrap();assert_eq!(title,"Independent Task","late source conflict rolls back Row overwrite");
      let query="query($w:String!,$d:ID!,$r:ID!){workspace(id:$w){databaseRow(databaseId:$d,rowId:$r,includeTrashed:true){row{id title deletedAt source{sourceWorkspaceId documentId externalId title blockId selectionAnchor state}}}}}";
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET deleted_at=now() WHERE id=$1").bind(row)).await.unwrap();
      let task_trash=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"d":database,"r":row}})).await;
      let task_trash=gql_data(&task_trash,&["workspace","databaseRow","row"]);
      assert!(!task_trash["deletedAt"].is_null());assert_eq!(task_trash["source"]["state"],"Available");
      let source_deleted:bool=sqlx::query_scalar("SELECT deleted_at IS NOT NULL FROM docs WHERE id=$1").bind(source).fetch_one(&pool).await.unwrap();
      assert!(!source_deleted,"Task Trash must not trash its source");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET deleted_at=NULL WHERE id=$1").bind(row)).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET deleted_at=now() WHERE id=$1").bind(source)).await.unwrap();
      let redacted=services.import_export.export_json(owner,database).await.unwrap();
      let redacted:Value=serde_json::from_str(&redacted.content).unwrap();let redacted=&redacted["database"]["rows"][0]["source"];
      assert_eq!(redacted["documentId"],source.to_string());
      for key in ["externalId","blockId","selectionAnchor"] {assert!(redacted.get(key).is_none(),"unavailable export hides {key}");}
      let source_trash=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"d":database,"r":row}})).await;
      let source_trash=gql_data(&source_trash,&["workspace","databaseRow","row"]);
      assert_eq!(source_trash["title"],"Independent Task");assert!(source_trash["deletedAt"].is_null());
      assert_eq!(source_trash["source"]["state"],"Unavailable");
      for key in ["externalId","title","blockId","selectionAnchor"] {assert!(source_trash["source"][key].is_null(),"source Trash hides {key}");}
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET deleted_at=NULL WHERE id=$1").bind(source)).await.unwrap();
      // Move only the owning Project. Both workspace memberships are Owner:
      // an Available origin here would be a server scope error, not denied ACL.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1").bind(database).bind(target_workspace)).await.unwrap();
      // No index refresh has occurred: neither old-workspace graph nor source
      // backlinks may expose the moved Task's current title from stale scope.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET title='Private moved Task title' WHERE id=$1").bind(row)).await.unwrap();
      let stale=helpers::gql(&app,session,json!({
        "query":"query($w:String!,$source:ID!){workspace(id:$w){documentGraph(input:{direction:Both,first:20}){databaseReferences{rowId rowTitle}} documentLinks(input:{docId:$source,direction:Incoming,first:20}){databaseReferences{rowId rowTitle}}}}",
        "variables":{"w":workspace,"source":source},
      })).await;
      for key in ["documentGraph","documentLinks"] {
        let references=gql_data(&stale,&["workspace",key,"databaseReferences"]).as_array().unwrap();
        assert!(!references.iter().any(|r|r["rowId"]==row.to_string()),"old workspace {key} must not trust stale TaskSource scope");
      }
      assert!(!stale.to_string().contains("Private moved Task title"));
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET title='Independent Task' WHERE id=$1").bind(row)).await.unwrap();
      let moved=helpers::gql(&app,session,json!({"query":query,"variables":{"w":target_workspace,"d":database,"r":row}})).await;
      let moved=gql_data(&moved,&["workspace","databaseRow","row"]);
      assert_eq!(moved["title"],"Independent Task");
      let retained=&moved["source"];
      assert_eq!(retained["sourceWorkspaceId"],workspace.to_string());assert_eq!(retained["documentId"],source.to_string());
      assert_eq!(retained["state"],"Unavailable");
      for key in ["externalId","title","blockId","selectionAnchor"] {assert!(retained[key].is_null(),"foreign retained origin hides {key}");}
      PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).refresh_document_references_for_row(row).await.unwrap();
      let graph=helpers::gql(&app,session,json!({
        "query":"query($w:String!){workspace(id:$w){documentGraph(input:{direction:Both,first:20}){databaseReferences{rowId referenceKind targetDocId targetWorkspaceId}}}}",
        "variables":{"w":target_workspace},
      })).await;
      let graph=gql_data(&graph,&["workspace","documentGraph","databaseReferences"]).as_array().unwrap();
      let graph_source=graph.iter().find(|reference|reference["rowId"]==row.to_string()&&reference["referenceKind"]=="TaskSource").expect("moved Task retains typed source association");
      assert!(graph_source["targetDocId"].is_null(),"native graph must also reject a foreign source after Task-only move");
      assert_eq!(graph_source["targetWorkspaceId"],workspace.to_string());
      let source_scope:Uuid=sqlx::query_scalar("SELECT workspace_id FROM docs WHERE id=$1").bind(source).fetch_one(&pool).await.unwrap();
      assert_eq!(source_scope,workspace,"Task move never moves its source");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1").bind(database).bind(workspace)).await.unwrap();
      let returned=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"d":database,"r":row}})).await;
      let returned=gql_data(&returned,&["workspace","databaseRow","row","source"]);
      assert_eq!(returned["state"],"Available");assert_eq!(returned["blockId"],"retained-block");
      // Move only the source; the unchanged Task retains an unavailable origin.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET workspace_id=$2 WHERE id=$1").bind(source).bind(target_workspace)).await.unwrap();
      let source_moved=helpers::gql(&app,session,json!({"query":query,"variables":{"w":workspace,"d":database,"r":row}})).await;
      let source_moved=gql_data(&source_moved,&["workspace","databaseRow","row","source"]);
      assert_eq!(source_moved["state"],"Unavailable");assert!(source_moved["externalId"].is_null());assert!(source_moved["title"].is_null());
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE docs SET workspace_id=$2 WHERE id=$1").bind(source).bind(workspace)).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_rows WHERE id=$1").bind(row)).await.unwrap();
      let source_survives:bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id=$1 AND workspace_id=$2 AND deleted_at IS NULL)")
        .bind(source).bind(workspace).fetch_one(&pool).await.unwrap();
      assert!(source_survives,"Task purge must not delete its source");
    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner], body).await;
  });
}

#[test]
fn task_parent_native_writes_validate_graph_atomically_and_preserve_legacy_repairs() {
  helpers::block_on_large_stack("task-parent-native-contract", || async {
    use myoxus_domain::database::{DatabaseEditPrecondition, DatabaseStatusGroup};
    use myoxus_domain::repositories::RepositoryError;
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth_store, "task-parent-owner").await;
    let writer_a = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let writer_b = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    let body=AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth_store.clone();
      let services = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled(),
      );
      let project = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Parent Project".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let database = project.database.id;
      let parent = project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id;
      let status = project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.status")
        .unwrap()
        .field_id;
      let complete = match &project.fields.iter().find(|field| field.id == status).unwrap().config {
        DatabaseFieldConfig::Status(config) => config
          .options
          .iter()
          .find(|option| option.group == DatabaseStatusGroup::Complete)
          .unwrap()
          .id
          .clone(),
        _ => panic!("Status"),
      };
      let a = services
        .editing
        .create_row(owner, database, Some("Parent A".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let b = services
        .editing
        .create_row(owner, database, Some("Parent B".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let c = services
        .editing
        .create_row(owner, database, Some("Legacy repair".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let wrong = services
        .editing
        .create_row(owner, database, Some("Legacy Phase".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET row_kind='phase' WHERE id=$1")
        .bind(wrong)
        )
        .await
        .unwrap();
      let phase_capability = repo.task_parent(database, wrong).await.unwrap();
      assert!(!phase_capability.available);
      assert!(phase_capability.parent_row_ids.is_empty());
      assert!(
        phase_capability
          .diagnostics
          .contains(&myoxus_domain::database::DatabaseTaskRelationReason::WrongRowKind)
      );
      let foreign_workspace = helpers::create_workspace(&pool, owner).await;
      let foreign = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: foreign_workspace,
            title: "Private other Project".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let foreign_row = services
        .editing
        .create_row(owner, foreign.database.id, Some("Private target title".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let update = "mutation($input:UpdateDatabaseCellValueInput!){updateDatabaseCellValue(input:$input){editRevision}}";
      for (targets, reason) in [
        (vec![a], "SelfParent"),
        (vec![wrong], "WrongRowKind"),
        (vec![foreign_row], "ForeignDatabase"),
        (vec![b, c], "MultipleParents"),
      ] {
        let before = serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap();
        let rejected=helpers::gql(&app,session,json!({"query":update,"variables":{"input":{"databaseId":database,"rowId":a,"fieldId":parent,"value":{"relation":targets},"force":true}}})).await;
        assert_eq!(
          gql_errors(&rejected)[0]["extensions"]["code"],
          "MIX_DATABASE_TASK_RELATION_INVALID",
          "{rejected}"
        );
        assert_eq!(gql_errors(&rejected)[0]["extensions"]["reason"], reason, "{rejected}");
        assert!(!rejected.to_string().contains("Private target title"));
        assert_eq!(serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap(), before);
        let raw = repo
          .update_cell_value(
            a,
            parent,
            DatabaseCellValueData::Relation(targets),
            owner,
            DatabaseEditPrecondition::new(None, true),
            None,
          )
          .await
          .unwrap_err();
        assert!(
          matches!(raw,RepositoryError::Validation(ref message) if myoxus_domain::database::DatabaseTaskRelationReason::from_validation_message(message).is_some_and(|actual|actual.as_str()==reason)),
          "{raw:?}"
        );
        assert_eq!(
          serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap(),
          before,
          "native repository admission also has zero effects"
        );
      }
      services
        .editing
        .update_cell_value(
          owner,
          database,
          a,
          status,
          DatabaseCellValueData::Status(complete.clone()),
        )
        .await
        .unwrap();
      // A new child is an ordinary Task and its initial parent Cell is atomic.
      let child = services
        .editing
        .create_row(
          owner,
          database,
          Some("Initial child".into()),
          vec![(parent, DatabaseCellValueData::Relation(vec![a]))],
        )
        .await
        .unwrap();
      assert_eq!(
        repo.task_parent(database, child.row.id).await.unwrap().parent_row_ids,
        vec![a]
      );
      let read=helpers::gql(&app,session,json!({"query":"query($w:String!,$d:ID!,$r:ID!){workspace(id:$w){databaseRow(databaseId:$d,rowId:$r){row{taskParent{available fieldId parentRowIds diagnostics}}}}}","variables":{"w":workspace,"d":database,"r":child.row.id}})).await;
      let projection = gql_data(&read, &["workspace", "databaseRow", "row", "taskParent"]);
      assert_eq!(projection["available"], true);
      assert_eq!(projection["parentRowIds"], json!([a]));
      assert_eq!(projection["diagnostics"], json!([]));
      let stale=helpers::gql(&app,session,json!({"query":update,"variables":{"input":{"databaseId":database,"rowId":child.row.id,"fieldId":parent,"value":{"relation":[a]},"expectedEditRevision":0}}})).await;
      assert_eq!(
        gql_errors(&stale)[0]["extensions"]["code"],
        "MIX_DATABASE_CELL_CONFLICT",
        "revision conflict is not reclassified as a graph error"
      );
      repo
        .update_cell_value(
          a,
          parent,
          DatabaseCellValueData::Relation(vec![b]),
          owner,
          Default::default(),
          None,
        )
        .await
        .unwrap();
      let not_started = match &project.fields.iter().find(|field| field.id == status).unwrap().config {
        DatabaseFieldConfig::Status(config) => config
          .options
          .iter()
          .find(|option| option.group == DatabaseStatusGroup::NotStarted)
          .unwrap()
          .id
          .clone(),
        _ => panic!("Status"),
      };
      services
        .editing
        .update_cell_value(owner, database, a, status, DatabaseCellValueData::Status(not_started))
        .await
        .unwrap();
      let before_a = serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap();
      let before_b = serde_json::to_value(repo.get_row(b).await.unwrap()).unwrap();
      let bulk=helpers::gql(&app,session,json!({
                        "query":"mutation($input:BulkApplyDatabaseCellPatchesInput!){bulkApplyDatabaseCellPatches(input:$input){transactionCommitted}}",
                        "variables":{"input":{"databaseId":database,"force":true,"patches":[
                          {"rowId":a,"cells":[{"fieldId":status,"value":{"status":complete}}]},
                          {"rowId":b,"cells":[{"fieldId":parent,"value":{"relation":[a]}}]}
                        ]}}
                      })).await;
      assert_eq!(
        gql_errors(&bulk)[0]["extensions"]["code"],
        "MIX_DATABASE_TASK_RELATION_INVALID",
        "{bulk}"
      );
      assert_eq!(gql_errors(&bulk)[0]["extensions"]["reason"], "Cycle");
      assert_eq!(
        serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap(),
        before_a,
        "derived completion/status/revisions roll back together"
      );
      assert_eq!(serde_json::to_value(repo.get_row(b).await.unwrap()).unwrap(), before_b);
      repo
        .clear_cell_value(a, parent, owner, Default::default())
        .await
        .unwrap();

      // Both real writers reach the common Database fence before either
      // can read or mutate the locked Parent graph. The second waiter may
      // block on the first waiter's tuple lock, not directly on the barrier's
      // transaction: prove the actual wait chain, restricted to these writers.
      const DATABASE_FENCE_WAITERS: &str = r#"
        WITH RECURSIVE waits(writer, blocker) AS (
          SELECT activity.pid, blockers.pid
          FROM pg_stat_activity activity
          CROSS JOIN LATERAL unnest(pg_blocking_pids(activity.pid)) blockers(pid)
          WHERE activity.pid=ANY($1)
            AND activity.wait_event_type='Lock'
            AND activity.query LIKE '%SELECT id FROM workspace_databases%'
            AND activity.query LIKE '%FOR NO KEY UPDATE%'
          UNION
          SELECT waits.writer, blockers.pid
          FROM waits
          CROSS JOIN LATERAL unnest(pg_blocking_pids(waits.blocker)) blockers(pid)
          WHERE waits.blocker=ANY($1)
        )
        SELECT count(DISTINCT writer) FROM waits WHERE blocker=$2
      "#;
      let pid_a: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_a)
        .await
        .unwrap();
      let pid_b: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_b)
        .await
        .unwrap();
      let mut barrier = pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_databases WHERE id=$1 FOR NO KEY UPDATE")
        .bind(database)
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      for (writer, row, target) in [(writer_a.clone(), a, b), (writer_b.clone(), b, a)] {
        jobs.spawn(async move {
          PgDatabaseRepository::new(writer, crate::helpers::database_starter_catalog())
            .update_cell_value(
              row,
              parent,
              DatabaseCellValueData::Relation(vec![target]),
              owner,
              DatabaseEditPrecondition::new(Some(0), true),
              None,
            )
            .await
            .map(|_| ())
        });
      }
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
          let blocked: i64 = sqlx::query_scalar(DATABASE_FENCE_WAITERS)
            .bind(vec![pid_a, pid_b])
            .bind(barrier_pid)
            .fetch_one(&pool)
            .await
            .unwrap();
          if blocked == 2 {
            break;
          }
          tokio::task::yield_now().await;
        }
      })
      .await
      .expect("both native writers reached Database admission fence");
      barrier.commit().await.unwrap();
      let outcomes = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut outcomes = Vec::new();
        while let Some(result) = jobs.join_next().await {
          outcomes.push(result.unwrap());
        }
        outcomes
      })
      .await
      .expect("inverse parent writes terminate without deadlock");
      assert_eq!(
        outcomes.iter().filter(|result| result.is_ok()).count(),
        1,
        "{outcomes:?}"
      );
      assert!(outcomes.iter().any(|result|matches!(result,Err(RepositoryError::Validation(message)) if message=="database task relation invalid: Cycle")),"{outcomes:?}");

      // A nonreciprocal writer holds B and waits in the real FK insert on C.
      // The Parent writer then holds the graph prefix A and waits on B. Once C
      // is released, FK KEY SHARE on A must pass the graph's NO KEY UPDATE.
      let ordered:Vec<Uuid>=sqlx::query_scalar(
                "SELECT id FROM workspace_database_rows WHERE database_id=$1 AND row_kind='task' AND deleted_at IS NULL ORDER BY id",
              ).bind(database).fetch_all(&pool).await.unwrap();
      let (graph_a, ordinary_b, fk_c) = (ordered[0], ordered[1], ordered[2]);
      let ordinary=project.field_roles.iter().find(|role|role.role_key=="task.dependencies").expect("installed nonreciprocal Relation").field_id;
      let mut fk_barrier = pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_database_rows WHERE id=$1 FOR UPDATE")
        .bind(fk_c)
        .fetch_one(&mut *fk_barrier)
        .await
        .unwrap();
      let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *fk_barrier)
        .await
        .unwrap();
      let ordinary_writer = writer_a.clone();
      jobs.spawn(async move {
        PgDatabaseRepository::new(ordinary_writer, crate::helpers::database_starter_catalog())
          .update_cell_value(
            ordinary_b,
            ordinary,
            DatabaseCellValueData::Relation(vec![fk_c, graph_a]),
            owner,
            Default::default(),
            None,
          )
          .await
          .map(|_| ())
      });
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
          let waiting: bool = sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
            .bind(pid_a)
            .bind(barrier_pid)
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
      .expect("ordinary native writer owns B and waits on its first FK target C");
      let parent_writer = writer_b.clone();
      jobs.spawn(async move {
        PgDatabaseRepository::new(parent_writer, crate::helpers::database_starter_catalog())
          .clear_cell_value(graph_a, parent, owner, Default::default())
          .await
          .map(|_| ())
      });
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        loop {
          let waiting: bool = sqlx::query_scalar("SELECT $2=ANY(pg_blocking_pids($1))")
            .bind(pid_b)
            .bind(pid_a)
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
      .expect("Parent writer owns the graph prefix and waits on ordinary source B");
      fk_barrier.commit().await.unwrap();
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
        while let Some(result) = jobs.join_next().await {
          result.unwrap().unwrap();
        }
      })
      .await
      .expect("ordinary FK writer and Parent graph writer finish without deadlock");
      let ordinary_result = repo.get_row(ordinary_b).await.unwrap().unwrap();
      assert_eq!(
        ordinary_result
          .cells
          .iter()
          .find(|cell| cell.field_id == ordinary)
          .unwrap()
          .value,
        DatabaseCellValueData::Relation(vec![fk_c, graph_a])
      );
      let indexed:Vec<Uuid>=sqlx::query_scalar("SELECT target_row_id FROM workspace_database_relation_edges WHERE source_row_id=$1 AND source_field_id=$2 ORDER BY position")
                .bind(ordinary_b).bind(ordinary).fetch_all(&pool).await.unwrap();
      assert_eq!(
        indexed,
        vec![fk_c, graph_a],
        "both actual FK-backed ordinary Relation targets persist"
      );
      assert!(
        repo
          .task_parent(database, graph_a)
          .await
          .unwrap()
          .parent_row_ids
          .is_empty()
      );

      // An indirect legacy removal must use the canonical parent Cell and
      // serialize with a direct parent edit, for both same- and cross-DB mirrors.
      {
        let source_database=services.definition.create_database(owner,workspace,"Generic reciprocal repair".into(),None,myoxus_application::database::InitialDatabaseViewKind::Table).await.unwrap().database.id;
        let source_row = services
          .editing
          .create_row(owner, source_database, Some("Legacy mirror source".into()), vec![])
          .await
          .unwrap()
          .row
          .id;
        let target = services
          .editing
          .create_row(owner, database, Some("Reciprocal repair target".into()), vec![])
          .await
          .unwrap()
          .row
          .id;
        let mut mirror = project.fields.iter().find(|field| field.id == parent).unwrap().clone();
        mirror.id = Uuid::new_v4();
        mirror.database_id = source_database;
        mirror.name = "Legacy inverse".into();
        mirror.position = 99;
        mirror.config = DatabaseFieldConfig::Relation(myoxus_domain::database::DatabaseRelationFieldConfig {
          target_database_id: database,
          allow_multiple: true,
          reciprocal_field_id: Some(parent),
          max_targets: None,
        });
        let mirror = repo.create_field(mirror, Default::default()).await.unwrap().id;
        // Seed an old mirrored association that new admission intentionally rejects.
        // The foreign retained ID has no valid FK edge and must survive removal.
        {
          for (row, field, scope, targets) in [
            (source_row, mirror, source_database, vec![target]),
            (target, parent, database, vec![source_row, foreign_row]),
          ] {
            execute_catalog_pinned_content_fixture(&pool, sqlx::query(
              r#"
                      INSERT INTO workspace_database_cell_values
                          (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                        VALUES($1,$2,$3,$4,$5,1,now())
                        ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json
                    "#,
            )
            .bind(row)
            .bind(field)
            .bind(scope)
            .bind(json!(targets))
            .bind(owner)
            )
            .await
            .unwrap();
          }
          execute_catalog_pinned_content_fixture(&pool, sqlx::query(r#"
                      INSERT INTO workspace_database_relation_edges
                          (source_database_id,source_row_id,source_field_id,target_database_id,target_row_id,position,created_at,updated_at)
                        VALUES($1,$2,$3,$4,$5,0,now(),now())
                        ON CONFLICT(source_row_id,source_field_id,target_row_id) DO NOTHING
                    "#)
                            .bind(source_database).bind(source_row).bind(mirror).bind(database).bind(target)).await.unwrap();
          assert_eq!(
            repo.task_parent(database, target).await.unwrap().parent_row_ids,
            vec![source_row, foreign_row]
          );
          repo
            .clear_cell_value(source_row, mirror, owner, Default::default())
            .await
            .unwrap();
          assert_eq!(
            repo.task_parent(database, target).await.unwrap().parent_row_ids,
            vec![foreign_row],
            "reciprocal removal preserves canonical IDs absent from the FK index"
          );
        }
        // Recreate the same legacy source edge for the observed concurrent race.
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(source_row)
          .bind(mirror)
          .bind(json!([target]))
          )
          .await
          .unwrap();
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(target)
          .bind(parent)
          .bind(json!([source_row, foreign_row]))
          )
          .await
          .unwrap();
        execute_catalog_pinned_content_fixture(&pool, sqlx::query(r#"
                      INSERT INTO workspace_database_relation_edges
                        (source_database_id,source_row_id,source_field_id,target_database_id,target_row_id,position,created_at,updated_at)
                      VALUES($1,$2,$3,$4,$5,0,now(),now())
                    "#)
                          .bind(source_database).bind(source_row).bind(mirror).bind(database).bind(target)).await.unwrap();
        let mut barrier = pool.begin().await.unwrap();
        sqlx::query("SELECT id FROM workspace_databases WHERE id=$1 FOR NO KEY UPDATE")
          .bind(database)
          .fetch_one(&mut *barrier)
          .await
          .unwrap();
        let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
          .fetch_one(&mut *barrier)
          .await
          .unwrap();
        let removal = writer_a.clone();
        jobs.spawn(async move {
          PgDatabaseRepository::new(removal, crate::helpers::database_starter_catalog())
            .clear_cell_value(source_row, mirror, owner, Default::default())
            .await
            .map(|_| ())
        });
        let direct = writer_b.clone();
        jobs.spawn(async move {
          PgDatabaseRepository::new(direct, crate::helpers::database_starter_catalog())
            .update_cell_value(
              target,
              parent,
              DatabaseCellValueData::Relation(vec![b]),
              owner,
              Default::default(),
              None,
            )
            .await
            .map(|_| ())
        });
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
          loop {
            let blocked: i64 = sqlx::query_scalar(DATABASE_FENCE_WAITERS)
              .bind(vec![pid_a, pid_b])
              .bind(barrier_pid)
              .fetch_one(&pool)
              .await
              .unwrap();
            if blocked == 2 {
              break;
            }
            tokio::task::yield_now().await;
          }
        })
        .await
        .expect("direct and reciprocal writers reach the shared DB fence");
        barrier.commit().await.unwrap();
        tokio::time::timeout(std::time::Duration::from_secs(5), async {
          while let Some(result) = jobs.join_next().await {
            result.unwrap().unwrap();
          }
        })
        .await
        .expect("reciprocal removal and direct parent edit serialize without deadlock");
        assert_eq!(
          repo.task_parent(database, target).await.unwrap().parent_row_ids,
          vec![b],
          "indirect removal never overwrites the concurrent parent choice"
        );
      }

      let trashed = services
        .editing
        .create_row(owner, database, Some("Readonly trash".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      repo.delete_row(trashed, Default::default()).await.unwrap();
      let before_live = serde_json::to_value(repo.get_row(c).await.unwrap()).unwrap();
      let before_trash = serde_json::to_value(repo.get_row(trashed).await.unwrap()).unwrap();
      let set_error = repo
        .bulk_set_cell_value(
          &[c, trashed],
          parent,
          DatabaseCellValueData::Relation(vec![a]),
          owner,
          &HashMap::new(),
          true,
          vec![],
          Default::default(),
        )
        .await
        .unwrap_err();
      let clear_error = repo
        .bulk_clear_cell_value(&[c, trashed], parent, owner, &HashMap::new(), true, Default::default())
        .await
        .unwrap_err();
      for error in [set_error, clear_error] {
        assert!(
          matches!(error, RepositoryError::NotFound("live database row")),
          "{error:?}"
        );
      }
      for error in [
        repo
          .update_cell_value(
            trashed,
            parent,
            DatabaseCellValueData::Relation(vec![a]),
            owner,
            Default::default(),
            None,
          )
          .await
          .unwrap_err(),
        repo
          .clear_cell_value(trashed, parent, owner, Default::default())
          .await
          .unwrap_err(),
      ] {
        assert!(matches!(error, RepositoryError::NotFound(_)), "{error:?}");
      }
      assert_eq!(
        serde_json::to_value(repo.get_row(c).await.unwrap()).unwrap(),
        before_live,
        "bulk parent set/clear involving Trash is atomic"
      );
      assert_eq!(
        serde_json::to_value(repo.get_row(trashed).await.unwrap()).unwrap(),
        before_trash
      );

      // Corrupt only the fixture's native Cell to model deployed invalid data.
      // Reads diagnose it; title/status edits and explicit edge removal still work.
      repo
        .update_cell_value(
          c,
          parent,
          DatabaseCellValueData::Relation(vec![a]),
          owner,
          Default::default(),
          None,
        )
        .await
        .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(c)
        .bind(parent)
        .bind(json!([c, foreign_row]))
        )
        .await
        .unwrap();
      let legacy = repo.task_parent(database, c).await.unwrap();
      assert!(legacy.available);
      assert_eq!(legacy.parent_row_ids, vec![c, foreign_row]);
      assert!(
        legacy
          .diagnostics
          .contains(&myoxus_domain::database::DatabaseTaskRelationReason::SelfParent)
      );
      let edited = repo
        .update_row_title(c, "Legacy title remains editable".into(), owner, Default::default())
        .await
        .unwrap();
      services
        .editing
        .update_cell_value(
          owner,
          database,
          c,
          status,
          DatabaseCellValueData::Status(complete.clone()),
        )
        .await
        .unwrap();
      assert_eq!(edited.row.title, "Legacy title remains editable");
      let protected_before=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET name=name || ' changed' WHERE id=$1").bind(parent)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1").bind(database)).await.is_err());
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),protected_before);
      let structured = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Shared role authority".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::PhasesAndMilestones,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let structure_db = structured.database.id;
      let task_phase = structured
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.phase")
        .unwrap()
        .field_id;
      let milestone_phase = structured
        .field_roles
        .iter()
        .find(|role| role.role_key == "milestone.phase")
        .unwrap()
        .field_id;
      let mut phases = Vec::new();
      for label in ["First phase", "Second phase"] {
        let id = Uuid::new_v4();
        repo
          .create_row(
            structure_db,
            id,
            DatabaseRowKind::Phase,
            label.into(),
            owner,
            vec![],
            Default::default(),
          )
          .await
          .unwrap();
        phases.push(id);
      }
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE database_field_roles SET field_id=$2 WHERE database_id=$1 AND role_key='task.parent'").bind(structure_db).bind(task_phase)).await.is_err());
      let task = services
        .editing
        .create_row(
          owner,
          structure_db,
          Some("Task phase owns its relation".into()),
          vec![(task_phase, DatabaseCellValueData::Relation(vec![phases[0]]))],
        )
        .await
        .unwrap()
        .row
        .id;
      assert!(services.views.task_parent(owner,structure_db,task).await.unwrap().available);
      services
        .editing
        .update_cell_value(
          owner,
          structure_db,
          task,
          task_phase,
          DatabaseCellValueData::Relation(vec![phases[1]]),
        )
        .await
        .unwrap();
      services
        .editing
        .bulk_apply_cell_patches(
          owner,
          structure_db,
          &[myoxus_domain::database::DatabaseBulkRowPatch {
            row_id: task,
            cells: vec![myoxus_domain::database::DatabaseBulkCellUpdate {
              field_id: task_phase,
              intent: myoxus_domain::database::DatabaseBulkCellIntent::Set(DatabaseCellValueData::Relation(vec![
                phases[0],
              ])),
            }],
          }],
        )
        .await
        .unwrap();
      assert_eq!(
        repo
          .get_row(task)
          .await
          .unwrap()
          .unwrap()
          .cells
          .iter()
          .find(|cell| cell.field_id == task_phase)
          .unwrap()
          .value,
        DatabaseCellValueData::Relation(vec![phases[0]])
      );

      // The source shares Phase across Task/Milestone. User-created parallel
      // fields cannot replace those stable structural bindings.
      assert_eq!(milestone_phase, task_phase);
      let mut parallel_phase=structured.fields.iter().find(|field|field.id==milestone_phase).unwrap().clone();
      parallel_phase.id=Uuid::new_v4();
      parallel_phase.name="Additional Phase relation".into();
      parallel_phase.position=structured.fields.iter().map(|field|field.position).max().unwrap()+1;
      assert!(repo.create_field(parallel_phase,Default::default()).await.is_err(),"managed Phase definitions cannot be copied into new mutable fields");
    }).catch_unwind().await;
    jobs.abort_all();
    while jobs.join_next().await.is_some() {}
    writer_a.close().await;
    writer_b.close().await;
    helpers::cleanup_users(&pool, &[owner]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}

#[test]
fn task_children_page_counts_and_native_creation_preserve_parent_state_and_acl() {
  helpers::block_on_large_stack("task-children-contract", || async {
    use myoxus_domain::database::{DatabaseStatusGroup, DatabaseTaskRelationReason};
    let (app, pool, auth) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "task-children-owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth, "task-children-reader").await;
    let (outsider, _) = helpers::seed_user(&pool, &auth, "task-children-private-assignee").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      helpers::add_workspace_member(&pool, workspace, reader).await;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace)
        .bind(reader)
        )
        .await
        .unwrap();
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth.clone();
      let services = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled(),
      );
      let project = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Canonical child Project".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let database = project.database.id;
      let role = |key: &str| {
        project
          .field_roles
          .iter()
          .find(|role| role.role_key == key)
          .unwrap()
          .field_id
      };
      let parent_field = role("task.parent");
      let status = role("task.status");
      let assignees = role("task.assignees");
      let due = role("task.dueDate");
      let progress = role("task.progress");
      let DatabaseFieldConfig::Status(status_config) = project
        .fields
        .iter()
        .find(|field| field.id == status)
        .unwrap()
        .config
        .clone()
      else {
        panic!("Status")
      };
      let complete = status_config
        .options
        .iter()
        .find(|option| option.group == DatabaseStatusGroup::Complete)
        .unwrap()
        .id
        .clone();
      let second_complete = complete.clone();
      let parent = services
        .editing
        .create_row(
          owner,
          database,
          Some("Parent manual state".into()),
          vec![
            (assignees, DatabaseCellValueData::Users(vec![owner])),
            (
              due,
              DatabaseCellValueData::DateTime(DatabaseDateTimeValue {
                start: Utc::now(),
                end: None,
                all_day: false,
                time_zone: "UTC".into(),
              }),
            ),
            (progress, DatabaseCellValueData::Percent(37.0)),
          ],
        )
        .await
        .unwrap()
        .row
        .id;
      let parent_before = serde_json::to_value(repo.get_row(parent).await.unwrap()).unwrap();
      // The actual shared detail create transport admits title+Parent atomically.
      let created = helpers::gql(
        &app,
        session,
        json!({
          "query":"mutation($i:CreateDatabaseRowInput!){createDatabaseRow(input:$i){row{id title}}}",
          "variables":{"i":{"databaseId":database,"title":"Open child","cells":[
            {"fieldId":parent_field,"value":{"relation":[parent]}}
          ]}}
        }),
      )
      .await;
      assert!(gql_errors(&created).is_empty(), "{created}");
      let open: Uuid = gql_data(&created, &["createDatabaseRow", "row", "id"])
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      let native_child = repo.get_row(open).await.unwrap().unwrap();
      assert_eq!(native_child.row.row_kind, DatabaseRowKind::Task);
      assert_eq!(
        native_child
          .cells
          .iter()
          .find(|cell| cell.field_id == parent_field)
          .unwrap()
          .value,
        DatabaseCellValueData::Relation(vec![parent])
      );
      for field in [assignees, due] {
        assert!(
          !native_child.cells.iter().any(|cell| cell.field_id == field),
          "native child creation never inherits parent assignment/date"
        );
      }
      let completed = services
        .editing
        .create_row(
          owner,
          database,
          Some("Complete child".into()),
          vec![
            (parent_field, DatabaseCellValueData::Relation(vec![parent])),
            (status, DatabaseCellValueData::Status(complete.clone())),
          ],
        )
        .await
        .unwrap()
        .row
        .id;
      let second_completed_child = services
        .editing
        .create_row(
          owner,
          database,
          Some("Second completed child".into()),
          vec![
            (parent_field, DatabaseCellValueData::Relation(vec![parent])),
            (status, DatabaseCellValueData::Status(second_complete)),
          ],
        )
        .await
        .unwrap()
        .row
        .id;
      let trash = services
        .editing
        .create_row(
          owner,
          database,
          Some("Trashed child".into()),
          vec![
            (parent_field, DatabaseCellValueData::Relation(vec![parent])),
            (status, DatabaseCellValueData::Status(complete)),
          ],
        )
        .await
        .unwrap()
        .row
        .id;
      services.editing.delete_row(owner, database, trash).await.unwrap();
      let unrelated = services
        .editing
        .create_row(owner, database, Some("Unrelated Task".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let other_project = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Other child scope".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let foreign_child = services
        .editing
        .create_row(
          owner,
          other_project.database.id,
          Some("Foreign legacy child must not appear".into()),
          vec![],
        )
        .await
        .unwrap()
        .row
        .id;
      let foreign_parent_field = other_project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query(
        r#"INSERT INTO workspace_database_cell_values
                (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                VALUES($1,$2,$3,$4,$5,1,now())"#,
      )
      .bind(foreign_child)
      .bind(foreign_parent_field)
      .bind(other_project.database.id)
      .bind(json!([parent]))
      .bind(owner)
      )
      .await
      .unwrap();
      // An incomplete materialized edge index cannot hide canonical children.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_relation_edges WHERE source_row_id=ANY($1) AND source_field_id=$2")
        .bind(vec![open, completed, second_completed_child])
        .bind(parent_field)
        )
        .await
        .unwrap();
      const QUERY: &str = r#"query($w:String!,$d:ID!,$r:ID!,$first:Int,$after:String){
                workspace(id:$w){databaseRow(databaseId:$d,rowId:$r,includeTrashed:true){row{
                  taskChildren(first:$first,after:$after){available fieldId diagnostics totalCount completeCount archivedCount nextCursor
                    rows{workspaceId databaseId rowId title canEdit status{id group} assignees{id name} due{start timeZone}}
                  }
                }}}
              }"#;
      let request = |row, first, after: Option<String>| {
        json!({"query":QUERY,
                "variables":{"w":workspace,"d":database,"r":row,"first":first,"after":after}})
      };
      let mut after = None;
      let mut found = Vec::new();
      let mut first_cursor = None;
      for index in 0..3 {
        let result = helpers::gql(&app, session, request(parent, 1, after.clone())).await;
        assert!(gql_errors(&result).is_empty(), "{result}");
        let page = gql_data(&result, &["workspace", "databaseRow", "row", "taskChildren"]);
        assert_eq!(page["available"], true);
        assert_eq!(page["fieldId"], parent_field.to_string());
        assert_eq!(page["diagnostics"], json!([]));
        assert_eq!(page["totalCount"], 3);
        assert_eq!(page["completeCount"], 2);
        assert_eq!(page["archivedCount"], 0, "the installed source has no Archived option");
        let rows = page["rows"].as_array().unwrap();
        assert_eq!(rows.len(), 1);
        assert_eq!(rows[0]["canEdit"], true);
        found.push(rows[0]["rowId"].as_str().unwrap().parse::<Uuid>().unwrap());
        after = page["nextCursor"].as_str().map(str::to_string);
        if index == 0 {
          first_cursor = after.clone();
        }
        assert_eq!(after.is_some(), index < 2);
      }
      let mut expected = vec![open, completed, second_completed_child];
      expected.sort();
      assert_eq!(found, expected, "UUID keyset retains all live children exactly once");
      // UUID spelling is not parent identity; malformed or ambiguous Cells
      // remain excluded without rewriting the retained legacy payload.
      for representation in [
        parent.to_string(),
        format!("urn:uuid:{parent}"),
        parent.simple().to_string(),
        format!("{{{parent}}}"),
        parent.to_string().to_uppercase(),
      ] {
        let raw = json!([representation]);
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(open)
          .bind(parent_field)
          .bind(raw.clone())
          )
          .await
          .unwrap();
        let outgoing = services.views.task_parent(owner, database, open).await.unwrap();
        assert!(outgoing.available);
        assert_eq!(outgoing.parent_row_ids, vec![parent]);
        let mut after = None;
        let mut children = Vec::new();
        loop {
          let page = services
            .views
            .task_children(owner, database, parent, Some(1), after)
            .await
            .unwrap();
          assert!(page.available);
          assert_eq!((page.total_count, page.complete_count, page.archived_count), (3, 2, 0));
          assert_eq!(page.rows.len(), 1);
          assert!(!children.contains(&page.rows[0].row_id));
          children.push(page.rows[0].row_id);
          after = page.next_cursor;
          if after.is_none() {
            break;
          }
        }
        assert_eq!(children, expected);
        assert_eq!(
          sqlx::query_scalar::<_, Value>(
            "SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2"
          )
          .bind(open)
          .bind(parent_field)
          .fetch_one(&pool)
          .await
          .unwrap(),
          raw
        );
      }
      for raw in [
        Value::Null,
        json!([1]),
        json!([parent, 1]),
        json!(["not-a-uuid", parent]),
        json!([parent, parent]),
        json!([parent, open]),
        json!([format!(" {parent} ")]),
      ] {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(open)
          .bind(parent_field)
          .bind(raw.clone())
          )
          .await
          .unwrap();
        let page = services
          .views
          .task_children(owner, database, parent, Some(10), None)
          .await
          .unwrap();
        assert!(page.available);
        assert_eq!((page.total_count, page.complete_count, page.archived_count), (2, 2, 0));
        assert_eq!(page.rows.len(), 2);
        assert!(page.rows.iter().all(|row| row.row_id != open));
        assert_eq!(
          sqlx::query_scalar::<_, Value>(
            "SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2"
          )
          .bind(open)
          .bind(parent_field)
          .fetch_one(&pool)
          .await
          .unwrap(),
          raw
        );
      }
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(open)
        .bind(parent_field)
        .bind(json!([parent]))
        )
        .await
        .unwrap();
      let reader_result = helpers::gql(&app, reader_session, request(parent, 50, None)).await;
      assert!(gql_errors(&reader_result).is_empty(), "{reader_result}");
      let reader_page = gql_data(&reader_result, &["workspace", "databaseRow", "row", "taskChildren"]);
      assert_eq!(reader_page["totalCount"], 3);
      assert!(
        reader_page["rows"]
          .as_array()
          .unwrap()
          .iter()
          .all(|row| row["canEdit"] == false)
      );
      let foreign_cursor = helpers::gql(&app, reader_session, request(parent, 1, first_cursor.clone())).await;
      assert_eq!(
        gql_errors(&foreign_cursor)[0]["extensions"]["code"],
        "MIX_DATABASE_QUERY_INVALID"
      );
      let wrong_parent = services
        .views
        .task_children(owner, database, unrelated, Some(1), first_cursor.clone())
        .await
        .unwrap_err();
      assert_eq!(wrong_parent.code, "MIX_DATABASE_QUERY_INVALID");
      assert_eq!(
        serde_json::to_value(repo.get_row(parent).await.unwrap()).unwrap(),
        parent_before,
        "native child creation/completion/count reads never write parent's manual progress/status/assignment/dates"
      );
      // Legacy self and multiple-parent Cells remain diagnostic/repairable but
      // do not make the parent its own child or invent ambiguous membership.
      for (source, targets) in [(parent, vec![parent]), (unrelated, vec![parent, open])] {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query(
          r#"INSERT INTO workspace_database_cell_values
                  (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                  VALUES($1,$2,$3,$4,$5,1,now())
                  ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json"#,
        )
        .bind(source)
        .bind(parent_field)
        .bind(database)
        .bind(json!(targets))
        .bind(owner)
        )
        .await
        .unwrap();
      }
      assert!(
        services
          .views
          .task_parent(owner, database, parent)
          .await
          .unwrap()
          .diagnostics
          .contains(&DatabaseTaskRelationReason::SelfParent)
      );
      let legacy_page = services
        .views
        .task_children(owner, database, parent, Some(50), None)
        .await
        .unwrap();
      assert_eq!(legacy_page.total_count, 3);
      assert_eq!(
        legacy_page.rows.iter().map(|row| row.row_id).collect::<Vec<_>>(),
        expected
      );
      services
        .editing
        .clear_cell_value(owner, database, parent, parent_field)
        .await
        .unwrap();
      // Optional malformed Cells cannot erase membership/counts; unknown status
      // is neither Complete nor Archived, and foreign assignees stay redacted.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query(
        r#"INSERT INTO workspace_database_cell_values
                (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                VALUES($1,$2,$3,$4,$5,1,now())
                ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json"#,
      )
      .bind(open)
      .bind(due)
      .bind(database)
      .bind(json!({"start":"invalid","timeZone":"UTC"}))
      .bind(owner)
      )
      .await
      .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query(
        r#"INSERT INTO workspace_database_cell_values
                (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                VALUES($1,$2,$3,$4,$5,1,now())
                ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json"#,
      )
      .bind(open)
      .bind(assignees)
      .bind(database)
      .bind(json!([reader, outsider]))
      .bind(owner)
      )
      .await
      .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(completed)
        .bind(status)
        .bind(json!("unknown-status"))
        )
        .await
        .unwrap();
      let damaged = helpers::gql(&app, reader_session, request(parent, 50, None)).await;
      assert!(gql_errors(&damaged).is_empty(), "{damaged}");
      let damaged = gql_data(&damaged, &["workspace", "databaseRow", "row", "taskChildren"]);
      assert_eq!(damaged["available"], true);
      assert_eq!(damaged["totalCount"], 3);
      assert_eq!(damaged["completeCount"], 1);
      assert_eq!(damaged["archivedCount"], 0);
      assert_eq!(damaged["rows"].as_array().unwrap().len(), 3);
      let open_summary = damaged["rows"]
        .as_array()
        .unwrap()
        .iter()
        .find(|row| row["rowId"] == open.to_string())
        .unwrap();
      assert!(open_summary["due"].is_null());
      assert_eq!(open_summary["assignees"].as_array().unwrap().len(), 1);
      assert_eq!(open_summary["assignees"][0]["id"], reader.to_string());
      assert!(!damaged.to_string().contains(&outsider.to_string()));
      let protected_before=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET name=name || ' changed' WHERE id=$1").bind(status)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1").bind(database)).await.is_err());
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),protected_before);
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace)
        .bind(reader)
        )
        .await
        .unwrap();
      let denied = services
        .views
        .task_children(reader, database, parent, Some(50), None)
        .await
        .unwrap_err();
      assert_eq!(denied.code, "MIX_DATABASE_FORBIDDEN");
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET row_kind='phase' WHERE id=$1")
        .bind(unrelated)
        )
        .await
        .unwrap();
      let non_task = services
        .views
        .task_children(owner, database, unrelated, Some(50), None)
        .await
        .unwrap();
      assert!(!non_task.available);
      assert!(non_task.diagnostics.contains(&DatabaseTaskRelationReason::WrongRowKind));
      assert!(non_task.rows.is_empty());
      let protected_before=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET name=name || ' changed' WHERE id=$1").bind(parent_field)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1").bind(database)).await.is_err());
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),protected_before);
    }).catch_unwind().await;
    helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}

#[test]
fn task_parent_templates_import_and_lifecycle_preserve_canonical_graph() {
  helpers::block_on_large_stack("task-parent-portability-lifecycle", || async {
    use myoxus_domain::database::{
      DatabaseEditPrecondition, DatabaseJsonConflictStrategy, DatabaseJsonImportMode, DatabaseJsonImportOptions,
      DatabaseTaskRelationReason,
    };
    async fn counts(pool: &PgPool, workspace: Uuid) -> (i64, i64, i64, i64) {
      sqlx::query_as(r#"SELECT
          (SELECT count(*) FROM workspace_databases WHERE workspace_id=$1),
          (SELECT count(*) FROM workspace_database_rows row JOIN workspace_databases db ON db.id=row.database_id WHERE db.workspace_id=$1),
          (SELECT count(*) FROM workspace_database_cell_values cell JOIN workspace_databases db ON db.id=cell.database_id WHERE db.workspace_id=$1),
          (SELECT count(*) FROM workspace_database_relation_edges edge JOIN workspace_databases db ON db.id=edge.source_database_id WHERE db.workspace_id=$1)"#)
          .bind(workspace).fetch_one(pool).await.unwrap()
    }
    let (app, pool, auth) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "task-parent-portability").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth.clone();
      let limits = DatabaseLimits {
        max_rows_per_page: 2,
        ..DatabaseLimits::default()
      };
      let services = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)),
        limits, Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled(),
      );
      let project = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Parent portability".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let database = project.database.id;
      let parent_field = project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id;
      let blocked_field = project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.blockedBy")
        .unwrap()
        .field_id;
      let parent = services
        .editing
        .create_row(owner, database, Some("Portable parent".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let child = services
        .editing
        .create_row(
          owner,
          database,
          Some("Portable child".into()),
          vec![
            (parent_field, DatabaseCellValueData::Relation(vec![parent])),
            (blocked_field, DatabaseCellValueData::Relation(vec![parent])),
          ],
        )
        .await
        .unwrap()
        .row
        .id;
      let template = repo
        .list_row_templates(database)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Task)
        .unwrap();
      let save=helpers::gql(&app,session,json!({
                          "query":"mutation($i:UpdateDatabaseRowTemplateInput!){updateDatabaseRowTemplate(input:$i){rowTemplate{id}}}",
                          "variables":{"i":{"rowTemplateId":template.id,"expectedEditRevision":repo.get_row_template(template.id).await.unwrap().unwrap().edit_revision,"initialCellValues":[{"fieldId":parent_field,"value":{"relation":[parent]}},{"fieldId":blocked_field,"value":{"relation":[parent]}}]}}
                        })).await;
      assert!(gql_errors(&save).is_empty(), "{save}");
      let applied = helpers::gql(
        &app,
        session,
        json!({
          "query":"mutation($i:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$i){row{id}}}",
          "variables":{"i":{"databaseId":database,"rowTemplateId":template.id,"title":"Template child"}}
        }),
      )
      .await;
      assert!(gql_errors(&applied).is_empty(), "{applied}");
      let applied: Uuid = gql_data(&applied, &["createDatabaseRowFromTemplate", "row", "id"])
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      assert_eq!(
        services
          .views
          .task_parent(owner, database, applied)
          .await
          .unwrap()
          .parent_row_ids,
        vec![parent]
      );
      let applied_blockers = services
        .views
        .task_blocking(owner, database, applied, false, Some(10), None)
        .await
        .unwrap();
      assert!(applied_blockers.available);
      assert_eq!(applied_blockers.retained_row_ids, vec![parent]);
      let invalid_template_values =
        BTreeMap::from([(blocked_field, DatabaseCellValueData::Relation(vec![Uuid::new_v4()]))]);
      let template_before_invalid = serde_json::to_value(repo.get_row_template(template.id).await.unwrap()).unwrap();
      let invalid_template = repo
        .update_row_template(
          template.id,
          None,
          None,
          None,
          None,
          None,
          Some(invalid_template_values),
          owner,
          myoxus_domain::database::DatabaseEditPrecondition::new(Some(repo.get_row_template(template.id).await.unwrap().unwrap().edit_revision), false),
        )
        .await
        .unwrap_err();
      assert!(
        matches!(invalid_template, myoxus_domain::repositories::RepositoryError::Validation(ref message)
                    if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::UnavailableTarget))
      );
      assert_eq!(
        serde_json::to_value(repo.get_row_template(template.id).await.unwrap()).unwrap(),
        template_before_invalid
      );
      // With the native two-Row page cap, the parent is deliberately on Page 2.
      repo
        .update_row_position(database, parent, 2, owner, Default::default())
        .await
        .unwrap();
      let export = services.import_export.export_json(owner, database).await.unwrap();
      let snapshot: myoxus_domain::database::DatabaseSnapshot = serde_json::from_str(&export.content).unwrap();
      assert_eq!(
        snapshot.database.rows.len(),
        3,
        "snapshot must not truncate at the native page cap"
      );
      assert_eq!(snapshot.database.rows.last().unwrap().title, "Portable parent");
      assert!(
        snapshot
          .diagnostics
          .iter()
          .all(|diagnostic| diagnostic.code != "MIX_DATABASE_JSON_PARENT_TARGET_OMITTED")
      );
      let imported = services
        .import_export
        .import_json(owner, workspace, export.content.as_bytes())
        .await
        .unwrap();
      let imported_db = imported.database.database.id;
      let imported_parent: Uuid =
        sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable parent'")
          .bind(imported_db)
          .fetch_one(&pool)
          .await
          .unwrap();
      let imported_child: Uuid =
        sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable child'")
          .bind(imported_db)
          .fetch_one(&pool)
          .await
          .unwrap();
      assert_ne!(imported_parent, parent);
      assert_ne!(imported_child, child);
      let imported_projection = services
        .views
        .task_parent(owner, imported_db, imported_child)
        .await
        .unwrap();
      assert!(imported_projection.available);
      assert!(imported_projection.diagnostics.is_empty());
      assert_eq!(imported_projection.parent_row_ids, vec![imported_parent]);
      let imported_blockers = services
        .views
        .task_blocking(owner, imported_db, imported_child, false, Some(10), None)
        .await
        .unwrap();
      assert!(imported_blockers.available);
      assert_eq!(imported_blockers.retained_row_ids, vec![imported_parent]);
      let rejected_template=helpers::gql(&app,session,json!({
                          "query":"mutation($i:UpdateDatabaseRowTemplateInput!){updateDatabaseRowTemplate(input:$i){rowTemplate{id}}}",
                          "variables":{"i":{"rowTemplateId":template.id,"expectedEditRevision":repo.get_row_template(template.id).await.unwrap().unwrap().edit_revision,"initialCellValues":[{"fieldId":parent_field,"value":{"relation":[imported_parent]}}]}}
                        })).await;
      assert_eq!(
        gql_errors(&rejected_template)[0]["extensions"]["code"],
        "MIX_DATABASE_TASK_RELATION_INVALID"
      );
      assert_eq!(
        gql_errors(&rejected_template)[0]["extensions"]["reason"],
        "ForeignDatabase"
      );
      assert_eq!(
        repo
          .get_row_template(template.id)
          .await
          .unwrap()
          .unwrap()
          .initial_cell_values
          .get(&parent_field),
        Some(&DatabaseCellValueData::Relation(vec![parent]))
      );
      let imported_template = repo
        .list_row_templates(imported_db)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Task)
        .unwrap();
      assert_eq!(
        imported_template
          .initial_cell_values
          .get(&imported_projection.field_id.unwrap()),
        Some(&DatabaseCellValueData::Relation(vec![imported_parent])),
        "template Parent uses the same actual native Row mapping"
      );
      assert_eq!(
        imported_template
          .initial_cell_values
          .get(&imported_blockers.field_id.unwrap()),
        Some(&DatabaseCellValueData::Relation(vec![imported_parent])),
        "template blocker uses actual imported native Row ID"
      );
      // The real merge conflict plan keeps Overwrite IDs and allocates distinct
      // Rename IDs before remapping any Parent references.
      let overwrite = DatabaseJsonImportOptions {
        mode: DatabaseJsonImportMode::Merge,
        target_database_id: Some(database),
        conflict_strategy: DatabaseJsonConflictStrategy::Overwrite,
        field_mapping: Default::default(),
        ..Default::default()
      };
      // Source roles do not authorize the target field: explicit mapping onto
      // the actual Parent must reject an unresolved portable ID before decode.
      let mut mapped_missing = snapshot.clone();

      mapped_missing.database.row_templates.clear();
      let local_parent_field = snapshot
        .database
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id
        .clone();
      mapped_missing
        .database
        .rows
        .iter_mut()
        .find(|row| row.title == "Portable child")
        .unwrap()
        .cells
        .iter_mut()
        .find(|cell| cell.field_id == local_parent_field)
        .unwrap()
        .value = myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec!["unresolved-parent".into()]);
      let mapped_bytes = serde_json::to_vec(&mapped_missing).unwrap();
      let mapping_before = counts(&pool, workspace).await;
      let unchanged_child = serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap();
      let missing_preview = services
        .import_export
        .preview_json_import_with_options(owner, workspace, &mapped_bytes, overwrite.clone())
        .await
        .unwrap();
      assert!(
        missing_preview
          .errors
          .iter()
          .any(|error| error.code == DatabaseTaskRelationReason::UnavailableTarget.diagnostic_code())
      );
      let missing_apply = services
        .import_export
        .import_json_with_options(owner, workspace, &mapped_bytes, overwrite.clone(), None)
        .await
        .unwrap_err();
      assert_eq!(
        missing_apply.task_relation_reason,
        Some(DatabaseTaskRelationReason::UnavailableTarget)
      );
      assert_eq!(counts(&pool, workspace).await, mapping_before);
      assert_eq!(
        serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap(),
        unchanged_child
      );
      let mut missing_blocker = snapshot.clone();

      missing_blocker.database.row_templates.clear();
      let local_blocked_field = snapshot
        .database
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.blockedBy")
        .unwrap()
        .field_id
        .clone();
      missing_blocker
        .database
        .rows
        .iter_mut()
        .find(|row| row.title == "Portable child")
        .unwrap()
        .cells
        .iter_mut()
        .find(|cell| cell.field_id == local_blocked_field)
        .unwrap()
        .value = myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec!["unmapped-blocker".into()]);
      let missing_blocker_bytes = serde_json::to_vec(&missing_blocker).unwrap();
      let missing_blocker_preview = services
        .import_export
        .preview_json_import_with_options(owner, workspace, &missing_blocker_bytes, overwrite.clone())
        .await
        .unwrap();
      assert!(
        missing_blocker_preview
          .errors
          .iter()
          .any(|error| error.code == DatabaseTaskRelationReason::UnavailableTarget.blocked_by_diagnostic_code())
      );
      let missing_blocker_apply = services
        .import_export
        .import_json_with_options(owner, workspace, &missing_blocker_bytes, overwrite.clone(), None)
        .await
        .unwrap_err();
      assert_eq!(
        missing_blocker_apply.task_relation_reason,
        Some(DatabaseTaskRelationReason::UnavailableTarget)
      );
      assert_eq!(counts(&pool, workspace).await, mapping_before);
      assert_eq!(
        serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap(),
        unchanged_child
      );
      // Typed Domain(Relation) is not permission to address an existing target
      // UUID directly. Both Rows and stored defaults require the real Row map.
      for template_value in [false, true] {
        let mut bypass = snapshot.clone();
        let raw =
          myoxus_domain::database::DatabaseSnapshotCellValueData::Domain(DatabaseCellValueData::Relation(vec![parent]));
        let options = if template_value {
          bypass
            .database
            .row_templates
            .iter_mut()
            .find(|template| template.row_kind == DatabaseRowKind::Task)
            .unwrap()
            .initial_cell_values
            .insert(local_blocked_field.clone(), raw);
          DatabaseJsonImportOptions::default()
        } else {
          bypass
            .database
            .rows
            .iter_mut()
            .find(|row| row.title == "Portable child")
            .unwrap()
            .cells
            .iter_mut()
            .find(|cell| cell.field_id == local_blocked_field)
            .unwrap()
            .value = raw;
          overwrite.clone()
        };
        let raw_bytes = serde_json::to_vec(&bypass).unwrap();
        let preview = services
          .import_export
          .preview_json_import_with_options(owner, workspace, &raw_bytes, options.clone())
          .await
          .unwrap();
        assert!(preview.errors.iter().any(|error|error.code==DatabaseTaskRelationReason::UnavailableTarget.blocked_by_diagnostic_code()
          && error.path.as_deref()==Some("$.database.rows")),"actual raw Relation preview diagnostics: {:?}",preview.errors);
        let error=services.import_export.import_json_with_options(owner,workspace,&raw_bytes,options,None).await.unwrap_err();
        assert_eq!(error.task_relation_reason,Some(DatabaseTaskRelationReason::UnavailableTarget));
        assert_eq!(counts(&pool, workspace).await, mapping_before);
        assert_eq!(
          serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap(),
          unchanged_child
        );
      }
      let overwritten = services
        .import_export
        .import_json_with_options(owner, workspace, export.content.as_bytes(), overwrite.clone(), None)
        .await
        .unwrap();
      assert_eq!(overwritten.created_row_count, 0);
      assert_eq!(overwritten.updated_row_count, 3);
      assert_eq!(
        services
          .views
          .task_parent(owner, database, child)
          .await
          .unwrap()
          .parent_row_ids,
        vec![parent]
      );
      let renamed = services
        .import_export
        .import_json_with_options(
          owner,
          workspace,
          export.content.as_bytes(),
          DatabaseJsonImportOptions {
            conflict_strategy: DatabaseJsonConflictStrategy::Rename,
            ..overwrite
          },
          None,
        )
        .await
        .unwrap();
      assert_eq!(renamed.created_row_count, 3);
      assert_eq!(renamed.updated_row_count, 0);
      let renamed_parent: Uuid = sqlx::query_scalar(
        "SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable parent' AND id<>$2",
      )
      .bind(database)
      .bind(parent)
      .fetch_one(&pool)
      .await
      .unwrap();
      let renamed_child: Uuid = sqlx::query_scalar(
        "SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable child' AND id<>$2",
      )
      .bind(database)
      .bind(child)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(
        services
          .views
          .task_parent(owner, database, renamed_child)
          .await
          .unwrap()
          .parent_row_ids,
        vec![renamed_parent]
      );
      assert_eq!(
        services
          .views
          .task_blocking(owner, database, renamed_child, false, Some(10), None)
          .await
          .unwrap()
          .retained_row_ids,
        vec![renamed_parent],
        "Rename remaps BlockedBy through the same real conflict plan"
      );
      // UUID-spelled portable keys are legitimate only through actual mapping;
      // their UUID text is never reused as a destination identity.
      let mut uuid_locals = snapshot.clone();
      let uuid_keys = uuid_locals
        .database
        .rows
        .iter()
        .map(|row| (row.id.clone(), Uuid::new_v4().to_string()))
        .collect::<HashMap<_, _>>();
      for row in &mut uuid_locals.database.rows {
        row.id = uuid_keys[&row.id].clone();
        for cell in &mut row.cells {
          if let myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(targets) = &mut cell.value {
            for target in targets.iter_mut() {
              *target = uuid_keys[target.as_str()].clone();
            }
            if cell.field_id == local_blocked_field {
              cell.value = myoxus_domain::database::DatabaseSnapshotCellValueData::Domain(DatabaseCellValueData::Relation(
                targets.iter().map(|target| target.parse().unwrap()).collect(),
              ));
            }
          }
        }
      }
      for template in &mut uuid_locals.database.row_templates {
        for (field, value) in &mut template.initial_cell_values {
          if let myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(targets) = value {
            for target in targets.iter_mut() {
              *target = uuid_keys[target.as_str()].clone();
            }
            if *field == local_blocked_field {
              *value = myoxus_domain::database::DatabaseSnapshotCellValueData::Domain(DatabaseCellValueData::Relation(
                targets.iter().map(|target| target.parse().unwrap()).collect(),
              ));
            }
          }
        }
      }
      let uuid_import = services
        .import_export
        .import_json(owner, workspace, &serde_json::to_vec(&uuid_locals).unwrap())
        .await
        .unwrap();
      let uuid_parent: Uuid =
        sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable parent'")
          .bind(uuid_import.database.database.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      let uuid_child: Uuid =
        sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable child'")
          .bind(uuid_import.database.database.id)
          .fetch_one(&pool)
          .await
          .unwrap();
      let uuid_projection = services
        .views
        .task_blocking(
          owner,
          uuid_import.database.database.id,
          uuid_child,
          false,
          Some(10),
          None,
        )
        .await
        .unwrap();
      assert_eq!(uuid_projection.retained_row_ids, vec![uuid_parent]);
      assert!(
        uuid_keys
          .values()
          .all(|local| local.parse::<Uuid>().unwrap() != uuid_parent)
      );
      let uuid_template = repo
        .list_row_templates(uuid_import.database.database.id)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Task)
        .unwrap();
      assert_eq!(
        uuid_template
          .initial_cell_values
          .get(&uuid_projection.field_id.unwrap()),
        Some(&DatabaseCellValueData::Relation(vec![uuid_parent]))
      );
      let mut blocker_cycle = snapshot.clone();
      let local_blocker_parent = snapshot
        .database
        .rows
        .iter()
        .find(|row| row.title == "Portable parent")
        .unwrap()
        .id
        .clone();
      let local_blocker_child = snapshot
        .database
        .rows
        .iter()
        .find(|row| row.title == "Portable child")
        .unwrap()
        .id
        .clone();
      blocker_cycle.database.rows.iter_mut().find(|row|row.id==local_blocker_parent).unwrap()
        .cells.retain(|cell|cell.field_id!=local_blocked_field);
      blocker_cycle
        .database
        .rows
        .iter_mut()
        .find(|row| row.id == local_blocker_parent)
        .unwrap()
        .cells
        .push(myoxus_domain::database::DatabaseSnapshotCellValue {
          field_id: local_blocked_field.clone(),
          field_type: DatabaseFieldType::Relation,
          value: myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec![local_blocker_child]),
        });
      let blocker_cycle_bytes = serde_json::to_vec(&blocker_cycle).unwrap();
      let blocker_before = counts(&pool, workspace).await;
      let blocker_preview = services
        .import_export
        .preview_json_import(owner, workspace, &blocker_cycle_bytes)
        .await
        .unwrap();
      assert!(
        blocker_preview
          .errors
          .iter()
          .any(|error| error.code == DatabaseTaskRelationReason::Cycle.blocked_by_diagnostic_code() && error.path.as_deref()==Some("$.database.rows")),
        "actual preview diagnostics: {:?}",blocker_preview.errors
      );
      let blocker_apply = services
        .import_export
        .import_json(owner, workspace, &blocker_cycle_bytes)
        .await
        .unwrap_err();
      assert_eq!(
        blocker_apply.task_relation_reason,
        Some(DatabaseTaskRelationReason::Cycle)
      );
      assert_eq!(
        counts(&pool, workspace).await,
        blocker_before,
        "rejected blocker import publishes no partial graph"
      );
      let mut cyclic = snapshot.clone();
      let portable_parent = snapshot
        .database
        .rows
        .iter()
        .find(|row| row.title == "Portable parent")
        .unwrap()
        .id
        .clone();
      let portable_child = snapshot
        .database
        .rows
        .iter()
        .find(|row| row.title == "Portable child")
        .unwrap()
        .id
        .clone();
      let portable_field = snapshot
        .database
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id
        .clone();
      cyclic.database.rows.iter_mut().find(|row|row.id==portable_parent).unwrap()
        .cells.retain(|cell|cell.field_id!=portable_field);
      cyclic
        .database
        .rows
        .iter_mut()
        .find(|row| row.id == portable_parent)
        .unwrap()
        .cells
        .push(myoxus_domain::database::DatabaseSnapshotCellValue {
          field_id: portable_field,
          field_type: DatabaseFieldType::Relation,
          value: myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec![portable_child]),
        });
      let bytes = serde_json::to_vec(&cyclic).unwrap();
      let mut multiple = snapshot.clone();
      let local_field = multiple
        .database
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.parent")
        .unwrap()
        .field_id
        .clone();
      let local_applied = multiple
        .database
        .rows
        .iter()
        .find(|row| row.title == "Template child")
        .unwrap()
        .id
        .clone();
      let portable_parent_id = multiple
        .database
        .rows
        .iter()
        .find(|row| row.title == "Portable parent")
        .unwrap()
        .id
        .clone();
      let multiple_cell = multiple
        .database
        .rows
        .iter_mut()
        .find(|row| row.title == "Portable child")
        .unwrap()
        .cells
        .iter_mut()
        .find(|cell| cell.field_id == local_field)
        .unwrap();
      multiple_cell.value =
        myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec![portable_parent_id, local_applied]);
      let multiple_preview = services
        .import_export
        .preview_json_import(owner, workspace, &serde_json::to_vec(&multiple).unwrap())
        .await
        .unwrap();
      assert!(
        multiple_preview
          .errors
          .iter()
          .any(|error| error.code == DatabaseTaskRelationReason::MultipleParents.diagnostic_code() && error.path.as_deref()==Some("$.database.rows")),
        "Parent preview keeps the typed policy before generic Relation limits: {:?}",multiple_preview.errors
      );
      let before = counts(&pool, workspace).await;
      let preview = services
        .import_export
        .preview_json_import(owner, workspace, &bytes)
        .await
        .unwrap();
      assert!(
        preview
          .errors
          .iter()
          .any(|error| error.code == DatabaseTaskRelationReason::Cycle.diagnostic_code() && error.path.as_deref()==Some("$.database.rows")),
        "actual preview diagnostics: {:?}",preview.errors
      );
      let rejected = services
        .import_export
        .import_json(owner, workspace, &bytes)
        .await
        .unwrap_err();
      assert_eq!(rejected.code, "MIX_DATABASE_TASK_RELATION_INVALID");
      assert_eq!(rejected.task_relation_reason, Some(DatabaseTaskRelationReason::Cycle));
      assert_eq!(
        counts(&pool, workspace).await,
        before,
        "rejected preview/apply publishes no partial Database/Rows/Cells/edges"
      );
      // Bypass application preview deliberately to prove the shared native SQL
      // publication owner rejects the same cycle and rolls its whole bundle back.
      let mut native_state=myoxus_application::workspace::tasks::workspace_tasks_initial_state(
        &crate::helpers::database_starter_catalog(),workspace,Some(owner)).expect("complete admitted native source state");
      native_state.database.system_role=None;
      native_state.database.title="Rejected native cycle".into();
      let native_parent=native_state.roles.iter().find(|role|role.role_key=="task.parent").unwrap().field_id;
      let native_blocked=native_state.roles.iter().find(|role|role.role_key=="task.blockedBy").unwrap().field_id;
      let mut native_rows = vec![
        repo.get_row(parent).await.unwrap().unwrap(),
        repo.get_row(child).await.unwrap().unwrap(),
      ];
      let native_ids = [Uuid::new_v4(), Uuid::new_v4()];
      for (index, row) in native_rows.iter_mut().enumerate() {
        row.row.id = native_ids[index];
        row.row.database_id = native_state.database.id;
        row.cells = vec![myoxus_domain::database::DatabaseCellValue {
          row_id: row.row.id,
          field_id: native_parent,
          field_type: DatabaseFieldType::Relation,
          value: DatabaseCellValueData::Relation(vec![native_ids[1 - index]]),
          updated_by: Some(owner),
          edit_revision: 1,
          updated_at: Utc::now(),
        }];
        row.cell_revisions.clear();
      }
      let mut native_blocked_rows = native_rows.clone();
      for row in &mut native_blocked_rows {
        row.cells[0].field_id = native_blocked;
      }
      native_state.rows=native_rows;
      let mut native_blocked_state=native_state.clone();
      native_blocked_state.rows=native_blocked_rows;
      let native_rejection=repo.create_database(native_state).await.unwrap_err();
      assert!(
        matches!(native_rejection,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                          if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::Cycle)),
        "actual native cycle error: {native_rejection:?}"
      );
      assert_eq!(
        counts(&pool, workspace).await,
        before,
        "SQL publication rolls back its own schema and Rows"
      );
      let native_blocked_rejection=repo.create_database(native_blocked_state).await.unwrap_err();
      assert!(
        matches!(native_blocked_rejection,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                    if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::Cycle)),
        "actual native blocker cycle error: {native_blocked_rejection:?}"
      );
      assert_eq!(
        counts(&pool, workspace).await,
        before,
        "SQL blocker publication rolls its schema/Rows/Cells back"
      );
      let structured = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Structured import authority".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::PhasesAndMilestones,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let structured_a = services
        .editing
        .create_row(owner, structured.database.id, Some("Structured A".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let structured_b = services
        .editing
        .create_row(owner, structured.database.id, Some("Structured B".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let structured_export = services
        .import_export
        .export_json(owner, structured.database.id)
        .await
        .unwrap();
      let mut bad_hierarchy: myoxus_domain::database::DatabaseSnapshot =
        serde_json::from_str(&structured_export.content).unwrap();
      let phase_local = bad_hierarchy
        .database
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.phase")
        .unwrap()
        .field_id
        .clone();
      let task_b_local = bad_hierarchy
        .database
        .rows
        .iter()
        .find(|row| row.title == "Structured B")
        .unwrap()
        .id
        .clone();
      let task_a = bad_hierarchy
        .database
        .rows
        .iter_mut()
        .find(|row| row.title == "Structured A")
        .unwrap();
      task_a.cells.retain(|cell| cell.field_id != phase_local);
      task_a.cells.push(myoxus_domain::database::DatabaseSnapshotCellValue {
        field_id: phase_local,
        field_type: DatabaseFieldType::Relation,
        value: myoxus_domain::database::DatabaseSnapshotCellValueData::Relation(vec![task_b_local]),
      });
      let bad_hierarchy_bytes = serde_json::to_vec(&bad_hierarchy).unwrap();
      let structured_before = counts(&pool, workspace).await;
      let existing_a = serde_json::to_value(repo.get_row(structured_a).await.unwrap()).unwrap();
      let existing_b = serde_json::to_value(repo.get_row(structured_b).await.unwrap()).unwrap();
      let hierarchy_create = services
        .import_export
        .import_json(owner, workspace, &bad_hierarchy_bytes)
        .await
        .unwrap_err();
      assert_eq!(hierarchy_create.code, "MIX_DATABASE_PROJECT_HIERARCHY_INVALID");
      let hierarchy_merge = services
        .import_export
        .import_json_with_options(
          owner,
          workspace,
          &bad_hierarchy_bytes,
          DatabaseJsonImportOptions {
            mode: DatabaseJsonImportMode::Merge,
            target_database_id: Some(structured.database.id),
            conflict_strategy: DatabaseJsonConflictStrategy::Overwrite,
            field_mapping: Default::default(),
            ..Default::default()
          },
          None,
        )
        .await
        .unwrap_err();
      assert_eq!(hierarchy_merge.code, "MIX_DATABASE_PROJECT_HIERARCHY_INVALID");
      assert_eq!(counts(&pool, workspace).await, structured_before);
      assert_eq!(
        serde_json::to_value(repo.get_row(structured_a).await.unwrap()).unwrap(),
        existing_a
      );
      assert_eq!(
        serde_json::to_value(repo.get_row(structured_b).await.unwrap()).unwrap(),
        existing_b
      );
      // A live graph cannot be silently retargeted via a field config edit.
      let mut redefined = project
        .fields
        .iter()
        .find(|field| field.id == parent_field)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Relation(ref mut relation) = redefined else {
        panic!("Relation")
      };
      relation.allow_multiple = true;
      let revision = repo
        .get_database(database)
        .await
        .unwrap()
        .unwrap()
        .fields
        .into_iter()
        .find(|field| field.id == parent_field)
        .unwrap()
        .edit_revision;
      let invalid = repo
        .update_field(parent_field, None, Some(redefined), None, Default::default())
        .await
        .unwrap_err();
      assert!(
        matches!(invalid,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                          if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::IncompatibleRoleConfiguration))
      );
      assert_eq!(
        repo
          .get_database(database)
          .await
          .unwrap()
          .unwrap()
          .fields
          .iter()
          .find(|field| field.id == parent_field)
          .unwrap()
          .edit_revision,
        revision
      );
      repo
        .update_field(
          parent_field,
          Some("Renamed Parent".into()),
          None,
          None,
          Default::default(),
        )
        .await
        .expect_err("managed definition is immutable");
      let mut equivalent = project
        .fields
        .iter()
        .find(|field| field.id == parent_field)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Relation(ref mut relation) = equivalent else {
        panic!("Relation")
      };
      relation.max_targets = if relation.max_targets.is_none() { Some(1) } else { None };
      repo
        .update_field(parent_field, None, Some(equivalent), None, Default::default())
        .await
        .expect_err("managed definition is immutable");
      let mut retargeted_blockers = project
        .fields
        .iter()
        .find(|field| field.id == blocked_field)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Relation(ref mut blocker_config) = retargeted_blockers else {
        panic!("Relation")
      };
      blocker_config.target_database_id = imported_db;
      let blocked_config_before = serde_json::to_value(
        repo
          .get_database(database)
          .await
          .unwrap()
          .unwrap()
          .fields
          .into_iter()
          .find(|field| field.id == blocked_field)
          .unwrap(),
      )
      .unwrap();
      let rejected_config = repo
        .update_field(blocked_field, None, Some(retargeted_blockers), None, Default::default())
        .await
        .unwrap_err();
      assert!(
        matches!(rejected_config,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                    if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::IncompatibleRoleConfiguration))
      );
      services
        .editing
        .update_cell_value(
          owner,
          database,
          child,
          blocked_field,
          DatabaseCellValueData::Relation(vec![parent, applied]),
        )
        .await
        .unwrap();
      let mut cardinality = project
        .fields
        .iter()
        .find(|field| field.id == blocked_field)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Relation(ref mut blocker_config) = cardinality else {
        panic!("Relation")
      };
      blocker_config.allow_multiple = false;
      blocker_config.max_targets = Some(1);
      let rejected_cardinality = repo
        .update_field(blocked_field, None, Some(cardinality), None, Default::default())
        .await
        .unwrap_err();
      assert!(
        matches!(rejected_cardinality,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                    if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::IncompatibleRoleConfiguration))
      );
      assert_eq!(
        serde_json::to_value(
          repo
            .get_database(database)
            .await
            .unwrap()
            .unwrap()
            .fields
            .into_iter()
            .find(|field| field.id == blocked_field)
            .unwrap()
        )
        .unwrap(),
        blocked_config_before
      );
      services
        .editing
        .update_cell_value(
          owner,
          database,
          child,
          blocked_field,
          DatabaseCellValueData::Relation(vec![parent]),
        )
        .await
        .unwrap();
      let child_before = serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap();
      services.editing.delete_row(owner, database, parent).await.unwrap();
      let trashed = services.views.task_parent(owner, database, child).await.unwrap();
      assert_eq!(trashed.parent_row_ids, vec![parent]);
      assert!(
        trashed
          .diagnostics
          .contains(&DatabaseTaskRelationReason::UnavailableTarget)
      );
      assert_eq!(
        serde_json::to_value(repo.get_row(child).await.unwrap()).unwrap(),
        child_before,
        "parent Trash neither reparents nor trashes its child"
      );
      let before_apply = counts(&pool, workspace).await;
      let stale_template = helpers::gql(
        &app,
        session,
        json!({
          "query":"mutation($i:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$i){row{id}}}",
          "variables":{"i":{"databaseId":database,"rowTemplateId":template.id,"title":"Must not publish"}}
        }),
      )
      .await;
      assert_eq!(
        gql_errors(&stale_template)[0]["extensions"]["reason"],
        "UnavailableTarget"
      );
      assert_eq!(
        counts(&pool, workspace).await,
        before_apply,
        "stale template publishes no Row before Parent admission"
      );
      let loss = services.import_export.export_json(owner, database).await.unwrap();
      let loss: myoxus_domain::database::DatabaseSnapshot = serde_json::from_str(&loss.content).unwrap();
      assert!(
        loss
          .diagnostics
          .iter()
          .any(|error| error.code == "MIX_DATABASE_JSON_PARENT_TARGET_OMITTED")
      );
      assert_eq!(
        services
          .views
          .task_parent(owner, database, child)
          .await
          .unwrap()
          .parent_row_ids,
        vec![parent],
        "lossy export never repairs stored Cells"
      );
      assert!(
        loss
          .diagnostics
          .iter()
          .any(|diagnostic| diagnostic.code == "MIX_DATABASE_JSON_BLOCKER_TARGET_OMITTED")
      );
      let loss_bytes = serde_json::to_vec(&loss).unwrap();
      let loss_before = counts(&pool, workspace).await;
      let loss_preview = services
        .import_export
        .preview_json_import(owner, workspace, &loss_bytes)
        .await
        .unwrap();
      assert!(
        loss_preview
          .errors
          .iter()
          .any(|diagnostic| diagnostic.code == DatabaseTaskRelationReason::UnavailableTarget.blocked_by_diagnostic_code())
      );
      assert_eq!(
        services
          .import_export
          .import_json(owner, workspace, &loss_bytes)
          .await
          .unwrap_err()
          .task_relation_reason,
        Some(DatabaseTaskRelationReason::UnavailableTarget)
      );
      assert_eq!(counts(&pool, workspace).await, loss_before);
      assert_eq!(
        services
          .views
          .task_blocking(owner, database, child, false, Some(10), None)
          .await
          .unwrap()
          .retained_row_ids,
        vec![parent]
      );
      services
        .editing
        .bulk_restore_rows(owner, database, &[parent])
        .await
        .unwrap();
      assert!(
        services
          .views
          .task_parent(owner, database, child)
          .await
          .unwrap()
          .diagnostics
          .is_empty()
      );
      // Activation of a retained legacy cycle must roll restore back; an
      // explicit removal on the live child repairs it without guessing a parent.
      services.editing.delete_row(owner, database, parent).await.unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query(
        r#"INSERT INTO workspace_database_cell_values
                          (row_id,field_id,database_id,value_json,updated_by,edit_revision,updated_at)
                          VALUES($1,$2,$3,$4,$5,1,now())
                          ON CONFLICT(row_id,field_id) DO UPDATE SET value_json=EXCLUDED.value_json"#,
      )
      .bind(parent)
      .bind(parent_field)
      .bind(database)
      .bind(json!([child]))
      .bind(owner)
      )
      .await
      .unwrap();
      let restore = services
        .editing
        .bulk_restore_rows(owner, database, &[parent])
        .await
        .unwrap_err();
      assert_eq!(restore.task_relation_reason, Some(DatabaseTaskRelationReason::Cycle));
      assert!(repo.get_row(parent).await.unwrap().unwrap().row.deleted_at.is_some());
      services
        .editing
        .clear_cell_value(owner, database, child, parent_field)
        .await
        .unwrap();
      // The template-applied sibling still points at the restored parent, but
      // no longer closes the deliberately modeled two-node cycle.
      services
        .editing
        .bulk_restore_rows(owner, database, &[parent])
        .await
        .unwrap();
      assert_eq!(
        services
          .views
          .task_parent(owner, database, parent)
          .await
          .unwrap()
          .parent_row_ids,
        vec![child]
      );
      // Populate actual native indexes and reminders for both admitted and
      // rejected Rows: unchanged Row JSON alone cannot detect cross-DB cleanup.
      use myoxus_domain::database::DatabaseProjectionRepository as _;
      let bulk_source = Uuid::new_v4();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query(
        r#"
                        INSERT INTO docs(id, workspace_id, external_id, title, created_by, updated_by)
                        VALUES ($1, $2, 'parent-bulk-scope-source', 'Bulk scope source', $3, $3)
                      "#,
      )
      .bind(bulk_source)
      .bind(workspace)
      .bind(owner)
      )
      .await
      .unwrap();
      let mut scoped_tasks = Vec::new();
      for (scope, title) in [(database, "Local lifecycle"), (imported_db, "Other declared Database")] {
        let task = services
          .editing
          .create_task_from_source(
            owner,
            myoxus_application::database::DatabaseTaskCaptureInput {
              workspace_id: workspace,
              database_id: scope,
              request_id: Uuid::new_v4(),
              source_document_id: bulk_source,
              source_external_id: "parent-bulk-scope-source".into(),
              block_id: None,
              selection_anchor: None,
              title: title.into(),
              cells: vec![],
            },
          )
          .await
          .unwrap()
          .receipt
          .row_id;
        let due_field = repo
          .get_database(scope)
          .await
          .unwrap()
          .unwrap()
          .field_roles
          .iter()
          .find(|role| role.role_key == "task.dueDate")
          .unwrap()
          .field_id;
        services
          .editing
          .update_cell_value(
            owner,
            scope,
            task,
            due_field,
            DatabaseCellValueData::DateTime(myoxus_domain::database::DatabaseDateTimeValue {
              start: Utc::now() + chrono::Duration::days(2),
              end: None,
              all_day: false,
              time_zone: "UTC".into(),
            }),
          )
          .await
          .unwrap();
        services
          .reminders
          .set_database_row_reminder(owner, scope, task, due_field, 10)
          .await
          .unwrap();
        let indexed_row = repo.get_row(task).await.unwrap().unwrap();
        repo
          .upsert_search_row(
            scope,
            task,
            indexed_row.row.edit_revision,
            title.into(),
            "Bulk lifecycle scope".into(),
            Vec::new(),
          )
          .await
          .unwrap();
        scoped_tasks.push(task);
      }
      let (local, foreign) = (scoped_tasks[0], scoped_tasks[1]);
      async fn lifecycle_side_effects(pool: &PgPool, row: Uuid) -> Value {
        sqlx::query_scalar(
              r#"
                          SELECT jsonb_build_object(
                            'search', COALESCE((SELECT jsonb_agg(to_jsonb(s) ORDER BY s.row_id)
                              FROM workspace_database_row_search s WHERE s.row_id=$1), '[]'::jsonb),
                            'references', COALESCE((SELECT jsonb_agg(to_jsonb(r) ORDER BY r.reference_kind, r.raw_target_doc_id)
                              FROM database_document_references r WHERE r.row_id=$1), '[]'::jsonb),
                            'reminders', COALESCE((SELECT jsonb_agg(to_jsonb(m) ORDER BY m.id)
                              FROM database_row_reminders m WHERE m.row_id=$1), '[]'::jsonb))
                        "#,
            )
            .bind(row)
            .fetch_one(pool)
            .await
            .unwrap()
      }
      let foreign_side_effects = lifecycle_side_effects(&pool, foreign).await;
      for key in ["search", "references", "reminders"] {
        assert_eq!(
          foreign_side_effects[key].as_array().unwrap().len(),
          1,
          "actual foreign {key} fixture exists"
        );
      }
      assert_eq!(foreign_side_effects["reminders"][0]["status"], "scheduled");
      let foreign_before = serde_json::to_value(repo.get_row(foreign).await.unwrap()).unwrap();
      for ids in [vec![local, foreign], vec![foreign, local], vec![foreign]] {
        let admitted = ids.contains(&local);
        let expected_successes = if admitted { vec![local] } else { vec![] };
        let local_before = serde_json::to_value(repo.get_row(local).await.unwrap()).unwrap();
        let local_effects_before = lifecycle_side_effects(&pool, local).await;
        let deleted = services.editing.bulk_delete_rows(owner, database, &ids).await.unwrap();
        assert_eq!(deleted.success_count, usize::from(admitted));
        assert_eq!(deleted.failure_count, 1);
        assert!(deleted.transaction_committed);
        assert_eq!(deleted.succeeded, expected_successes);
        assert_eq!(deleted.failed.len(), 1);
        assert_eq!(deleted.failed[0].row_id, foreign);
        assert_eq!(deleted.failed[0].error_code.as_deref(), Some("MIX_DATABASE_NOT_FOUND"));
        assert_eq!(
          lifecycle_side_effects(&pool, foreign).await,
          foreign_side_effects,
          "a NotFound foreign Row retains its full search/reference/reminder state"
        );
        let local_side_effects = lifecycle_side_effects(&pool, local).await;
        if admitted {
          assert_eq!(local_side_effects["search"], json!([]));
          assert_eq!(local_side_effects["references"], json!([]));
          assert_eq!(local_side_effects["reminders"][0]["status"], "cancelled");
        } else {
          // The preceding native Restore repopulates live search/references.
          // Empty admission must preserve them, rather than perform cleanup.
          assert_eq!(local_side_effects, local_effects_before);
        }
        assert_eq!(
          serde_json::to_value(repo.get_row(foreign).await.unwrap()).unwrap(),
          foreign_before
        );
        let restored = services.editing.bulk_restore_rows(owner, database, &ids).await.unwrap();
        assert_eq!(restored.success_count, usize::from(admitted));
        assert_eq!(restored.failure_count, 1);
        assert!(restored.transaction_committed);
        assert_eq!(restored.succeeded, expected_successes);
        assert_eq!(restored.failed.len(), 1);
        assert_eq!(restored.failed[0].row_id, foreign);
        assert_eq!(restored.failed[0].error_code.as_deref(), Some("MIX_DATABASE_NOT_FOUND"));
        assert_eq!(
          lifecycle_side_effects(&pool, foreign).await,
          foreign_side_effects,
          "restore also leaves rejected foreign side effects unchanged"
        );
        assert_eq!(
          serde_json::to_value(repo.get_row(foreign).await.unwrap()).unwrap(),
          foreign_before,
          "both input orders retain declared DB authority inside the lifecycle transaction"
        );
        if !admitted {
          assert_eq!(
            serde_json::to_value(repo.get_row(local).await.unwrap()).unwrap(),
            local_before,
            "an all-foreign batch changes no declared-Database Row"
          );
          assert_eq!(
            lifecycle_side_effects(&pool, local).await,
            local_effects_before,
            "an empty admission set has no cleanup effects on either Database"
          );
        }
      }
      // Installed bindings remain protected even when optional source roles own
      // stored edges and template defaults. A rejected edit cannot prune content.
      let database_before_delete=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      let template_before_delete=repo.get_row_template(template.id).await.unwrap().unwrap();
      let graph_before_delete=services.views.task_parent(owner,database,applied).await.unwrap();
      assert!(template_before_delete.initial_cell_values.contains_key(&parent_field));
      let rejected_delete=services.definition.delete_field(owner,database,parent_field).await.unwrap_err();
      assert_eq!(rejected_delete.code,"MIX_DATABASE_FORBIDDEN");
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),database_before_delete);
      assert_eq!(serde_json::to_value(repo.get_row_template(template.id).await.unwrap().unwrap()).unwrap(),serde_json::to_value(&template_before_delete).unwrap());
      let graph_after_delete=services.views.task_parent(owner,database,applied).await.unwrap();
      assert_eq!((graph_after_delete.available,graph_after_delete.field_id,graph_after_delete.parent_row_ids,graph_after_delete.diagnostics),
        (graph_before_delete.available,graph_before_delete.field_id,graph_before_delete.parent_row_ids,graph_before_delete.diagnostics));
      let retained_template=helpers::gql(&app,session,json!({
        "query":"mutation($i:CreateDatabaseRowFromTemplateInput!){createDatabaseRowFromTemplate(input:$i){row{id}}}",
        "variables":{"i":{"databaseId":database,"rowTemplateId":template.id,"title":"Template after protected edit rejection"}}
      })).await;
      assert!(gql_errors(&retained_template).is_empty(),"{retained_template}");
      let retained_template_row:Uuid=gql_data(&retained_template,&["createDatabaseRowFromTemplate","row","id"]).as_str().unwrap().parse().unwrap();
      assert_eq!(services.views.task_parent(owner,database,retained_template_row).await.unwrap().parent_row_ids,vec![parent]);
      // Native import compensation is an existing individual hard-delete owner.
      // Its FK projection disappears, but surviving canonical blockers remain
      // explicitly unresolved until an authorized unlink.
      let purged = services
        .editing
        .create_row(owner, database, Some("Purge prerequisite".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let survivor = services
        .editing
        .create_row(
          owner,
          database,
          Some("Purge survivor".into()),
          vec![(blocked_field, DatabaseCellValueData::Relation(vec![purged]))],
        )
        .await
        .unwrap()
        .row
        .id;
      let survivor_before = serde_json::to_value(repo.get_row(survivor).await.unwrap()).unwrap();
      services
        .editing
        .bulk_delete_rows(owner, database, &[purged])
        .await
        .unwrap();
      services
        .editing
        .bulk_delete_rows(owner, database, &[survivor])
        .await
        .unwrap();
      services
        .editing
        .bulk_restore_rows(owner, database, &[survivor])
        .await
        .unwrap();
      assert_eq!(
        services
          .views
          .task_blocking(owner, database, survivor, false, Some(10), None)
          .await
          .unwrap()
          .rows[0]
          .state,
        myoxus_domain::database::DatabaseTaskBlockingState::Unavailable,
        "source Restore retains its trashed prerequisite rather than satisfying it"
      );
      services
        .editing
        .bulk_restore_rows(owner, database, &[purged])
        .await
        .unwrap();
      let job_id = Uuid::new_v4();
      repo
        .create_import_job(&myoxus_domain::database::DatabaseImportJobRecord {
          id: job_id,
          workspace_id: workspace,
          database_id: Some(database),
          actor_id: Some(owner),
          kind: myoxus_domain::database::DatabaseImportJobKind::BulkImport,
          idempotency_key: job_id.to_string(),
          status: DatabaseImportJobStatus::Failed,
          attempt_count: 1,
          cancellation_requested_at: None,
          cancelled_at: None,
          started_at: None,
          finished_at: None,
          last_error_code: None,
          last_error_message: None,
          payload_summary: json!({}),
          result: None,
          created_at: Utc::now(),
        })
        .await
        .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_rows SET created_by_job_id=$2 WHERE id=$1")
        .bind(purged)
        .bind(job_id)
        )
        .await
        .unwrap();
      assert_eq!(repo.delete_rows_by_job_id(job_id).await.unwrap(), 1);
      assert!(repo.get_row(purged).await.unwrap().is_none());
      let missing_blocker = services
        .views
        .task_blocking(owner, database, survivor, false, Some(10), None)
        .await
        .unwrap();
      assert_eq!(missing_blocker.retained_row_ids, vec![purged]);
      assert_eq!(
        missing_blocker.rows[0].state,
        myoxus_domain::database::DatabaseTaskBlockingState::Unavailable
      );
      assert!(missing_blocker.rows[0].task.is_none());
      let survivor_after_restore = repo.get_row(survivor).await.unwrap().unwrap();
      // Its explicit Trash/Restore changes its own revision, never these Cells.
      assert_eq!(
        serde_json::to_value(&survivor_after_restore.cells).unwrap(),
        survivor_before["cells"]
      );
      let cockpit = services
        .views
        .list_workspace_tasks(
          owner,
          workspace,
          myoxus_domain::database::DatabaseTasksQuery {
            scope: myoxus_domain::database::DatabaseTaskScope::All,
            search: Some("Purge survivor".into()),
            time_zone: "UTC".into(),
            ..Default::default()
          },
          Some(10),
          None,
        )
        .await
        .unwrap();
      let counts = cockpit.rows[0].blockers.as_ref().unwrap();
      assert_eq!((counts.active_count, counts.unresolved_count), (Some(0), Some(1)));
      services
        .editing
        .clear_cell_value(owner, database, survivor, blocked_field)
        .await
        .unwrap();
      assert!(
        services
          .views
          .task_blocking(owner, database, survivor, false, Some(10), None)
          .await
          .unwrap()
          .retained_row_ids
          .is_empty()
      );
      // Stored Task defaults are graph proposals even with zero Row edges.
      let template_project = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Blocker template-only policy".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let template_db = template_project.database.id;
      let template_blocked = template_project
        .field_roles
        .iter()
        .find(|role| role.role_key == "task.blockedBy")
        .unwrap()
        .field_id;
      let mut template_targets = Vec::new();
      for title in ["Template prerequisite A", "Template prerequisite B"] {
        template_targets.push(
          services
            .editing
            .create_row(owner, template_db, Some(title.into()), vec![])
            .await
            .unwrap()
            .row
            .id,
        );
      }
      let template_only = repo
        .list_row_templates(template_db)
        .await
        .unwrap()
        .into_iter()
        .find(|template| template.row_kind == DatabaseRowKind::Task)
        .unwrap();
      repo
        .update_row_template(
          template_only.id,
          None,
          None,
          None,
          None,
          None,
          Some(BTreeMap::from([(
            template_blocked,
            DatabaseCellValueData::Relation(template_targets.clone()),
          )])),
          owner,
          myoxus_domain::database::DatabaseEditPrecondition::new(Some(repo.get_row_template(template_only.id).await.unwrap().unwrap().edit_revision), false),
        )
        .await
        .unwrap();
      let row_edges:i64=sqlx::query_scalar("SELECT count(*) FROM workspace_database_cell_values WHERE database_id=$1 AND field_id=$2 AND value_json IS NOT NULL AND value_json<>'[]'::jsonb")
                .bind(template_db).bind(template_blocked).fetch_one(&pool).await.unwrap();
      assert_eq!(row_edges, 0, "only the stored template owns the two blockers");
      let template_field = template_project
        .fields
        .iter()
        .find(|field| field.id == template_blocked)
        .unwrap();
      let template_only_before = serde_json::to_value(repo.get_row_template(template_only.id).await.unwrap()).unwrap();
      for foreign in [false, true] {
        let mut config = template_field.config.clone();
        let DatabaseFieldConfig::Relation(ref mut relation) = config else {
          panic!("Relation")
        };
        if foreign {
          relation.target_database_id = imported_db;
        } else {
          relation.allow_multiple = false;
          relation.max_targets = Some(1);
        }
        let error = repo
          .update_field(template_blocked, None, Some(config), None, Default::default())
          .await
          .unwrap_err();
        assert!(
          matches!(error,myoxus_domain::repositories::RepositoryError::Validation(ref message)
                  if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::IncompatibleRoleConfiguration))
        );
        assert_eq!(
          serde_json::to_value(repo.get_row_template(template_only.id).await.unwrap()).unwrap(),
          template_only_before
        );
        assert_eq!(
          repo
            .get_database(template_db)
            .await
            .unwrap()
            .unwrap()
            .fields
            .into_iter()
            .find(|field| field.id == template_blocked)
            .unwrap()
            .edit_revision,
          template_field.edit_revision
        );
      }
      repo
        .update_row_template(
          template_only.id,
          None,
          None,
          None,
          None,
          None,
          Some(BTreeMap::from([(
            template_blocked,
            DatabaseCellValueData::Relation(vec![template_targets[0]]),
          )])),
          owner,
          myoxus_domain::database::DatabaseEditPrecondition::new(Some(repo.get_row_template(template_only.id).await.unwrap().unwrap().edit_revision), false),
        )
        .await
        .unwrap();
      let mut narrow = template_field.config.clone();
      let DatabaseFieldConfig::Relation(ref mut relation)=narrow else {panic!("Relation")};
      relation.allow_multiple=false;relation.max_targets=Some(1);
      let protected_narrow=repo.update_field(template_blocked,None,Some(narrow),None,Default::default()).await.unwrap_err();
      assert!(matches!(protected_narrow,myoxus_domain::repositories::RepositoryError::Conflict("database constraint violation")),"actual protected definition error: {protected_narrow:?}");
      assert_eq!(repo.get_database(template_db).await.unwrap().unwrap().fields.iter().find(|field|field.id==template_blocked).unwrap().edit_revision,template_field.edit_revision);
      repo
        .trash_database(
          imported_db,
          owner,
          DatabaseEditPrecondition::default().in_workspace(workspace),
        )
        .await
        .unwrap();
      let child_in_root_trash = serde_json::to_value(repo.get_row(imported_child).await.unwrap()).unwrap();
      let root_trash_write = repo
        .update_cell_value(
          imported_child,
          imported_projection.field_id.unwrap(),
          DatabaseCellValueData::Relation(vec![imported_parent]),
          owner,
          DatabaseEditPrecondition::new(None, true),
          None,
        )
        .await
        .unwrap_err();
      assert!(matches!(
        root_trash_write,
        myoxus_domain::repositories::RepositoryError::NotFound("active database")
      ));
      assert_eq!(
        serde_json::to_value(repo.get_row(imported_child).await.unwrap()).unwrap(),
        child_in_root_trash
      );
      repo
        .purge_database(imported_db, DatabaseEditPrecondition::default().in_workspace(workspace))
        .await
        .unwrap();
      assert!(repo.get_row(imported_parent).await.unwrap().is_none());
      assert!(repo.get_row(imported_child).await.unwrap().is_none());
      let remaining: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM workspace_database_relation_edges WHERE source_database_id=$1 OR target_database_id=$1",
      )
      .bind(imported_db)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(
        remaining, 0,
        "native whole-Database purge leaves no actionable Parent graph"
      );
    }).catch_unwind().await;
    helpers::cleanup_users(&pool, &[owner]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}

#[test]
fn task_blocking_native_graph_projection_and_atomic_writes() {
  helpers::block_on_large_stack("task-blocking-native-contract", || async {
    use myoxus_domain::database::{
      DatabaseEditPrecondition, DatabaseStatusGroup, DatabaseTaskBlockingState, DatabaseTaskRelationReason,
    };
    use myoxus_domain::repositories::RepositoryError;
    let (app, pool, auth) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "blocking-owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth, "blocking-reader").await;
    let (outsider, _) = helpers::seed_user(&pool, &auth, "blocking-outsider").await;
    let writer_a = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let writer_b = sqlx::postgres::PgPoolOptions::new()
      .max_connections(1)
      .connect_with(pool.connect_options().as_ref().clone())
      .await
      .unwrap();
    let mut jobs = tokio::task::JoinSet::new();
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      helpers::add_workspace_member(&pool, workspace, reader).await;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace)
        .bind(reader)
        )
        .await
        .unwrap();
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth.clone();
      let services = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled(),
      );
      async fn project(
        services: &DatabaseServices,
        owner: Uuid,
        workspace: Uuid,
        title: &str,
      ) -> myoxus_domain::database::DatabaseRecord {
        services
          .definition
          .create_project(
            owner,
            myoxus_application::database::CreateDatabaseProject {
              workspace_id: workspace,
              title: title.into(),
              description: None,
              priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
              complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
              structure_preset: myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,
              default_currency: "EUR".into(),
            },
          )
          .await
          .unwrap()
      }
      let record = project(&services, owner, workspace, "Canonical blockers").await;
      let database = record.database.id;
      let role = |key: &str| {
        record
          .field_roles
          .iter()
          .find(|role| role.role_key == key)
          .unwrap()
          .field_id
      };
      let blocked = role("task.blockedBy");
      let parent = role("task.parent");
      let dependencies = role("task.dependencies");
      let status = role("task.status");
      let mut ids = Vec::new();
      for title in ["A", "B", "C"] {
        ids.push(
          services
            .editing
            .create_row(owner, database, Some(title.into()), vec![])
            .await
            .unwrap()
            .row
            .id,
        );
      }
      let (a, b, c) = (ids[0], ids[1], ids[2]);
      let created = helpers::gql(
        &app,
        session,
        json!({
          "query":"mutation($i:CreateDatabaseRowInput!){createDatabaseRow(input:$i){row{id}}}",
          "variables":{"i":{"databaseId":database,"title":"Dependent D","cells":[
            {"fieldId":blocked,"value":{"relation":[b,c]}},
            {"fieldId":parent,"value":{"relation":[a]}},
            {"fieldId":dependencies,"value":{"relation":[c]}}
          ]}}
        }),
      )
      .await;
      assert!(gql_errors(&created).is_empty(), "{created}");
      let d: Uuid = gql_data(&created, &["createDatabaseRow", "row", "id"])
        .as_str()
        .unwrap()
        .parse()
        .unwrap();
      let dependent_before = serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap();
      // Remove the derived index deliberately: both directions must still read
      // the authoritative Cell, rather than interpreting missing FKs as no link.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_relation_edges WHERE source_row_id=$1 AND source_field_id=$2")
        .bind(d)
        .bind(blocked)
        )
        .await
        .unwrap();
      let query = "query($w:String!,$d:ID!,$r:ID!,$after:String){workspace(id:$w){databaseRow(databaseId:$d,rowId:$r){row{taskBlockedBy(first:1,after:$after){available fieldId retainedRowIds diagnostics rows{rowId state task{rowId title canEdit}} nextCursor} taskBlocks(first:1){available fieldId diagnostics rows{rowId state task{rowId canEdit}} nextCursor}}}}}";
      let mut cursor = None;
      let mut seen = BTreeSet::new();
      let mut first_cursor = None;
      loop {
        let response = helpers::gql(
          &app,
          session,
          json!({"query":query,"variables":{"w":workspace,"d":database,"r":d,"after":cursor}}),
        )
        .await;
        assert!(gql_errors(&response).is_empty(), "{response}");
        let page = gql_data(&response, &["workspace", "databaseRow", "row", "taskBlockedBy"]);
        assert_eq!(page["available"], true);
        assert_eq!(page["fieldId"], blocked.to_string());
        assert_eq!(page["retainedRowIds"], json!([b, c]));
        assert_eq!(page["diagnostics"], json!([]));
        assert_eq!(page["rows"].as_array().unwrap().len(), 1);
        assert_eq!(page["rows"][0]["state"], "Active");
        assert!(seen.insert(page["rows"][0]["rowId"].as_str().unwrap().parse::<Uuid>().unwrap()));
        cursor = page["nextCursor"].as_str().map(str::to_owned);
        if first_cursor.is_none() {
          first_cursor = cursor.clone();
        }
        if cursor.is_none() {
          break;
        }
      }
      assert_eq!(seen, BTreeSet::from([b, c]));
      let inverse = services
        .views
        .task_blocking(owner, database, b, true, Some(10), None)
        .await
        .unwrap();
      assert!(inverse.available);
      assert_eq!(
        inverse.rows.iter().map(|entry| entry.row_id).collect::<Vec<_>>(),
        vec![d]
      );
      assert_eq!(inverse.rows[0].state, DatabaseTaskBlockingState::Active);
      for (row, target) in [(b, c), (c, a)] {
        services
          .editing
          .update_cell_value(
            owner,
            database,
            row,
            blocked,
            DatabaseCellValueData::Relation(vec![target]),
          )
          .await
          .unwrap();
      }
      let complete = match &record.fields.iter().find(|field| field.id == status).unwrap().config {
        DatabaseFieldConfig::Status(config) => config
          .options
          .iter()
          .find(|option| option.group == DatabaseStatusGroup::Complete)
          .unwrap()
          .id
          .clone(),
        _ => panic!("Status"),
      };
      services
        .editing
        .update_cell_value(
          owner,
          database,
          b,
          status,
          DatabaseCellValueData::Status(complete.clone()),
        )
        .await
        .unwrap();
      let closed_inverse = services
        .views
        .task_blocking(owner, database, b, true, Some(10), None)
        .await
        .unwrap();
      assert_eq!(
        closed_inverse.rows[0].state,
        DatabaseTaskBlockingState::Inactive,
        "inverse activity follows the prerequisite, not the still-open dependent"
      );
      let mut status_config = record
        .fields
        .iter()
        .find(|field| field.id == status)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Status(ref mut config) = status_config else {
        panic!("Status")
      };
      let terminal_option = config.options.iter().find(|option| option.id == complete).unwrap().clone();
      services
        .editing
        .update_cell_value(owner, database, c, status, DatabaseCellValueData::Status(terminal_option.id))
        .await
        .unwrap();
      let inactive = services
        .views
        .task_blocking(owner, database, d, false, Some(10), None)
        .await
        .unwrap();
      assert!(
        inactive
          .rows
          .iter()
          .all(|entry| entry.state == DatabaseTaskBlockingState::Inactive)
      );
      // A valid role without a Cell is native unstarted; an unknown persisted
      // option is unresolved. Neither read is allowed to mutate the dependent.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2")
        .bind(c)
        .bind(status)
        )
        .await
        .unwrap();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(b)
        .bind(status)
        .bind(json!("unknown-blocking-status"))
        )
        .await
        .unwrap();
      let damaged = services
        .views
        .task_blocking(owner, database, d, false, Some(10), None)
        .await
        .unwrap();
      assert_eq!(
        damaged.rows.iter().find(|entry| entry.row_id == c).unwrap().state,
        DatabaseTaskBlockingState::Active
      );
      assert_eq!(
        damaged.rows.iter().find(|entry| entry.row_id == b).unwrap().state,
        DatabaseTaskBlockingState::Unavailable
      );
      // Unsupported numeric scalars remain unresolved. A native string option
      // retains its terminal meaning; SQL/JSON null remain unstarted.
      for (raw_status, expected) in [
        (Some(json!(1)), DatabaseTaskBlockingState::Unavailable),
        (Some(json!(complete.clone())), DatabaseTaskBlockingState::Inactive),
        (Some(serde_json::Value::Null), DatabaseTaskBlockingState::Active),
        (None, DatabaseTaskBlockingState::Active),
      ] {
        let changed = execute_catalog_pinned_content_fixture(&pool, sqlx::query(
          "UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2",
        )
        .bind(b)
        .bind(status)
        .bind(raw_status)
        )
        .await
        .unwrap();
        assert_eq!(changed.rows_affected(), 1);
        let outgoing = services
          .views
          .task_blocking(owner, database, d, false, Some(10), None)
          .await
          .unwrap();
        let prerequisite = outgoing.rows.iter().find(|entry| entry.row_id == b).unwrap();
        assert_eq!(prerequisite.state, expected);
        if expected == DatabaseTaskBlockingState::Unavailable {
          assert!(prerequisite.task.as_ref().unwrap().status.is_none());
        }
        let inverse = services
          .views
          .task_blocking(owner, database, b, true, Some(10), None)
          .await
          .unwrap();
        assert!(!inverse.rows.is_empty());
        assert!(inverse.rows.iter().all(|entry| entry.state == expected));
      }
      assert_eq!(
        serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap(),
        dependent_before,
        "blocker and read changes never write dependent status/progress/dates or other Relations"
      );
      services.editing.delete_row(owner, database, b).await.unwrap();
      let trashed = services
        .views
        .task_blocking(owner, database, d, false, Some(10), None)
        .await
        .unwrap();
      assert_eq!(trashed.retained_row_ids, vec![b, c]);
      assert_eq!(
        trashed.rows.iter().find(|entry| entry.row_id == b).unwrap().state,
        DatabaseTaskBlockingState::Unavailable
      );
      assert!(
        trashed
          .rows
          .iter()
          .find(|entry| entry.row_id == b)
          .unwrap()
          .task
          .is_none()
      );
      services.editing.bulk_restore_rows(owner, database, &[b]).await.unwrap();
      let not_started = match &record.fields.iter().find(|field| field.id == status).unwrap().config {
        DatabaseFieldConfig::Status(config) => config
          .options
          .iter()
          .find(|option| option.group == DatabaseStatusGroup::NotStarted)
          .unwrap()
          .id
          .clone(),
        _ => panic!("Status"),
      };
      // Required Status resets through a valid native option; raw null above
      // exercises persisted legacy data rather than a supported clear mutation.
      services
        .editing
        .update_cell_value(
          owner,
          database,
          b,
          status,
          DatabaseCellValueData::Status(not_started),
        )
        .await
        .unwrap();
      let readable = helpers::gql(
        &app,
        reader_session,
        json!({"query":query,"variables":{"w":workspace,"d":database,"r":c}}),
      )
      .await;
      assert!(gql_errors(&readable).is_empty(), "{readable}");
      let read_page = gql_data(&readable, &["workspace", "databaseRow", "row", "taskBlocks"]);
      assert_eq!(read_page["available"], true);
      assert_eq!(read_page["rows"].as_array().unwrap().len(), 1);
      assert_eq!(read_page["rows"][0]["state"], "Active");

      assert!(
        read_page["rows"]
          .as_array()
          .unwrap()
          .iter()
          .all(|entry| entry["task"]["canEdit"] == false)
      );
      let denied = services
        .views
        .task_blocking(outsider, database, d, false, Some(10), None)
        .await
        .unwrap_err();
      assert_eq!(denied.code, "MIX_DATABASE_FORBIDDEN");
      let reader_cursor = services
        .views
        .task_blocking(reader, database, d, false, Some(1), first_cursor.clone())
        .await
        .unwrap_err();
      assert_eq!(reader_cursor.code, "MIX_DATABASE_QUERY_INVALID");
      let reverse_cursor = services
        .views
        .task_blocking(owner, database, d, true, Some(1), first_cursor.clone())
        .await
        .unwrap_err();
      assert_eq!(reverse_cursor.code, "MIX_DATABASE_QUERY_INVALID");
      let foreign_workspace = helpers::create_workspace(&pool, owner).await;
      let foreign_project = project(&services, owner, foreign_workspace, "Private foreign Project").await;
      let foreign = services
        .editing
        .create_row(
          owner,
          foreign_project.database.id,
          Some("Private foreign Task".into()),
          vec![],
        )
        .await
        .unwrap()
        .row
        .id;
      let update = "mutation($i:UpdateDatabaseCellValueInput!){updateDatabaseCellValue(input:$i){editRevision}}";
      let forbidden = helpers::gql(&app, reader_session, json!({"query":update,"variables":{"i":{"databaseId":database,"rowId":d,"fieldId":blocked,"value":{"relation":[a]}}}})).await;
      assert_eq!(
        gql_errors(&forbidden)[0]["extensions"]["code"],
        "MIX_DATABASE_FORBIDDEN"
      );
      for (targets, reason) in [
        (vec![d], "SelfBlockedBy"),
        (vec![b, b], "DuplicateTargets"),
        (vec![foreign], "ForeignDatabase"),
        (vec![d, a], "SelfBlockedBy"),
      ] {
        let result = helpers::gql(&app, session, json!({"query":update,"variables":{"i":{"databaseId":database,"rowId":d,"fieldId":blocked,"value":{"relation":targets},"force":true}}})).await;
        assert_eq!(
          gql_errors(&result)[0]["extensions"]["code"],
          "MIX_DATABASE_TASK_RELATION_INVALID",
          "{result}"
        );
        assert_eq!(gql_errors(&result)[0]["extensions"]["reason"], reason, "{result}");
      }
      let stale = helpers::gql(&app, session, json!({"query":update,"variables":{"i":{"databaseId":database,"rowId":d,"fieldId":blocked,"value":{"relation":[b,c]},"expectedEditRevision":0}}})).await;
      assert_eq!(
        gql_errors(&stale)[0]["extensions"]["code"],
        "MIX_DATABASE_CELL_CONFLICT"
      );
      let d_before = serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap();
      let a_before = serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap();
      let rollback = helpers::gql(&app, session, json!({
                      "query":"mutation($i:BulkApplyDatabaseCellPatchesInput!){bulkApplyDatabaseCellPatches(input:$i){transactionCommitted}}",
                      "variables":{"i":{"databaseId":database,"force":true,"patches":[
                        {"rowId":d,"cells":[{"fieldId":status,"value":{"status":complete}}]},
                        {"rowId":a,"cells":[{"fieldId":blocked,"value":{"relation":[d]}}]}
                      ]}}
                    })).await;
      assert_eq!(gql_errors(&rollback)[0]["extensions"]["reason"], "Cycle", "{rollback}");
      assert_eq!(serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap(), d_before);
      assert_eq!(serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap(), a_before);
      let new_self = Uuid::new_v4();
      let count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1")
        .bind(database)
        .fetch_one(&pool)
        .await
        .unwrap();
      let invalid_create = repo
        .create_row(
          database,
          new_self,
          DatabaseRowKind::Task,
          "Rejected initial self".into(),
          owner,
          vec![myoxus_domain::database::DatabaseCellValue {
            row_id: new_self,
            field_id: blocked,
            field_type: DatabaseFieldType::Relation,
            value: DatabaseCellValueData::Relation(vec![new_self]),
            updated_by: Some(owner),
            edit_revision: 1,
            updated_at: Utc::now(),
          }],
          Default::default(),
        )
        .await
        .unwrap_err();
      assert!(matches!(invalid_create, RepositoryError::Validation(ref message)
                      if DatabaseTaskRelationReason::from_validation_message(message) == Some(DatabaseTaskRelationReason::SelfBlockedBy)));
      assert!(repo.get_row(new_self).await.unwrap().is_none());
      let count_after: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_database_rows WHERE database_id=$1")
        .bind(database)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(
        count_after, count_before,
        "native initial Cells and Row publish atomically"
      );
      let duplicate_native = repo
        .update_cell_value(
          d,
          blocked,
          DatabaseCellValueData::Relation(vec![b, b]),
          owner,
          Default::default(),
          None,
        )
        .await
        .unwrap_err();
      assert!(
        matches!(duplicate_native, RepositoryError::Validation(ref message) if DatabaseTaskRelationReason::from_validation_message(message) == Some(DatabaseTaskRelationReason::DuplicateTargets))
      );
      assert_eq!(serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap(), d_before);
      let foreign_native = repo
        .update_cell_value(
          d,
          blocked,
          DatabaseCellValueData::Relation(vec![foreign]),
          owner,
          Default::default(),
          None,
        )
        .await
        .unwrap_err();
      assert!(matches!(foreign_native, RepositoryError::Validation(ref message)
                  if DatabaseTaskRelationReason::from_validation_message(message) == Some(DatabaseTaskRelationReason::ForeignDatabase)));
      assert_eq!(serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap(), d_before);
      let before_bulk_b = serde_json::to_value(repo.get_row(b).await.unwrap()).unwrap();
      let before_bulk_a = serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap();
      let self_bulk = repo
        .bulk_set_cell_value(
          &[b, a],
          blocked,
          DatabaseCellValueData::Relation(vec![a]),
          owner,
          &HashMap::new(),
          true,
          vec![],
          Default::default(),
        )
        .await
        .unwrap_err();
      assert!(matches!(self_bulk, RepositoryError::Validation(ref message)
                  if DatabaseTaskRelationReason::from_validation_message(message) == Some(DatabaseTaskRelationReason::SelfBlockedBy)));
      assert_eq!(
        serde_json::to_value(repo.get_row(b).await.unwrap()).unwrap(),
        before_bulk_b
      );
      assert_eq!(
        serde_json::to_value(repo.get_row(a).await.unwrap()).unwrap(),
        before_bulk_a
      );
      // Retained invalid IDs are never resolved into foreign metadata and can
      // be removed in subsets even when the FK index cannot represent them.
      let missing = Uuid::new_v4();
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(d)
        .bind(blocked)
        .bind(json!([d, foreign, missing]))
        )
        .await
        .unwrap();
      let legacy = services
        .views
        .task_blocking(reader, database, d, false, Some(10), None)
        .await
        .unwrap();
      assert_eq!(legacy.retained_row_ids, vec![d, foreign, missing]);
      assert_eq!(legacy.rows.len(), 3);
      assert_eq!(
        legacy.rows.iter().map(|entry| entry.row_id).collect::<BTreeSet<_>>(),
        BTreeSet::from([d, foreign, missing])
      );
      assert!(
        legacy
          .rows
          .iter()
          .all(|entry| entry.state == DatabaseTaskBlockingState::Unavailable)
      );

      assert!(legacy.diagnostics.contains(&DatabaseTaskRelationReason::SelfBlockedBy));
      assert!(
        legacy
          .diagnostics
          .contains(&DatabaseTaskRelationReason::ForeignDatabase)
      );
      assert!(
        legacy
          .rows
          .iter()
          .filter(|entry| entry.row_id != d)
          .all(|entry| entry.task.is_none() && entry.state == DatabaseTaskBlockingState::Unavailable)
      );
      repo
        .update_row_title(d, "Unrelated legacy title edit".into(), owner, Default::default())
        .await
        .unwrap();
      services
        .editing
        .update_cell_value(
          owner,
          database,
          d,
          blocked,
          DatabaseCellValueData::Relation(vec![foreign, missing]),
        )
        .await
        .unwrap();
      services
        .editing
        .clear_cell_value(owner, database, d, blocked)
        .await
        .unwrap();
      for row in [a, b, c] {
        repo
          .clear_cell_value(row, blocked, owner, Default::default())
          .await
          .unwrap();
      }
      let untouched = repo.get_row(d).await.unwrap().unwrap();
      assert_eq!(
        untouched
          .cells
          .iter()
          .find(|cell| cell.field_id == parent)
          .unwrap()
          .value,
        DatabaseCellValueData::Relation(vec![a])
      );
      assert_eq!(
        untouched
          .cells
          .iter()
          .find(|cell| cell.field_id == dependencies)
          .unwrap()
          .value,
        DatabaseCellValueData::Relation(vec![c])
      );
      // Both admitted native writers reach the same real fence. PostgreSQL can
      // report the second waiter through a soft queue blocker, so follow only
      // these two backend chains to the owned barrier transaction.
      let pid_a: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_a)
        .await
        .unwrap();
      let pid_b: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_b)
        .await
        .unwrap();
      let mut barrier = pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_databases WHERE id=$1 FOR NO KEY UPDATE")
        .bind(database)
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      let barrier_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&mut *barrier)
        .await
        .unwrap();
      for (writer, row, target) in [(writer_a.clone(), a, b), (writer_b.clone(), b, a)] {
        jobs.spawn(async move {
          PgDatabaseRepository::new(writer, crate::helpers::database_starter_catalog())
            .update_cell_value(
              row,
              blocked,
              DatabaseCellValueData::Relation(vec![target]),
              owner,
              DatabaseEditPrecondition::new(Some(0), true),
              None,
            )
            .await
            .map(|_| ())
        });
      }
      tokio::time::timeout(std::time::Duration::from_secs(5), async {
                      loop {
                        let blocked_writers: i64 = sqlx::query_scalar(r#"
                          WITH RECURSIVE waits(writer, blocker) AS (
                            SELECT activity.pid, blockers.pid FROM pg_stat_activity activity
                            CROSS JOIN LATERAL unnest(pg_blocking_pids(activity.pid)) blockers(pid)
                            WHERE activity.pid=ANY($1) AND activity.wait_event_type='Lock'
                              AND activity.query LIKE '%SELECT id FROM workspace_databases%' AND activity.query LIKE '%FOR NO KEY UPDATE%'
                            UNION
                            SELECT waits.writer, blockers.pid FROM waits
                            CROSS JOIN LATERAL unnest(pg_blocking_pids(waits.blocker)) blockers(pid) WHERE waits.blocker=ANY($1)
                          ) SELECT count(DISTINCT writer) FROM waits WHERE blocker=$2
                        "#).bind(vec![pid_a,pid_b]).bind(barrier_pid).fetch_one(&pool).await.unwrap();
                        if blocked_writers == 2 { break; }
                        tokio::task::yield_now().await;
                      }
                    }).await.expect("both native blocker writers reach Database admission");
      barrier.commit().await.unwrap();
      let outcomes = tokio::time::timeout(std::time::Duration::from_secs(5), async {
        let mut outcomes = vec![];
        while let Some(result) = jobs.join_next().await {
          outcomes.push(result.unwrap());
        }
        outcomes
      })
      .await
      .expect("competing blocker writers finish without deadlock");
      assert_eq!(
        outcomes.iter().filter(|result| result.is_ok()).count(),
        1,
        "{outcomes:?}"
      );
      assert!(outcomes.iter().any(|result| matches!(result,Err(RepositoryError::Validation(message)) if DatabaseTaskRelationReason::from_validation_message(message)==Some(DatabaseTaskRelationReason::Cycle))),"{outcomes:?}");
      let protected_before=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET name=name || ' changed' WHERE id=$1").bind(blocked)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1").bind(database)).await.is_err());
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),protected_before);
    })
    .catch_unwind()
    .await;
    jobs.abort_all();
    while jobs.join_next().await.is_some() {}
    writer_a.close().await;
    writer_b.close().await;
    helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}

#[test]
fn database_workspace_tasks_blocker_counts_filter_before_pagination() {
  helpers::block_on_large_stack("workspace-task-blocker-counts", || async {
    use myoxus_domain::database::{DatabaseProjectStructurePreset, DatabaseStatusGroup};
    let (app, pool, auth) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "blocker-count-owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth, "blocker-count-reader").await;
    let (outsider, outsider_session) = helpers::seed_user(&pool, &auth, "blocker-count-outsider").await;
    let body = AssertUnwindSafe(async {
      let workspace = helpers::create_workspace(&pool, owner).await;
      helpers::add_workspace_member(&pool, workspace, reader).await;
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
        .bind(workspace)
        .bind(reader)
        )
        .await
        .unwrap();
      let repo = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let permissions: Arc<dyn AuthStore> = auth.clone();
      let services = DatabaseServices::new(
        repo.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(permissions)),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(),
        myoxus_application::database::DatabaseServiceDependencies::disabled(),
      );
      let record = services
        .definition
        .create_project(
          owner,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: workspace,
            title: "Blocker count Project".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap();
      let database = record.database.id;
      let role = |key: &str| {
        record
          .field_roles
          .iter()
          .find(|role| role.role_key == key)
          .unwrap()
          .field_id
      };
      let blocked = role("task.blockedBy");
      let status = role("task.status");
      let mut config = record
        .fields
        .iter()
        .find(|field| field.id == status)
        .unwrap()
        .config
        .clone();
      let DatabaseFieldConfig::Status(ref mut options) = config else {
        panic!("Status")
      };
      let complete = options
        .options
        .iter()
        .find(|option| option.group == DatabaseStatusGroup::Complete)
        .unwrap()
        .id
        .clone();
      let open = options
        .options
        .iter()
        .find(|option| option.group == DatabaseStatusGroup::NotStarted)
        .unwrap()
        .id
        .clone();
      let p = services
        .editing
        .create_row(owner, database, Some("Prerequisite P".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      let q = services
        .editing
        .create_row(owner, database, Some("Prerequisite Q".into()), vec![])
        .await
        .unwrap()
        .row
        .id;
      // Q is after a live P in the native UUID keyset, so malformed Q must
      // reject a matching first:1 query even when Q itself is outside its page.
      let (p, q) = if p < q { (p, q) } else { (q, p) };
      for (row, title) in [(p, "Prerequisite P"), (q, "Prerequisite Q")] {
        repo
          .update_row_title(row, title.into(), owner, Default::default())
          .await
          .unwrap();
      }
      let d = services
        .editing
        .create_row(
          owner,
          database,
          Some("Dependent D".into()),
          vec![(blocked, DatabaseCellValueData::Relation(vec![p, q]))],
        )
        .await
        .unwrap()
        .row
        .id;
      let e = services
        .editing
        .create_row(
          owner,
          database,
          Some("Dependent E".into()),
          vec![(blocked, DatabaseCellValueData::Relation(vec![p]))],
        )
        .await
        .unwrap()
        .row
        .id;
      services
        .editing
        .create_row(owner, database, Some("Unblocked control".into()), vec![])
        .await
        .unwrap();
      let dependent_before = serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap();
      let second_before = serde_json::to_value(repo.get_row(e).await.unwrap()).unwrap();
      // Remove the derived index: cockpit membership/counts must use Cells.
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_relation_edges WHERE source_row_id=ANY($1)")
        .bind(vec![d, e])
        )
        .await
        .unwrap();
      let query = "query($w:String!,$i:DatabaseTasksInput!,$first:Int,$after:String){workspace(id:$w){databaseTasks(input:$i,first:$first,after:$after){totalCount nextCursor rows{rowId title canEdit status{id group} blockers{available activeCount unresolvedCount diagnostics}}}}}";
      let input = json!({"scope":"All","timeZone":"UTC","blockedOnly":true});
      let first = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":input,"first":1}}),
      )
      .await;
      assert!(gql_errors(&first).is_empty(), "{first}");
      let first = gql_data(&first, &["workspace", "databaseTasks"]);
      assert_eq!(first["totalCount"], 2, "Blocked is applied before both count and page");
      assert_eq!(first["rows"].as_array().unwrap().len(), 1);
      let cursor = first["nextCursor"].as_str().unwrap();
      let next = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":input,"first":1,"after":cursor}}),
      )
      .await;
      assert!(gql_errors(&next).is_empty(), "{next}");
      let next = gql_data(&next, &["workspace", "databaseTasks"]);
      assert_eq!(next["totalCount"], 2);
      assert!(next["nextCursor"].is_null());
      let actual: BTreeSet<Uuid> = [first, next]
        .into_iter()
        .map(|page| page["rows"][0]["rowId"].as_str().unwrap().parse().unwrap())
        .collect();
      assert_eq!(actual, BTreeSet::from([d, e]));
      for (page_id, expected) in [(d, 2), (e, 1)] {
        let page = [first, next]
          .into_iter()
          .find(|page| page["rows"][0]["rowId"] == page_id.to_string())
          .unwrap();
        assert_eq!(
          page["rows"][0]["blockers"],
          json!({"available":true,"activeCount":expected,"unresolvedCount":0,"diagnostics":[]})
        );
      }
      let changed_filter = helpers::gql(&app, session, json!({"query":query,"variables":{"w":workspace,"i":{"scope":"All","timeZone":"UTC","blockedOnly":false},"after":cursor}})).await;
      assert_eq!(
        gql_errors(&changed_filter)[0]["extensions"]["code"],
        "MIX_DATABASE_QUERY_INVALID"
      );
      let empty = helpers::gql(&app, session, json!({"query":query,"variables":{"w":workspace,"i":{"scope":"All","timeZone":"UTC","search":"Unblocked control"}}})).await;
      assert!(gql_errors(&empty).is_empty(), "{empty}");
      assert_eq!(
        gql_data(&empty, &["workspace", "databaseTasks"])["rows"][0]["blockers"],
        json!({"available":true,"activeCount":0,"unresolvedCount":0,"diagnostics":[]})
      );
      let dependent_input = json!({"scope":"All","timeZone":"UTC","search":"Dependent D"});
      // Complete/reopen changes counts without touching dependent state or dates.
      for (row, value, expected_total, expected_active) in [
        (p, complete.clone(), 1, 1),
        (q, complete.clone(), 0, 0),
        (q, complete.clone(), 0, 0),
        (p, open.clone(), 2, 1),
      ] {
        services
          .editing
          .update_cell_value(owner, database, row, status, DatabaseCellValueData::Status(value))
          .await
          .unwrap();
        let response = helpers::gql(
          &app,
          session,
          json!({"query":query,"variables":{"w":workspace,"i":input,"first":1}}),
        )
        .await;
        assert!(gql_errors(&response).is_empty(), "{response}");
        assert_eq!(
          gql_data(&response, &["workspace", "databaseTasks"])["totalCount"],
          expected_total
        );
        let dependent = helpers::gql(
          &app,
          session,
          json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
        )
        .await;
        assert!(gql_errors(&dependent).is_empty(), "{dependent}");
        assert_eq!(
          gql_data(&dependent, &["workspace", "databaseTasks"])["rows"][0]["blockers"]["activeCount"],
          expected_active
        );
      }
      services.editing.delete_row(owner, database, q).await.unwrap();
      let trashed = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
      )
      .await;
      assert!(gql_errors(&trashed).is_empty(), "{trashed}");
      assert_eq!(
        gql_data(&trashed, &["workspace", "databaseTasks"])["rows"][0]["blockers"],
        json!({"available":true,"activeCount":1,"unresolvedCount":1,"diagnostics":["UnavailableTarget"]})
      );
      services
        .editing
        .update_cell_value(
          owner,
          database,
          p,
          status,
          DatabaseCellValueData::Status(complete.clone()),
        )
        .await
        .unwrap();
      let only_unresolved = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":input}}),
      )
      .await;
      assert!(gql_errors(&only_unresolved).is_empty(), "{only_unresolved}");
      assert_eq!(
        gql_data(&only_unresolved, &["workspace", "databaseTasks"])["totalCount"],
        0,
        "unresolved alone is not a known active blocker"
      );
      services.editing.bulk_restore_rows(owner, database, &[q]).await.unwrap();
      services
        .editing
        .update_cell_value(owner, database, p, status, DatabaseCellValueData::Status(open.clone()))
        .await
        .unwrap();
      // A malformed excluded prerequisite is unresolved; a matching malformed
      // summary still fails the existing query contract before pagination.
      for (raw, active, unresolved) in [
        (Some(json!("unknown-status")), 1, 1),
        (Some(json!(1)), 1, 1),
        (Some(json!(complete.clone())), 1, 0),
        (Some(Value::Null), 2, 0),
        (None, 2, 0),
      ] {
        assert_eq!(
          execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
            .bind(q)
            .bind(status)
            .bind(raw.clone())
            )
            .await
            .unwrap()
            .rows_affected(),
          1
        );
        let response = helpers::gql(
          &app,
          session,
          json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
        )
        .await;
        assert!(gql_errors(&response).is_empty(), "{response}");
        let counts = &gql_data(&response, &["workspace", "databaseTasks"])["rows"][0]["blockers"];
        assert_eq!(counts["available"], true);
        assert_eq!(counts["activeCount"], active);
        assert_eq!(counts["unresolvedCount"], unresolved);
        if raw == Some(json!("unknown-status")) || raw == Some(json!(1)) {
          // Unsupported scalar or unknown option remains unresolved in its
          // ordinary open partition; it cannot acquire a native Closed state.
          let lifecycle = "Open";
          for search in [Some("Prerequisite Q"), Some("Prerequisite"), None] {
            let invalid = helpers::gql(&app, session, json!({"query":query,"variables":{"w":workspace,"i":{"scope":"All","timeZone":"UTC","search":search,"lifecycle":lifecycle},"first":1}})).await;
            assert_eq!(
              gql_errors(&invalid)[0]["extensions"]["code"],
              "MIX_DATABASE_TASK_UNAVAILABLE"
            );
          }
        } else if raw == Some(json!(complete.clone())) {
          for lifecycle in ["Closed", "All"] {
            let completed = helpers::gql(&app, session, json!({"query":query,"variables":{"w":workspace,"i":{"scope":"All","timeZone":"UTC","search":"Prerequisite Q","lifecycle":lifecycle}}})).await;
            assert!(gql_errors(&completed).is_empty(), "{completed}");
            let page = gql_data(&completed, &["workspace", "databaseTasks"]);
            assert_eq!(page["totalCount"], 1, "completed Task under {lifecycle}");
            assert_eq!(page["rows"][0]["status"], json!({"id":complete.clone(),"group":"Complete"}));
          }
        }
      }
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("DELETE FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2")
        .bind(q)
        .bind(status)
        )
        .await
        .unwrap();
      let missing_cell = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
      )
      .await;
      assert!(gql_errors(&missing_cell).is_empty(), "{missing_cell}");
      assert_eq!(
        gql_data(&missing_cell, &["workspace", "databaseTasks"])["rows"][0]["blockers"]["activeCount"],
        2
      );
      services
        .editing
        .update_cell_value(owner, database, q, status, DatabaseCellValueData::Status(complete))
        .await
        .unwrap();
      services
        .editing
        .update_cell_value(owner, database, p, status, DatabaseCellValueData::Status(open))
        .await
        .unwrap();
      let foreign_workspace = helpers::create_workspace(&pool, outsider).await;
      let foreign_database = services
        .definition
        .create_project(
          outsider,
          myoxus_application::database::CreateDatabaseProject {
            workspace_id: foreign_workspace,
            title: "Private blocker Project".into(),
            description: None,
            priority_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            complexity_preset: myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
            structure_preset: DatabaseProjectStructurePreset::TasksOnly,
            default_currency: "EUR".into(),
          },
        )
        .await
        .unwrap()
        .database
        .id;
      let foreign = services
        .editing
        .create_row(
          outsider,
          foreign_database,
          Some("Secret foreign prerequisite".into()),
          vec![],
        )
        .await
        .unwrap()
        .row
        .id;
      let missing = Uuid::new_v4();
      let legacy = json!([foreign, missing, d, p.to_string().to_uppercase(), p]);
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(d)
        .bind(blocked)
        .bind(legacy)
        )
        .await
        .unwrap();
      let legacy = helpers::gql(
        &app,
        reader_session,
        json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
      )
      .await;
      assert!(gql_errors(&legacy).is_empty(), "{legacy}");
      assert!(!legacy.to_string().contains("Secret foreign"));
      let dependent = &gql_data(&legacy, &["workspace", "databaseTasks"])["rows"][0];
      assert_eq!(dependent["canEdit"], false);
      assert_eq!(dependent["blockers"]["activeCount"], 1);
      assert_eq!(dependent["blockers"]["unresolvedCount"], 3);
      for reason in ["SelfBlockedBy", "DuplicateTargets", "UnavailableTarget"] {
        assert!(
          dependent["blockers"]["diagnostics"]
            .as_array()
            .unwrap()
            .contains(&json!(reason))
        );
      }
      // Accepted UUID wrappers identify one prerequisite, without normalizing
      // stored Cells; PostgreSQL-only whitespace/extra hyphens remain malformed.
      for representation in [
        p.to_string(),
        format!("urn:uuid:{p}"),
        p.simple().to_string(),
        format!("{{{p}}}"),
        p.to_string().to_uppercase(),
      ] {
        let raw = json!([representation]);
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(d)
          .bind(blocked)
          .bind(raw.clone())
          )
          .await
          .unwrap();
        let outgoing = services
          .views
          .task_blocking(owner, database, d, false, Some(10), None)
          .await
          .unwrap();
        assert!(outgoing.available);
        assert_eq!(outgoing.retained_row_ids, vec![p]);
        let mut after = None;
        let mut dependents = BTreeSet::new();
        loop {
          let inverse = services
            .views
            .task_blocking(owner, database, p, true, Some(1), after)
            .await
            .unwrap();
          assert!(inverse.available);
          assert_eq!(inverse.rows.len(), 1);
          assert_eq!(
            inverse.rows[0].state,
            myoxus_domain::database::DatabaseTaskBlockingState::Active
          );
          assert!(
            dependents.insert(inverse.rows[0].row_id),
            "inverse pages cannot repeat a dependent"
          );
          after = inverse.next_cursor;
          if after.is_none() {
            break;
          }
        }
        assert_eq!(
          dependents,
          BTreeSet::from([d, e]),
          "inverse membership uses UUID identity, not its stored spelling"
        );
        assert_eq!(
          sqlx::query_scalar::<_, Value>(
            "SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2"
          )
          .bind(d)
          .bind(blocked)
          .fetch_one(&pool)
          .await
          .unwrap(),
          raw,
          "canonical reads do not normalize stored UUIDs"
        );
      }
      let accepted = json!([
        format!("urn:uuid:{p}"),
        p.simple().to_string(),
        format!("{{{p}}}"),
        p.to_string().to_uppercase()
      ]);
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(d)
        .bind(blocked)
        .bind(accepted)
        )
        .await
        .unwrap();
      let accepted = helpers::gql(
        &app,
        session,
        json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
      )
      .await;
      assert!(gql_errors(&accepted).is_empty(), "{accepted}");
      assert_eq!(
        gql_data(&accepted, &["workspace", "databaseTasks"])["rows"][0]["blockers"],
        json!({"available":true,"activeCount":1,"unresolvedCount":0,"diagnostics":["DuplicateTargets"]})
      );
      for malformed in [
        json!([format!(" {p} ")]),
        json!([p.to_string().replacen('-', "--", 1)]),
        Value::Null,
        json!([1]),
        json!([p, 1]),
        json!(["not-a-uuid", p]),
      ] {
        execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
          .bind(d)
          .bind(blocked)
          .bind(malformed.clone())
          )
          .await
          .unwrap();
        let response = helpers::gql(
          &app,
          session,
          json!({"query":query,"variables":{"w":workspace,"i":dependent_input}}),
        )
        .await;
        assert!(gql_errors(&response).is_empty(), "{response}");
        assert_eq!(
          gql_data(&response, &["workspace", "databaseTasks"])["rows"][0]["blockers"],
          json!({"available":false,"activeCount":null,"unresolvedCount":null,"diagnostics":["IncompatibleRoleConfiguration"]})
        );
        assert!(
          !services
            .views
            .task_blocking(owner, database, d, false, Some(10), None)
            .await
            .unwrap()
            .available,
          "cockpit and native detail must agree on the Cell codec"
        );
        let inverse = services
          .views
          .task_blocking(owner, database, p, true, Some(10), None)
          .await
          .unwrap();
        assert_eq!(
          inverse.rows.iter().map(|entry| entry.row_id).collect::<Vec<_>>(),
          vec![e],
          "a malformed Cell contributes no inverse edge, including when another member is the valid prerequisite"
        );
        assert_eq!(
          sqlx::query_scalar::<_, Value>(
            "SELECT value_json FROM workspace_database_cell_values WHERE row_id=$1 AND field_id=$2"
          )
          .bind(d)
          .bind(blocked)
          .fetch_one(&pool)
          .await
          .unwrap(),
          malformed,
          "unavailable reads do not repair the source Cell"
        );
      }
      execute_catalog_pinned_content_fixture(&pool, sqlx::query("UPDATE workspace_database_cell_values SET value_json=$3 WHERE row_id=$1 AND field_id=$2")
        .bind(d)
        .bind(blocked)
        .bind(json!([p, q]))
        )
        .await
        .unwrap();
      assert_eq!(
        serde_json::to_value(repo.get_row(d).await.unwrap()).unwrap(),
        dependent_before
      );
      assert_eq!(
        serde_json::to_value(repo.get_row(e).await.unwrap()).unwrap(),
        second_before
      );
      let denied = helpers::gql(
        &app,
        outsider_session,
        json!({"query":query,"variables":{"w":workspace,"i":input}}),
      )
      .await;
      assert_eq!(gql_errors(&denied)[0]["extensions"]["code"], "FORBIDDEN");
      assert!(denied["data"].is_null() || denied["data"]["workspace"].is_null());
      let detail = helpers::gql(&app, session, json!({
                "query":"query($w:String!,$d:ID!,$r:ID!){workspace(id:$w){databaseRow(databaseId:$d,rowId:$r){row{taskBlockedBy{rows{task{blockers{available}}}}}}}}",
                "variables":{"w":workspace,"d":database,"r":d}
              })).await;
      assert!(gql_errors(&detail).is_empty(), "{detail}");
      let entries = gql_data(&detail, &["workspace", "databaseRow", "row", "taskBlockedBy", "rows"])
        .as_array()
        .unwrap();
      assert_eq!(entries.len(), 2);
      assert!(
        entries.iter().all(|entry| entry["task"]["blockers"].is_null()),
        "unchanged Summary producers do not claim projected counts"
      );
      let protected_before=serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap();
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("UPDATE workspace_database_fields SET name=name || ' changed' WHERE id=$1").bind(blocked)).await.is_err());
      assert!(execute_catalog_pinned_content_fixture(&pool,sqlx::query("DELETE FROM database_field_roles WHERE database_id=$1").bind(database)).await.is_err());
      assert_eq!(serde_json::to_value(repo.get_database(database).await.unwrap()).unwrap(),protected_before);
    })
    .catch_unwind()
    .await;
    helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
    if let Err(error) = body {
      resume_unwind(error);
    }
  });
}
