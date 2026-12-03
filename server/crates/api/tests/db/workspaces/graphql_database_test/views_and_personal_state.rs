// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database extended views, saved view queries, personal state, and inventory tests.

use super::*;

#[test]
fn database_extended_views_roundtrip_and_validate_p9g_config() {
  helpers::block_on_large_stack("p9g-extended-views", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "workspace-db-p9g-owner").await;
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
            "title": "P9G Views",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let record = gql_data(&created, &["createDatabase"]);
    let database_id = record["database"]["id"].as_str().expect("database id");
    let title_field_id = record["fields"][0]["id"].as_str().expect("title field id");

    let date_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Due",
            "fieldType": "Date",
            "config": { "date": { "includeTime": false } }
          }
        }
      }),
    )
    .await;
    let date_field_id = gql_data(&date_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("date field id");

    let text_field = helpers::gql(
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
            "name": "Summary",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } }
          }
        }
      }),
    )
    .await;
    let text_field_id = gql_data(&text_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("text field id");

    let select_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateSelectField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id fieldType }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Bucket",
            "fieldType": "Select",
            "config": {
              "select": {
                "options": [
                  { "id": "bucket.a", "name": "A", "position": 0, "colorRole": "database.select.a" },
                  { "id": "bucket.b", "name": "B", "position": 1, "colorRole": "database.select.b" }
                ]
              }
            }
          }
        }
      }),
    )
    .await;
    let select_field_id = gql_data(&select_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("select field id");

    let create_view_mutation = r#"
    mutation CreateView($input: CreateDatabaseViewInput!) {
      createDatabaseView(input: $input) {
        id
        name
        viewKind
        config {
          kind
          list {
            titleFieldId
            visibleFieldIds
            density
            showFieldLabels
            sort { fieldId direction }
            filter { fieldId operator value { kind value } }
            group { fieldId descending showEmptyGroups }
            subgroup { fieldId descending showEmptyGroups }
          }
          gallery {
            titleFieldId
            visibleFieldIds
            coverFieldId
            cardDensity
            showEmptyCover
          }
          calendar {
            titleFieldId
            dateFieldId
            visibleFieldIds
            dateMode
            initialRange
          }
          timeline {
            titleFieldId
            startFieldId
            endFieldId
            visibleFieldIds
            groupBy
            order
            zoom
          }
        }
      }
    }
  "#;

    let list = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "List",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, text_field_id],
                "density": "Comfortable",
                "showFieldLabels": false,
                "sort": [{ "fieldId": text_field_id, "direction": "Asc" }],
                "filter": [{ "fieldId": text_field_id, "operator": "Contains", "value": { "text": "alpha" } }],
                "group": { "fieldId": date_field_id, "descending": false, "showEmptyGroups": true },
                "subgroup": { "fieldId": select_field_id, "descending": true, "showEmptyGroups": false }
              }
            }
          }
        }
      }),
    )
    .await;
    let list = gql_data(&list, &["createDatabaseView"]);
    assert_eq!(list["viewKind"], "List");
    assert_eq!(list["config"]["kind"], "List");
    assert_eq!(list["config"]["list"]["density"], "Comfortable");
    assert_eq!(list["config"]["list"]["showFieldLabels"], false);
    assert_eq!(list["config"]["list"]["group"]["fieldId"], date_field_id);
    assert_eq!(list["config"]["list"]["group"]["showEmptyGroups"], true);
    assert_eq!(list["config"]["list"]["subgroup"]["fieldId"], select_field_id);
    assert_eq!(list["config"]["list"]["subgroup"]["descending"], true);

    let invalid_subgroup = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Invalid subgroup",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, text_field_id],
                "subgroup": { "fieldId": select_field_id }
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_subgroup["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_VIEW_CONFIG_INVALID"
    );

    let invalid_filter = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Invalid text filter",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, text_field_id],
                "sort": [],
                "filter": [{ "fieldId": text_field_id, "operator": "Greater", "value": { "number": 5 } }]
              }
            }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_filter["errors"][0]["extensions"]["code"], "MIX_DATABASE_VIEW_CONFIG_INVALID",
      "GraphQL view validation must reject operator/type pairs before clients can persist unusable filters"
    );

    let gallery = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Gallery",
            "viewKind": "Gallery",
            "config": {
              "gallery": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, text_field_id],
                "cardDensity": "Large",
                "showEmptyCover": true
              }
            }
          }
        }
      }),
    )
    .await;
    let gallery = gql_data(&gallery, &["createDatabaseView"]);
    assert_eq!(gallery["viewKind"], "Gallery");
    assert!(gallery["config"]["gallery"]["coverFieldId"].is_null());
    assert_eq!(gallery["config"]["gallery"]["cardDensity"], "Large");

    let calendar = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Calendar",
            "viewKind": "Calendar",
            "config": {
              "calendar": {
                "titleFieldId": title_field_id,
                "dateFieldId": date_field_id,
                "visibleFieldIds": [title_field_id, date_field_id],
                "dateMode": "Month",
                "initialRange": "CurrentMonth"
              }
            }
          }
        }
      }),
    )
    .await;
    let calendar = gql_data(&calendar, &["createDatabaseView"]);
    assert_eq!(calendar["viewKind"], "Calendar");
    assert_eq!(calendar["config"]["calendar"]["dateFieldId"], date_field_id);
    assert_eq!(calendar["config"]["calendar"]["initialRange"], "CurrentMonth");

    let timeline = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Timeline",
            "viewKind": "Timeline",
            "config": {
              "timeline": {
                "titleFieldId": title_field_id,
                "startFieldId": date_field_id,
                "endFieldId": null,
                "visibleFieldIds": [title_field_id, date_field_id, text_field_id],
                "groupBy": "Week",
                "order": "Desc",
                "zoom": "Week"
              }
            }
          }
        }
      }),
    )
    .await;
    let timeline = gql_data(&timeline, &["createDatabaseView"]);
    assert_eq!(timeline["viewKind"], "Timeline");
    assert_eq!(timeline["config"]["timeline"]["groupBy"], "Week");
    assert_eq!(timeline["config"]["timeline"]["order"], "Desc");

    let invalid_calendar = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Invalid Calendar",
            "viewKind": "Calendar",
            "config": { "calendar": { "titleFieldId": title_field_id, "dateFieldId": text_field_id } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_calendar["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_VIEW_DATE_FIELD_REQUIRED"
    );

    let invalid_gallery = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": create_view_mutation,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Invalid Gallery",
            "viewKind": "Gallery",
            "config": { "gallery": { "titleFieldId": title_field_id, "coverFieldId": text_field_id } }
          }
        }
      }),
    )
    .await;
    assert_eq!(
      invalid_gallery["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_VIEW_COVER_FIELD_INVALID"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn database_rows_apply_saved_view_filter_sort_and_pagination() {
  helpers::block_on_large_stack("database-view-query", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "database-view-query-owner").await;
    let body = AssertUnwindSafe(async {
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
            "title": "Server Query Views",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let record = gql_data(&created, &["createDatabase"]);
    let database_id = record["database"]["id"].as_str().expect("database id");
    let title_field_id = record["fields"][0]["id"].as_str().expect("title field id");

    let summary_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Summary",
            "fieldType": "Text",
            "config": { "text": { "multiline": false } }
          }
        }
      }),
    )
    .await;
    let summary_field_id = gql_data(&summary_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("summary field id");

    let rank_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Rank",
            "fieldType": "Number",
            "config": { "number": {} }
          }
        }
      }),
    )
    .await;
    let rank_field_id = gql_data(&rank_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("rank field id");

    let assignee_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Assignees",
            "fieldType": "Users",
            "config": { "users": { "minCount": 0, "maxCount": 3 } }
          }
        }
      }),
    )
    .await;
    let assignee_field_id = gql_data(&assignee_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("assignee field id");

    let bucket_field = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateField($input: CreateDatabaseFieldInput!) {
          createDatabaseField(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Bucket",
            "fieldType": "Select",
            "config": {
              "select": {
                "options": [
                  { "id": "BucketA", "name": "Bucket A", "position": 0, "colorRole": "database.select.a" },
                  { "id": "BucketB", "name": "Bucket B", "position": 1, "colorRole": "database.select.b" }
                ]
              }
            }
          }
        }
      }),
    )
    .await;
    let bucket_field_id = gql_data(&bucket_field, &["createDatabaseField"])["id"]
      .as_str()
      .expect("bucket field id");

    let view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateView($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Release work",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, summary_field_id, rank_field_id],
                "sort": [{ "fieldId": rank_field_id, "direction": "Desc" }],
                "filter": [{ "fieldId": summary_field_id, "operator": "Contains", "value": { "text": "release" } }]
              }
            }
          }
        }
      }),
    )
    .await;
    let view_id = gql_data(&view, &["createDatabaseView"])["id"]
      .as_str()
      .expect("view id");

    let current_user_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateView($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) { id }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Assigned to me",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, assignee_field_id],
                "sort": [{ "fieldId": title_field_id, "direction": "Asc" }],
                "filter": [{ "fieldId": assignee_field_id, "operator": "CurrentUser", "value": { "none": true } }]
              }
            }
          }
        }
      }),
    )
    .await;
    let current_user_view_id = gql_data(&current_user_view, &["createDatabaseView"])["id"]
      .as_str()
      .expect("current user view id");

    let nested_view = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateView($input: CreateDatabaseViewInput!) {
          createDatabaseView(input: $input) {
            id
            config {
              list {
                filterTree {
                  conjunction
                  rules { fieldId operator value { kind value } }
                  groups {
                    conjunction
                    rules { fieldId operator value { kind value } }
                  }
                }
              }
            }
          }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Nested filters",
            "viewKind": "List",
            "config": {
              "list": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, summary_field_id, rank_field_id, bucket_field_id],
                "filterTree": {
                  "conjunction": "Or",
                  "rules": [
                    { "fieldId": title_field_id, "operator": "Contains", "value": { "text": "gamma" } }
                  ],
                  "groups": [
                    {
                      "conjunction": "And",
                      "rules": [
                        { "fieldId": summary_field_id, "operator": "Contains", "value": { "text": "release" } },
                        { "fieldId": rank_field_id, "operator": "Less", "value": { "number": 3 } }
                      ]
                    }
                  ]
                },
                "group": { "fieldId": bucket_field_id, "descending": false, "showEmptyGroups": true },
                "subgroup": { "fieldId": assignee_field_id, "descending": false, "showEmptyGroups": false }
              }
            }
          }
        }
      }),
    )
    .await;
    let nested_view_data = gql_data(&nested_view, &["createDatabaseView"]);
    let nested_view_id = nested_view_data["id"].as_str().expect("nested view id");
    assert_eq!(
      nested_view_data["config"]["list"]["filterTree"]["conjunction"], "Or",
      "saved filter tree must roundtrip its top-level OR conjunction"
    );
    assert_eq!(
      nested_view_data["config"]["list"]["filterTree"]["groups"][0]["conjunction"], "And",
      "nested child group must roundtrip independently from the top-level conjunction"
    );

    let searchable_table = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateView($input: CreateDatabaseViewInput!) {
            createDatabaseView(input: $input) { id }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "name": "Search and rank",
            "viewKind": "Table",
            "config": {
              "table": {
                "titleFieldId": title_field_id,
                "visibleFieldIds": [title_field_id, summary_field_id, rank_field_id],
                "searchFieldIds": [title_field_id, summary_field_id],
                "sort": [
                  { "fieldId": rank_field_id, "direction": "Desc" },
                  { "fieldId": summary_field_id, "direction": "Asc" },
                  { "fieldId": title_field_id, "direction": "Asc" }
                ],
                "filterTree": {
                  "conjunction": "And",
                  "rules": [
                    { "fieldId": summary_field_id, "operator": "Contains", "value": { "text": "release" } }
                  ],
                  "groups": []
                }
              }
            }
          }
        }
      }),
    )
    .await;
    let searchable_table_id = gql_data(&searchable_table, &["createDatabaseView"])["id"]
      .as_str()
      .expect("searchable table id");

    for (title, summary, rank, assign_owner, bucket) in [
      ("Ship Alpha", "release candidate", 2.0, true, "BucketA"),
      ("Archive Notes", "internal archive", 7.0, false, "BucketB"),
      ("Ship Gamma", "release launch", 5.0, true, "BucketA"),
    ] {
      let mut cells = vec![
        json!({ "fieldId": summary_field_id, "value": { "text": summary } }),
        json!({ "fieldId": rank_field_id, "value": { "number": rank } }),
        json!({ "fieldId": bucket_field_id, "value": { "select": bucket } }),
      ];
      if assign_owner {
        cells.push(json!({ "fieldId": assignee_field_id, "value": { "users": [owner_id.to_string()] } }));
      }
      let response = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": title,
              "cells": cells
            }
          }
        }),
      )
      .await;
      let _ = gql_data(&response, &["createDatabaseRow"]);
    }

    let unfiltered = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) { totalCount rows { row { title } } }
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
    assert_eq!(
      gql_data(&unfiltered, &["workspace"])["databaseRows"]["totalCount"],
      3,
      "baseline rows must stay unfiltered without an explicit view query"
    );

    let filtered = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $first: Int, $offset: Int) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, viewId: $viewId, first: $first, offset: $offset) {
              totalCount
              rows { row { title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": view_id,
          "first": 1,
          "offset": 0
        }
      }),
    )
    .await;
    let filtered_rows = gql_data(&filtered, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("filtered rows");
    assert_eq!(gql_data(&filtered, &["workspace"])["databaseRows"]["totalCount"], 2);
    assert_eq!(
      filtered_rows[0]["row"]["title"], "Ship Gamma",
      "saved view sort must be applied before pagination"
    );

    let second_page = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $first: Int, $offset: Int) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, viewId: $viewId, first: $first, offset: $offset) {
              totalCount
              rows { row { title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": view_id,
          "first": 1,
          "offset": 1
        }
      }),
    )
    .await;
    let second_rows = gql_data(&second_page, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("second page rows");
    assert_eq!(gql_data(&second_page, &["workspace"])["databaseRows"]["totalCount"], 2);
    assert_eq!(second_rows[0]["row"]["title"], "Ship Alpha");

    let search_page = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $first: Int!, $search: String!) {
            workspace(id: $workspaceId) {
              databaseRows(databaseId: $databaseId, viewId: $viewId, first: $first, search: $search) {
                totalCount
                rows { row { id title position } }
              }
            }
          }
        "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": searchable_table_id,
          "first": 1,
          "search": "ship"
        }
      }),
    )
    .await;
    let search_page = gql_data(&search_page, &["workspace", "databaseRows"]);
    assert_eq!(search_page["totalCount"], 2);
    let first_search_row = &search_page["rows"][0]["row"];
    assert_eq!(first_search_row["title"], "Ship Gamma");
    let after = format!(
      "{}|{}",
      first_search_row["position"].as_i64().expect("row position"),
      first_search_row["id"].as_str().expect("row id")
    );

    let search_next_page = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!, $first: Int!, $search: String!, $after: String!) {
            workspace(id: $workspaceId) {
              databaseRows(databaseId: $databaseId, viewId: $viewId, first: $first, search: $search, after: $after) {
                totalCount
                rows { row { title } }
              }
            }
          }
        "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": searchable_table_id,
          "first": 1,
          "search": "ship",
          "after": after
        }
      }),
    )
    .await;
    let search_next_page = gql_data(&search_next_page, &["workspace", "databaseRows"]);
    assert_eq!(search_next_page["totalCount"], 2);
    assert_eq!(search_next_page["rows"][0]["row"]["title"], "Ship Alpha");

    let assigned_to_me = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, viewId: $viewId) {
              totalCount
              rows { row { title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": current_user_view_id
        }
      }),
    )
    .await;
    let assigned_rows = gql_data(&assigned_to_me, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("assigned rows");
    assert_eq!(
      gql_data(&assigned_to_me, &["workspace"])["databaseRows"]["totalCount"],
      2,
      "current_user filter must use the authenticated actor on the server"
    );
    assert_eq!(assigned_rows[0]["row"]["title"], "Ship Alpha");
    assert_eq!(assigned_rows[1]["row"]["title"], "Ship Gamma");

    let nested_filtered = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Rows($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, viewId: $viewId) {
              totalCount
              rows { row { title } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": nested_view_id
        }
      }),
    )
    .await;
    let nested_rows = gql_data(&nested_filtered, &["workspace"])["databaseRows"]["rows"]
      .as_array()
      .expect("nested filter rows");
    assert_eq!(
      gql_data(&nested_filtered, &["workspace"])["databaseRows"]["totalCount"],
      2,
      "nested saved filter tree must apply OR plus child AND on the server"
    );
    assert_eq!(nested_rows[0]["row"]["title"], "Ship Alpha");
    assert_eq!(nested_rows[1]["row"]["title"], "Ship Gamma");

    let row_groups = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query RowGroups($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
          workspace(id: $workspaceId) {
            databaseRowGroups(databaseId: $databaseId, viewId: $viewId) {
              key
              label
              rowCount
              groups { key label rowCount }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "viewId": nested_view_id
        }
      }),
    )
    .await;
    let groups = gql_data(&row_groups, &["workspace"])["databaseRowGroups"]
      .as_array()
      .expect("row groups");
    assert_eq!(groups.len(), 2, "showEmptyGroups must keep configured select buckets");
    assert_eq!(groups[0]["key"], "BucketA");
    assert_eq!(groups[0]["label"], "Bucket A");
    assert_eq!(
      groups[0]["rowCount"], 2,
      "row grouping must apply the saved nested filter tree before counting rows"
    );
    assert_eq!(groups[0]["groups"][0]["key"], owner_id.to_string());
    assert_eq!(groups[0]["groups"][0]["rowCount"], 2);
    assert_eq!(groups[1]["key"], "BucketB");
    assert_eq!(
      groups[1]["rowCount"], 0,
      "empty configured groups must be visible after saved filters remove their rows"
    );

    }).catch_unwind().await;
    finish_database_fixture(&pool, &[owner_id], body).await;
  });
}

#[test]
fn pdb22_personal_view_state_is_actor_owned_revision_safe_and_snapshot_excluded() {
  helpers::block_on_large_stack("pdb22-personal-view-state", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb22-view-state-owner").await;
    let (reader_id, reader_session) = helpers::seed_user(&pool, &auth_store, "pdb22-view-state-reader").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::add_workspace_member(&pool, workspace_id, reader_id).await;
    sqlx::query("UPDATE workspace_memberships SET role = 'Reader' WHERE workspace_id = $1 AND user_id = $2")
      .bind(workspace_id)
      .bind(reader_id)
      .execute(&pool)
      .await
      .expect("make P-DB-22 member read-only");

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateDatabase($input: CreateDatabaseInput!) {
            createDatabase(input: $input) {
              database { id }
              fields { id fieldType }
              views { id editRevision }
            }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "Personal state contract",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let record = gql_data(&created, &["createDatabase"]);
    let database_id = record["database"]["id"].as_str().expect("database id");
    let title_field_id = record["fields"][0]["id"].as_str().expect("title field id");
    let view_id = record["views"][0]["id"].as_str().expect("view id");
    let view_revision = record["views"][0]["editRevision"].as_i64().expect("view revision");

    let upsert =
      |session, search: &str, direction: &str, width: i64, collapsed: &str, expected_edit_revision: Option<i64>| {
        helpers::gql(
          &app,
          session,
          json!({
            "query": r#"
            mutation UpsertState($input: UpsertDatabaseViewUserStateInput!) {
              upsertDatabaseViewUserState(input: $input) {
                viewId searchText editRevision collapsedGroupKeys
                fieldWidthOverrides { fieldId width }
                sort { fieldId direction }
                filterTree { conjunction rules { fieldId operator value { kind value } } }
              }
            }
          "#,
            "variables": {
              "input": {
                "databaseId": database_id,
                "viewId": view_id,
                "searchText": search,
                "sort": [{ "fieldId": title_field_id, "direction": direction }],
                "filterTree": { "conjunction": "And", "rules": [], "groups": [] },
                "fieldWidthOverrides": [{ "fieldId": title_field_id, "width": width }],
                "collapsedGroupKeys": [collapsed],
                "expectedEditRevision": expected_edit_revision.unwrap_or(0)
              }
            }
          }),
        )
      };

    let owner_state = upsert(owner_session, "owner-private-search", "Desc", 240, "owner-group", None).await;
    let owner_state = gql_data(&owner_state, &["upsertDatabaseViewUserState"]);
    assert_eq!(owner_state["searchText"], "owner-private-search");
    assert_eq!(owner_state["sort"][0]["direction"], "Desc");
    let owner_revision = owner_state["editRevision"].as_i64().expect("persisted owner revision");
    assert!(owner_revision > 0);

    let absent_stale = upsert(owner_session, "stale-absent-draft", "Asc", 200, "stale", Some(0)).await;
    let latest = assert_database_conflict(&absent_stale, "MIX_DATABASE_VIEW_CONFLICT");
    assert_eq!(latest["state"]["editRevision"], owner_revision);
    assert_eq!(latest["state"]["searchText"], "owner-private-search");

    let owner_state = upsert(
      owner_session,
      "owner-private-search-updated",
      "Desc",
      240,
      "owner-group",
      Some(owner_revision),
    )
    .await;
    let owner_state = gql_data(&owner_state, &["upsertDatabaseViewUserState"]);
    assert_eq!(owner_state["searchText"], "owner-private-search-updated");
    assert!(owner_state["editRevision"].as_i64().expect("updated owner revision") > owner_revision);

    let reader_state = upsert(
      reader_session,
      "reader-private-search",
      "Asc",
      180,
      "reader-group",
      None,
    )
    .await;
    let reader_state = gql_data(&reader_state, &["upsertDatabaseViewUserState"]);
    assert_eq!(reader_state["searchText"], "reader-private-search");
    let reader_revision = reader_state["editRevision"]
      .as_i64()
      .expect("persisted reader revision");
    assert!(reader_revision > 0);

    let effective_query = |session| {
      helpers::gql(
        &app,
        session,
        json!({
          "query": r#"
            query EffectiveState($workspaceId: String!, $databaseId: ID!, $viewId: ID!) {
              workspace(id: $workspaceId) {
                databaseEffectiveViewState(databaseId: $databaseId, viewId: $viewId) {
                  canEditShared canEditRows searchText
                  savedSort { fieldId direction }
                  effectiveSort { fieldId direction }
                  effectiveFilterTree { conjunction rules { fieldId operator } }
                  effectiveFieldWidths { fieldId width }
                  personalState {
                    searchText editRevision collapsedGroupKeys
                    sort { fieldId direction }
                    filterTree { conjunction rules { fieldId operator } }
                    fieldWidthOverrides { fieldId width }
                  }
                }
              }
            }
          "#,
          "variables": {
            "workspaceId": workspace_id.to_string(),
            "databaseId": database_id,
            "viewId": view_id
          }
        }),
      )
    };

    let owner_effective = effective_query(owner_session).await;
    let owner_effective = gql_data(&owner_effective, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(owner_effective["canEditShared"], true);
    assert_eq!(owner_effective["canEditRows"], true);
    assert_eq!(owner_effective["searchText"], "owner-private-search-updated");
    assert_eq!(owner_effective["effectiveSort"][0]["direction"], "Desc");

    let reader_effective = effective_query(reader_session).await;
    let reader_effective = gql_data(&reader_effective, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(reader_effective["canEditShared"], false);
    assert_eq!(reader_effective["canEditRows"], false);
    sqlx::query("UPDATE workspace_memberships SET role='Collaborator' WHERE workspace_id=$1 AND user_id=$2")
      .bind(workspace_id)
      .bind(reader_id)
      .execute(&pool)
      .await
      .unwrap();
    let collaborator = effective_query(reader_session).await;
    assert!(gql_errors(&collaborator).is_empty(), "{collaborator}");
    let collaborator = gql_data(&collaborator, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(collaborator["canEditShared"], false);
    assert_eq!(
      collaborator["canEditRows"], true,
      "native Row capability differs from View management"
    );
    sqlx::query("UPDATE workspace_memberships SET role='Manager' WHERE workspace_id=$1 AND user_id=$2")
      .bind(workspace_id)
      .bind(reader_id)
      .execute(&pool)
      .await
      .unwrap();
    let manager = effective_query(reader_session).await;
    assert!(gql_errors(&manager).is_empty(), "{manager}");
    let manager = gql_data(&manager, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(manager["canEditShared"], true);
    assert_eq!(manager["canEditRows"], true);
    sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
      .bind(workspace_id)
      .bind(reader_id)
      .execute(&pool)
      .await
      .unwrap();
    assert_eq!(reader_effective["searchText"], "reader-private-search");
    assert_eq!(reader_effective["effectiveSort"][0]["direction"], "Asc");

    let stale = helpers::gql(
      &app,
      reader_session,
      json!({
        "query": "mutation($input: UpsertDatabaseViewUserStateInput!) { upsertDatabaseViewUserState(input: $input) { editRevision } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_id,
            "searchText": "must-not-win",
            "expectedEditRevision": reader_revision + 1
          }
        }
      }),
    )
    .await;
    let latest = assert_database_conflict(&stale, "MIX_DATABASE_VIEW_CONFLICT");
    assert_eq!(latest["kind"], "viewUserState");
    assert_eq!(latest["state"]["searchText"], "reader-private-search");

    let forbidden_save = helpers::gql(
      &app,
      reader_session,
      json!({
        "query": "mutation($input: SaveDatabaseViewUserStateInput!) { saveDatabaseViewUserState(input: $input) { id } }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_id,
            "expectedViewEditRevision": view_revision
          }
        }
      }),
    )
    .await;
    assert_eq!(
      forbidden_save["errors"][0]["extensions"]["code"],
      "MIX_DATABASE_FORBIDDEN"
    );

    let promoted = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation SaveState($input: SaveDatabaseViewUserStateInput!) {
            saveDatabaseViewUserState(input: $input) {
              editRevision
              config { table { sort { fieldId direction } filterTree { conjunction rules { fieldId operator } } } }
            }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_id,
            "expectedViewEditRevision": view_revision
          }
        }
      }),
    )
    .await;
    let promoted = gql_data(&promoted, &["saveDatabaseViewUserState"]);
    assert_eq!(promoted["editRevision"], view_revision + 1);
    assert_eq!(promoted["config"]["table"]["sort"][0]["direction"], "Desc");
    assert!(promoted["config"]["table"]["filterTree"].is_null());

    let owner_after_save = effective_query(owner_session).await;
    let owner_after_save = gql_data(&owner_after_save, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(owner_after_save["searchText"], "owner-private-search-updated");
    assert_eq!(owner_after_save["personalState"]["sort"], Value::Null);
    assert_eq!(owner_after_save["personalState"]["filterTree"], Value::Null);
    assert_eq!(
      owner_after_save["personalState"]["fieldWidthOverrides"][0]["width"],
      240
    );
    assert_eq!(
      owner_after_save["personalState"]["collapsedGroupKeys"][0],
      "owner-group"
    );

    let reader_after_owner_save = effective_query(reader_session).await;
    let reader_after_owner_save = gql_data(&reader_after_owner_save, &["workspace", "databaseEffectiveViewState"]);
    assert_eq!(reader_after_owner_save["searchText"], "reader-private-search");
    assert_eq!(reader_after_owner_save["effectiveSort"][0]["direction"], "Asc");

    let exported = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": "query($workspaceId: String!, $databaseId: ID!) { workspace(id: $workspaceId) { databaseJsonExport(databaseId: $databaseId) { content } } }",
        "variables": { "workspaceId": workspace_id.to_string(), "databaseId": database_id }
      }),
    )
    .await;
    let snapshot = gql_data(&exported, &["workspace", "databaseJsonExport"])["content"]
      .as_str()
      .expect("snapshot content");
    assert!(!snapshot.contains("owner-private-search-updated"));
    assert!(!snapshot.contains("reader-private-search"));
    assert!(!snapshot.contains("collapsedGroupKeys"));

    let reset = helpers::gql(
      &app,
      reader_session,
      json!({
        "query": "mutation($input: ResetDatabaseViewUserStateInput!) { resetDatabaseViewUserState(input: $input) }",
        "variables": {
          "input": {
            "databaseId": database_id,
            "viewId": view_id,
            "expectedEditRevision": reader_revision
          }
        }
      }),
    )
    .await;
    assert_eq!(gql_data(&reset, &["resetDatabaseViewUserState"]), true);
    let reader_after_reset = effective_query(reader_session).await;
    assert!(gql_data(&reader_after_reset, &["workspace", "databaseEffectiveViewState"])["personalState"].is_null());

    let recreated = upsert(
      reader_session,
      "recreated-private-search",
      "Asc",
      180,
      "reader-group",
      Some(0),
    )
    .await;
    let recreated = gql_data(&recreated, &["upsertDatabaseViewUserState"]);
    let recreated_revision = recreated["editRevision"].as_i64().expect("recreated reader revision");
    assert!(
      recreated_revision > reader_revision,
      "reset must not reuse a stale draft revision"
    );
    let pre_reset_draft = upsert(
      reader_session,
      "stale-before-reset",
      "Desc",
      240,
      "stale",
      Some(reader_revision),
    )
    .await;
    let latest = assert_database_conflict(&pre_reset_draft, "MIX_DATABASE_VIEW_CONFLICT");
    assert_eq!(latest["state"]["editRevision"], recreated_revision);
    assert_eq!(latest["state"]["searchText"], "recreated-private-search");

    helpers::cleanup_users(&pool, &[owner_id, reader_id]).await;
  });
}

async fn pdb39_inventory_query(app: &axum::Router, session: Uuid, workspace_id: Uuid, variables: Value) -> Value {
  let mut variables = variables.as_object().cloned().expect("inventory variables");
  variables.insert("workspaceId".to_string(), json!(workspace_id.to_string()));
  helpers::gql(
    app,
    session,
    json!({
      "query": r#"
        query Inventory(
          $workspaceId: String!
          $search: String
          $profileKind: DatabaseProfileKind
          $databaseIds: [ID!]
          $sort: DatabaseInventorySort
        ) {
          workspace(id: $workspaceId) {
            databases(
              first: 20
              search: $search
              profileKind: $profileKind
              databaseIds: $databaseIds
              sort: $sort
            ) {
              id title description profileKind
            }
          }
        }
      "#,
      "variables": variables
    }),
  )
  .await
}

#[test]
fn pdb39_database_inventory_search_filter_and_sort_are_server_authoritative() {
  helpers::block_on_large_stack("pdb39-database-inventory", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb39-inventory-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let foreign_workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let starters = [
      (
        "myoxus.database.blank",
        "Zulu Notes",
        "Contains the launch-signal phrase",
        false,
      ),
      (
        "myoxus.project.simple_project",
        "Alpha Project",
        "Project planning",
        true,
      ),
      ("myoxus.database.blank", "Beta Board", "General records", false),
    ];
    let mut ids = HashMap::new();

    for (template_id, title, description, project) in starters {
      let mut input = json!({
        "workspaceId": workspace_id.to_string(),
        "templateId": template_id,
        "title": title,
        "description": description,
        "includeSampleRows": false
      });
      if project {
        let input = input.as_object_mut().expect("starter input");
        input.insert("priorityPreset".to_string(), json!("ThreeStep"));
        input.insert("complexityPreset".to_string(), json!("ThreeStep"));
        input.insert("structurePreset".to_string(), json!("TasksOnly"));
      }
      let created = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
            mutation CreateInventoryFixture($input: CreateDatabaseFromTemplateInput!) {
              createDatabaseFromTemplate(input: $input) { database { id title } }
            }
          "#,
          "variables": { "input": input }
        }),
      )
      .await;
      let database = gql_data(&created, &["createDatabaseFromTemplate", "database"]);
      ids.insert(title, database["id"].as_str().expect("created database id").to_string());
    }
    let foreign = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateForeignInventoryFixture($input: CreateDatabaseFromTemplateInput!) {
            createDatabaseFromTemplate(input: $input) { database { id } }
          }
        "#,
        "variables": {
          "input": {
            "workspaceId": foreign_workspace_id.to_string(),
            "templateId": "myoxus.database.blank",
            "title": "Foreign Database",
            "includeSampleRows": false
          }
        }
      }),
    )
    .await;
    let foreign_id = gql_data(&foreign, &["createDatabaseFromTemplate", "database"])["id"]
      .as_str()
      .expect("foreign database id")
      .to_string();

    let sorted = pdb39_inventory_query(&app, owner_session, workspace_id, json!({ "sort": "TitleAsc" })).await;
    let sorted_titles = gql_data(&sorted, &["workspace", "databases"])
      .as_array()
      .expect("sorted inventory")
      .iter()
      .map(|record| record["title"].as_str().expect("database title"))
      .collect::<Vec<_>>();
    assert_eq!(sorted_titles, vec!["Alpha Project", "Beta Board", "Zulu Notes"]);

    let searched = pdb39_inventory_query(&app, owner_session, workspace_id, json!({ "search": "LAUNCH-signal" })).await;
    let searched = gql_data(&searched, &["workspace", "databases"])
      .as_array()
      .expect("searched inventory");
    assert_eq!(searched.len(), 1);
    assert_eq!(searched[0]["title"], "Zulu Notes");

    let literal_wildcard = pdb39_inventory_query(&app, owner_session, workspace_id, json!({ "search": "%" })).await;
    assert_eq!(
      gql_data(&literal_wildcard, &["workspace", "databases"])
        .as_array()
        .expect("literal wildcard inventory")
        .len(),
      0,
    );

    let projects = pdb39_inventory_query(&app, owner_session, workspace_id, json!({ "profileKind": "Project" })).await;
    let projects = gql_data(&projects, &["workspace", "databases"])
      .as_array()
      .expect("Project inventory");
    assert_eq!(projects.len(), 1);
    assert_eq!(projects[0]["profileKind"], "Project");

    let selected = pdb39_inventory_query(
      &app,
      owner_session,
      workspace_id,
      json!({ "databaseIds": [ids["Beta Board"].clone(), foreign_id] }),
    )
    .await;
    let selected = gql_data(&selected, &["workspace", "databases"])
      .as_array()
      .expect("ID-filtered inventory");
    assert_eq!(selected.len(), 1);
    assert_eq!(selected[0]["title"], "Beta Board");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}
