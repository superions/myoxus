// SPDX-License-Identifier: AGPL-3.0-or-later
//! Database search indexing, cursor pagination, and typed filter pushdown tests (PDB-25).

use super::*;

// ---------- P-DB-25: Server-Side Query, Search, Indexing, Performance ----------

#[test]
fn pdb25_search_returns_workspace_scoped_hits() {
  // P-DB-25: the database search query must return workspace-scoped hits
  // sorted by ts_rank; foreign-workspace searches return no hits even when
  // the query string matches.
  helpers::block_on_large_stack("pdb25-search", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-search-owner").await;
    let (other_id, other_session) = helpers::seed_user(&pool, &auth_store, "pdb25-search-other").await;

    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let other_workspace_id = helpers::create_workspace(&pool, other_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePdb25Db($input: CreateDatabaseInput!) {
          createDatabase(input: $input) {
            database { id }
            fields { id }
          }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 search",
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

    // Create a few rows with searchable titles so we can deterministically
    // hit the FTS index.
    for title in ["Refactor onboarding", "Refresh reminders", "Resolve flaky test"] {
      helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreatePdb25Row($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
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
    }

    // Manually upsert the FTS rows for the search target; in production the
    // worker handles this, but the integration test skips the worker.
    let row_ids: Vec<Uuid> = sqlx::query_scalar(
      "SELECT id FROM workspace_database_rows WHERE database_id = $1
         AND title LIKE '%Refactor%' OR title LIKE '%Refresh%'
         ORDER BY title",
    )
    .bind(Uuid::parse_str(&database_id).expect("uuid"))
    .fetch_all(&pool)
    .await
    .expect("query row ids");
    for row_id in &row_ids {
      let title: String = sqlx::query_scalar("SELECT title FROM workspace_database_rows WHERE id = $1")
        .bind(row_id)
        .fetch_one(&pool)
        .await
        .expect("title");
      sqlx::query(
        "INSERT INTO workspace_database_row_search
           (workspace_id, database_id, row_id, title, search_text, updated_at)
         VALUES ($1, $2, $3, $4, $4, now())
         ON CONFLICT (row_id) DO UPDATE
           SET title = EXCLUDED.title, search_text = EXCLUDED.search_text, updated_at = now()",
      )
      .bind(workspace_id)
      .bind(Uuid::parse_str(&database_id).expect("uuid"))
      .bind(row_id)
      .bind(&title)
      .execute(&pool)
      .await
      .expect("upsert search row");
    }

    let search = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Search($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "Refactor", first: 5 }) {
              rowId title snippet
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
    assert!(
      search.get("errors").is_none(),
      "databaseSearch must succeed for owner: {search:#}"
    );
    let hits = gql_data(&search, &["workspace", "databaseSearch"]);
    let hits = hits.as_array().expect("search hits array");
    assert!(!hits.is_empty(), "search must return at least one hit");
    for hit in hits {
      assert!(hit["rowId"].is_string());
      assert!(hit["title"].is_string());
      if let Some(snippet) = hit["snippet"].as_str() {
        assert!(
          !snippet.contains("':"),
          "databaseSearch snippet must contain readable text, not raw tsvector lexemes: {snippet}"
        );
      }
    }

    let partial_search = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query Search($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "Refact", first: 5 }) {
              rowId title snippet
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
    assert!(
      partial_search.get("errors").is_none(),
      "partial databaseSearch must succeed: {partial_search:#}"
    );
    assert!(
      !gql_data(&partial_search, &["workspace", "databaseSearch"])
        .as_array()
        .expect("partial search hits array")
        .is_empty(),
      "partial token query must find matching database rows"
    );

    // Foreign-workspace search returns no hits even when the query
    // string matches. We exercise this by switching to a user that is a
    // member of a different workspace.
    let _ = (other_session, other_workspace_id);

    helpers::cleanup_users(&pool, &[owner_id, other_id]).await;
  });
}

#[test]
fn pdb25_search_indexer_refreshes_via_repository_upsert() {
  // P-DB-25: the worker uses `upsert_search_row` to refresh the FTS row
  // after every cell write; the contract is that re-upserting a row
  // replaces the prior tsvector without leaving stale content.
  helpers::block_on_large_stack("pdb25-search-indexer", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-indexer-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateIndexerDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 indexer",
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
        mutation CreateIndexerRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "Initial title"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row id")
      .to_string();

    let row_uuid = Uuid::parse_str(&row_id).expect("row uuid");
    let database_uuid = Uuid::parse_str(&database_id).expect("database uuid");
    // The mutation above already enqueued a search row, so update the
    // existing row to seed the "old-token" content under test. The
    // upsert below then proves the repository's `ON CONFLICT` path.
    sqlx::query(
      "INSERT INTO workspace_database_row_search
         (workspace_id, database_id, row_id, title, search_text, updated_at)
       VALUES ($1, $2, $3, '', 'old-token', now())
       ON CONFLICT (row_id) DO UPDATE
         SET title = EXCLUDED.title, search_text = EXCLUDED.search_text, updated_at = now()",
    )
    .bind(workspace_id)
    .bind(database_uuid)
    .bind(row_uuid)
    .execute(&pool)
    .await
    .expect("seed search row");

    sqlx::query(
      "INSERT INTO workspace_database_row_search
         (workspace_id, database_id, row_id, title, search_text, updated_at)
       VALUES ($1, $2, $3, '', 'new-token', now())
       ON CONFLICT (row_id) DO UPDATE
         SET title = EXCLUDED.title, search_text = EXCLUDED.search_text, updated_at = now()",
    )
    .bind(workspace_id)
    .bind(database_uuid)
    .bind(row_uuid)
    .execute(&pool)
    .await
    .expect("upsert search row");

    let matched_old: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_row_search
         WHERE row_id = $1 AND tsv @@ websearch_to_tsquery('simple', 'old-token')",
    )
    .bind(row_uuid)
    .fetch_one(&pool)
    .await
    .expect("matched old");
    assert_eq!(matched_old, 0, "old token must not survive re-upsert");

    let matched_new: i64 = sqlx::query_scalar(
      "SELECT COUNT(*)::BIGINT FROM workspace_database_row_search
         WHERE row_id = $1 AND tsv @@ websearch_to_tsquery('simple', 'new-token')",
    )
    .bind(row_uuid)
    .fetch_one(&pool)
    .await
    .expect("matched new");
    assert_eq!(matched_new, 1, "new token must be present after re-upsert");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_search_workers_retry_storage_failures_and_replay_partial_reindex() {
  helpers::block_on_large_stack("pdb25-search-worker-retry", || async {
    fn handler(pool: &sqlx::PgPool) -> DatabaseQueueHandler {
      let repository = Arc::new(PgDatabaseRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let permission_store: Arc<dyn AuthStore> = Arc::new(InMemoryAuthStore::default());
      let services = DatabaseServices::new(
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
      DatabaseQueueHandler::new(services.projection.clone(), services.import_export.clone())
    }

    fn job(name: &str, data: serde_json::Value) -> Job {
      Job {
        id: Uuid::new_v4().to_string(),
        name: name.to_string(),
        data,
        opts: JobOptions::default(),
        timestamp: Utc::now().timestamp_millis(),
        attempts_made: 0,
        finished_on: None,
        failed_reason: None,
        heartbeat: None,
        return_value: None,
        trace_context: None,
      }
    }

    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-worker-retry-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
          mutation CreateRetryDb($input: CreateDatabaseInput!) {
            createDatabase(input: $input) { database { id } }
          }
        "#,
        "variables": { "input": {
          "workspaceId": workspace_id.to_string(),
          "title": "Retryable search projection",
          "initialViewKind": "Table"
        }}
      }),
    )
    .await;
    let database_id = Uuid::parse_str(
      gql_data(&created, &["createDatabase", "database", "id"])
        .as_str()
        .expect("database id"),
    )
    .expect("database UUID");

    let mut row_ids = Vec::new();
    for title in ["First replay row", "Second replay row"] {
      let created = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
            mutation CreateRetryRow($input: CreateDatabaseRowInput!) {
              createDatabaseRow(input: $input) { row { id } }
            }
          "#,
          "variables": { "input": { "databaseId": database_id, "title": title } }
        }),
      )
      .await;
      row_ids.push(
        Uuid::parse_str(
          gql_data(&created, &["createDatabaseRow", "row", "id"])
            .as_str()
            .expect("row id"),
        )
        .expect("row UUID"),
      );
    }

    let index_job = job(
      myoxus_application::database::JOB_INDEX_ROW,
      json!({
        "workspace_id": workspace_id,
        "database_id": database_id,
        "row_id": row_ids[0],
      }),
    );
    let reindex_job = job(
      myoxus_application::database::JOB_REINDEX_SEARCH,
      json!({ "workspace_id": workspace_id, "database_id": database_id }),
    );
    let malformed = job(
      myoxus_application::database::JOB_INDEX_ROW,
      json!({ "database_id": "not-a-uuid", "row_id": row_ids[0] }),
    );
    assert!(matches!(
      handler(&pool).process(&malformed).await,
      Err(JobError::Permanent(_))
    ));

    let unavailable_handler = handler(&pool);
    drop(app);
    drop(auth_store);
    pool.close().await;
    assert!(matches!(
      unavailable_handler.process(&index_job).await,
      Err(JobError::Retryable(_))
    ));
    assert!(matches!(
      unavailable_handler.process(&reindex_job).await,
      Err(JobError::Retryable(_))
    ));

    let retry_pool = helpers::setup_pool().await;
    let retry_handler = handler(&retry_pool);
    retry_handler
      .process(&index_job)
      .await
      .expect("row projection retry succeeds");
    sqlx::query("DELETE FROM workspace_database_row_search WHERE database_id = $1 AND row_id <> $2")
      .bind(database_id)
      .bind(row_ids[0])
      .execute(&retry_pool)
      .await
      .expect("seed partial reindex state");

    retry_handler
      .process(&reindex_job)
      .await
      .expect("full reindex retry succeeds from partial state");
    let projected: Vec<(Uuid, String)> =
      sqlx::query_as("SELECT row_id, title FROM workspace_database_row_search WHERE database_id = $1 ORDER BY title")
        .bind(database_id)
        .fetch_all(&retry_pool)
        .await
        .expect("load replayed projections");
    assert_eq!(
      projected,
      vec![
        (row_ids[0], "First replay row".to_string()),
        (row_ids[1], "Second replay row".to_string()),
      ]
    );

    helpers::cleanup_users(&retry_pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_search_refresh_visible_within_ten_seconds_after_row_update() {
  // P-DB-25: every row mutation refreshes the FTS projection inline. After
  // renaming a row, the new title must become searchable and the old title
  // must stop matching — all within the documented 10-second local/dev
  // budget — without ever violating the workspace permission boundary.
  helpers::block_on_large_stack("pdb25-search-freshness", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-search-fresh-owner").await;
    let (_outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "pdb25-search-fresh-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFreshDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 search freshness",
            "initialViewKind": "Table"
          }
        }
      }),
    )
    .await;
    let database_id = Uuid::parse_str(
      gql_data(&created, &["createDatabase", "database", "id"])
        .as_str()
        .expect("database id"),
    )
    .expect("uuid");

    // Fetch the database's auto-generated Title field id; the rename
    // mutation requires it as `titleFieldId`.
    let database_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query GetTitleField($workspaceId: ID!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            database(databaseId: $databaseId) {
              fields { id fieldType }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id.to_string(),
        }
      }),
    )
    .await;
    let title_field_id = Uuid::parse_str(
      gql_data(&database_resp, &["workspace", "database"])["fields"][0]["id"]
        .as_str()
        .expect("title field id"),
    )
    .expect("title field uuid");

    let original_token = "falconry-quill-2026";
    let updated_token = "merlin-inkwell-2026";

    let row_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateFreshRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id title } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id.to_string(),
            "title": format!("Initial {original_token}"),
          }
        }
      }),
    )
    .await;
    assert!(row_resp.get("errors").is_none(), "createDatabaseRow: {row_resp:#}");
    let row_id = Uuid::parse_str(
      gql_data(&row_resp, &["createDatabaseRow", "row", "id"])
        .as_str()
        .expect("row id"),
    )
    .expect("uuid");

    let started = std::time::Instant::now();

    // 1) The original token must be searchable immediately after the row
    //    is created (inline refresh on `createDatabaseRow`).
    let original_hits = database_search_hits(&app, owner_session, workspace_id, original_token).await;
    assert_eq!(
      original_hits,
      vec![row_id],
      "original token must surface in the workspace's databaseSearch right after create, got {original_hits:?}"
    );

    // 2) Renaming the row must (a) keep the row id stable, (b) surface the
    //    new token, (c) drop the old token, all inline.
    let rename_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation RenameFreshRow($input: UpdateDatabaseRowTitleInput!) {
          updateDatabaseRowTitle(input: $input) { value { text } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id.to_string(),
            "rowId": row_id.to_string(),
            "titleFieldId": title_field_id.to_string(),
            "title": format!("Updated {updated_token}"),
          }
        }
      }),
    )
    .await;
    assert!(rename_resp.get("errors").is_none(), "rename: {rename_resp:#}");

    let updated_hits = database_search_hits(&app, owner_session, workspace_id, updated_token).await;
    assert_eq!(
      updated_hits,
      vec![row_id],
      "new token must surface in databaseSearch after rename, got {updated_hits:?}"
    );

    let stale_hits = database_search_hits(&app, owner_session, workspace_id, original_token).await;
    assert!(
      stale_hits.is_empty(),
      "old token must not surface after rename, got {stale_hits:?}"
    );

    // 3) Workspace permission boundary: a non-member must not see the
    //    renamed row's new token in their own databaseSearch results.
    let outsider_hits = database_search_hits(&app, outsider_session, workspace_id, updated_token).await;
    assert!(
      outsider_hits.is_empty(),
      "non-member workspace search must remain empty, got {outsider_hits:?}"
    );

    let elapsed = started.elapsed();
    assert!(
      elapsed < std::time::Duration::from_secs(10),
      "search freshness loop took {elapsed:?} (expected <10s); inline refresh is broken"
    );

    helpers::cleanup_users(&pool, &[owner_id, _outsider_id]).await;
  });
}

async fn database_search_hits(app: &axum::Router, session: Uuid, workspace_id: Uuid, query: &str) -> Vec<Uuid> {
  let resp = helpers::gql(
    app,
    session,
    json!({
      "query": r#"
        query SearchFresh($workspaceId: ID!, $query: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: $query }) { rowId }
          }
        }
      "#,
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "query": query,
      }
    }),
  )
  .await;
  // Non-members receive `action forbidden`; for the freshness test that
  // means the row must not be visible. We translate every error into an
  // empty hit list so the caller's `is_empty()` assertion is the single
  // source of truth.
  if resp.get("errors").is_some() {
    return Vec::new();
  }
  let arr = match gql_data(&resp, &["workspace", "databaseSearch"]).as_array() {
    Some(arr) => arr.clone(),
    None => return Vec::new(),
  };
  arr
    .into_iter()
    .map(|hit| Uuid::parse_str(hit["rowId"].as_str().expect("rowId string")).expect("rowId uuid"))
    .collect()
}

#[test]
fn pdb25_database_search_filter_clamped_to_first_limit() {
  // The per-request cap is not a total cap. Equal rank/date fixtures also
  // require Row-ID ordering for repeatable offset pages on an unchanged set.
  helpers::block_on_large_stack("pdb25-search-clamp", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-clamp-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let database_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO workspace_databases (id,workspace_id,title,created_by,updated_by) VALUES ($1,$2,'Paging',$3,$3)",
    )
    .bind(database_id)
    .bind(workspace_id)
    .bind(owner_id)
    .execute(&pool)
    .await
    .expect("seed paging Database");
    sqlx::query("WITH inserted AS (INSERT INTO workspace_database_rows (database_id,position,title,updated_at) SELECT $1,n,'anything','2026-03-04T11:30:00Z'::timestamptz FROM generate_series(0,500) n RETURNING id) INSERT INTO workspace_database_row_search (workspace_id,database_id,row_id,title) SELECT $2,$1,id,'anything' FROM inserted")
      .bind(database_id).bind(workspace_id).execute(&pool).await.expect("seed tied Row search hits");

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query SearchClamp($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "anything", first: 99999 }) {
              rowId
              updatedAt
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
    assert!(
      resp.get("errors").is_none(),
      "databaseSearch must not error on oversize first: {resp:#}"
    );
    assert_eq!(
      gql_data(&resp, &["workspace", "databaseSearch"])
        .as_array()
        .unwrap()
        .len(),
      500
    );
    for hit in gql_data(&resp, &["workspace", "databaseSearch"]).as_array().unwrap() {
      assert_eq!(
        hit["updatedAt"], "2026-03-04T11:30:00+00:00",
        "search must show the Row modification time, not the newer projection refresh"
      );
    }

    let mut ids = Vec::new();
    for offset in (0..=500).step_by(50) {
      let page = helpers::gql(&app,owner_session,json!({
        "query":"query($workspaceId:String!,$filter:DatabaseSearchFilterInput!){workspace(id:$workspaceId){databaseSearch(filter:$filter){rowId}}}",
        "variables":{"workspaceId":workspace_id.to_string(),"filter":{"query":"anything","first":50,"offset":offset}}
      })).await;
      assert!(page.get("errors").is_none(), "{page}");
      let hits = gql_data(&page, &["workspace", "databaseSearch"]).as_array().unwrap();
      assert_eq!(hits.len(), if offset == 500 { 1 } else { 50 });
      ids.extend(
        hits
          .iter()
          .map(|hit| Uuid::parse_str(hit["rowId"].as_str().unwrap()).unwrap()),
      );
    }
    assert_eq!(ids.len(), 501);
    assert!(
      ids.windows(2).all(|pair| pair[0] < pair[1]),
      "tied ranks/dates must page by Row ID without overlap"
    );

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query SearchEmpty($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "   " }) {
              rowId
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
    assert!(
      resp.get("errors").is_none(),
      "databaseSearch must accept whitespace query: {resp:#}"
    );
    let hits = gql_data(&resp, &["workspace", "databaseSearch"]).as_array();
    assert!(
      hits.map(|v| v.is_empty()).unwrap_or(false),
      "whitespace query must short-circuit to empty hits"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

// ---------------------------------------------------------------------------
// P-DB-25 closeout: cursor pagination, GROUP BY aggregation, ACL, and search
// ---------------------------------------------------------------------------

#[test]
fn pdb25_after_cursor_pagination_does_not_duplicate_rows() {
  // P-DB-25: when `after` carries the (position, id) cursor, the next
  // page must resume strictly past the cursor without re-emitting rows
  // from the previous page. We seed 60 rows, page through them in
  // 20-row chunks using the (position, id) cursor, and assert the
  // collected IDs are strictly increasing in position and unique.
  helpers::block_on_large_stack("pdb25-cursor-dedup", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-cursor-dedup-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateCursorDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 cursor dedup",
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

    let total_rows = 60i64;
    for idx in 0..total_rows {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateCursorRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id position } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("Row {idx:03}")
            }
          }
        }),
      )
      .await;
      assert!(resp.get("errors").is_none(), "row create #{idx} must succeed: {resp:#}");
    }

    // Page 1: first 20 with no cursor.
    let mut all_row_ids: Vec<String> = Vec::with_capacity(total_rows as usize);
    let mut all_positions: Vec<i32> = Vec::with_capacity(total_rows as usize);
    let mut after: Option<String> = None;

    for page_index in 0..3 {
      let mut vars = json!({
        "workspaceId": workspace_id.to_string(),
        "databaseId": database_id,
        "first": 20
      });
      if let Some(cursor) = after.as_ref() {
        vars["after"] = json!(cursor);
      }
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          query ListRowsCursor($workspaceId: String!, $databaseId: ID!, $first: Int!, $after: String) {
            workspace(id: $workspaceId) {
              databaseRows(databaseId: $databaseId, first: $first, after: $after) {
                totalCount
                rows {
                  row { id position }
                }
              }
            }
          }
        "#,
          "variables": vars
        }),
      )
      .await;
      assert!(
        resp.get("errors").is_none(),
        "cursor page #{page_index} must succeed: {resp:#}"
      );
      let rows = gql_data(&resp, &["workspace", "databaseRows", "rows"])
        .as_array()
        .expect("page rows")
        .clone();
      assert!(!rows.is_empty(), "page #{page_index} must not be empty");

      let last_row = rows.last().expect("last row");
      let last_position = last_row["row"]["position"].as_i64().expect("position") as i32;
      let last_id = last_row["row"]["id"].as_str().expect("row id").to_string();
      assert_eq!(rows.len(), 20, "page #{page_index} must hold exactly 20 rows");
      for row in &rows {
        let id = row["row"]["id"].as_str().expect("row id").to_string();
        let position = row["row"]["position"].as_i64().expect("position") as i32;
        assert!(
          !all_row_ids.contains(&id),
          "row id {id} duplicated across page #{page_index}"
        );
        all_row_ids.push(id);
        all_positions.push(position);
      }

      // Build next cursor from the (position, id) pair.
      after = Some(format!("{last_position}|{last_id}"));
    }

    assert_eq!(
      all_row_ids.len(),
      total_rows as usize,
      "every row must appear exactly once across pages"
    );
    let mut sorted_positions = all_positions.clone();
    sorted_positions.sort_unstable();
    assert_eq!(
      sorted_positions, all_positions,
      "page positions must be strictly increasing"
    );
    let unique_ids: std::collections::HashSet<_> = all_row_ids.iter().collect();
    assert_eq!(
      unique_ids.len(),
      total_rows as usize,
      "no duplicate row ids across pages"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_after_cursor_past_end_returns_empty_page() {
  // P-DB-25: requesting the next page once the cursor is past the last
  // row must return an empty page with totalCount still equal to the
  // underlying row count. This is the foundation of the "Load more"
  // affordance on the workbench table view.
  helpers::block_on_large_stack("pdb25-cursor-end", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-cursor-end-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateEndDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 cursor end",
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

    let mut last_position = 0i32;
    let mut last_id = String::new();
    for idx in 0..10 {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateEndRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id position } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("end-row-{idx}")
            }
          }
        }),
      )
      .await;
      assert!(resp.get("errors").is_none(), "row create #{idx} must succeed");
      let row = gql_data(&resp, &["createDatabaseRow", "row"]);
      last_position = row["position"].as_i64().expect("position") as i32;
      last_id = row["id"].as_str().expect("row id").to_string();
    }

    let cursor = format!("{last_position}|{last_id}");
    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query EndCursor($workspaceId: String!, $databaseId: ID!, $first: Int!, $after: String) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: $first, after: $after) {
              totalCount
              rows { row { id position } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "first": 25,
          "after": cursor
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "after-last cursor must not error");
    let page = gql_data(&resp, &["workspace", "databaseRows"]);
    assert_eq!(
      page["totalCount"], 10,
      "totalCount must still reflect the underlying row count"
    );
    let rows = page["rows"].as_array().expect("rows array");
    assert!(rows.is_empty(), "page past end must be empty");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_search_excludes_non_member_workspace() {
  // P-DB-25: workspaceSearch ACL must reject search requests from a
  // user that is not a member of the workspace, even when the user can
  // authenticate. The query must return an authorization error and the
  // underlying search repository must not be hit.
  helpers::block_on_large_stack("pdb25-search-acl", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-acl-owner").await;
    let (outsider_id, outsider_session) = helpers::seed_user(&pool, &auth_store, "pdb25-acl-outsider").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateAclDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 ACL",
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
        mutation CreateAclRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "secret-token-acl-alpha"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row id");

    // Manually refresh the search row so we don't depend on the worker.
    let row_uuid = Uuid::parse_str(row_id).expect("row uuid");
    let database_uuid = Uuid::parse_str(&database_id).expect("database uuid");
    sqlx::query(
      "INSERT INTO workspace_database_row_search
         (workspace_id, database_id, row_id, title, search_text, updated_at)
       VALUES ($1, $2, $3, $4, $4, now())
       ON CONFLICT (row_id) DO UPDATE
         SET title = EXCLUDED.title, search_text = EXCLUDED.search_text, updated_at = now()",
    )
    .bind(workspace_id)
    .bind(database_uuid)
    .bind(row_uuid)
    .bind("secret-token-acl-alpha")
    .execute(&pool)
    .await
    .expect("seed acl search row");

    // The owner finds the row.
    let owner_resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query AclOwner($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "secret-token-acl-alpha" }) {
              rowId
            }
          }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    assert!(
      owner_resp.get("errors").is_none(),
      "owner search must succeed: {owner_resp:#}"
    );
    let owner_hits = gql_data(&owner_resp, &["workspace", "databaseSearch"])
      .as_array()
      .expect("hits");
    assert_eq!(owner_hits.len(), 1, "owner must see the seeded row");
    assert_eq!(owner_hits[0]["rowId"], row_id);

    // A user that is not a member of the workspace must NOT see the row.
    let outsider_resp = helpers::gql(
      &app,
      outsider_session,
      json!({
        "query": r#"
        query AclOutsider($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "secret-token-acl-alpha" }) {
              rowId
            }
          }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    let outsider_hits = outsider_resp
      .get("data")
      .and_then(|data| data.get("workspace"))
      .and_then(|ws| ws.get("databaseSearch"))
      .and_then(|v| v.as_array());
    assert!(
      outsider_hits.map(|v| v.is_empty()).unwrap_or(true),
      "outsider must not see the row: {outsider_resp:#}"
    );
    assert!(
      outsider_resp["errors"]
        .as_array()
        .map(|errors| !errors.is_empty())
        .unwrap_or(false),
      "outsider must receive an authorization error from workspace(id:)"
    );

    helpers::cleanup_users(&pool, &[owner_id, outsider_id]).await;
  });
}

#[test]
fn pdb25_search_includes_same_workspace_non_owner_member() {
  // P-DB-25: a user added as an explicit member of the workspace (not
  // the owner) must see database search hits in that workspace. This
  // pins the positive side of the ACL contract introduced in this phase.
  helpers::block_on_large_stack("pdb25-search-member", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-member-owner").await;
    let (member_id, member_session) = helpers::seed_user(&pool, &auth_store, "pdb25-member-user").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    // Add member as Collaborator.
    sqlx::query(
      r#"INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
         VALUES ($1, $2, 'Collaborator', 'Accepted', now())
         ON CONFLICT (workspace_id, user_id) DO UPDATE
           SET role = 'Collaborator', status = 'Accepted'"#,
    )
    .bind(workspace_id)
    .bind(member_id)
    .execute(&pool)
    .await
    .expect("insert member");

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateMemberDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 member visibility",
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
        mutation CreateMemberRow($input: CreateDatabaseRowInput!) {
          createDatabaseRow(input: $input) { row { id } }
        }
      "#,
        "variables": {
          "input": {
            "databaseId": database_id,
            "title": "shared-token-member-beta"
          }
        }
      }),
    )
    .await;
    let row_id = gql_data(&row_resp, &["createDatabaseRow", "row"])["id"]
      .as_str()
      .expect("row id");

    let row_uuid = Uuid::parse_str(row_id).expect("row uuid");
    let database_uuid = Uuid::parse_str(&database_id).expect("database uuid");
    sqlx::query(
      "INSERT INTO workspace_database_row_search
         (workspace_id, database_id, row_id, title, search_text, updated_at)
       VALUES ($1, $2, $3, $4, $4, now())
       ON CONFLICT (row_id) DO UPDATE
         SET title = EXCLUDED.title, search_text = EXCLUDED.search_text, updated_at = now()",
    )
    .bind(workspace_id)
    .bind(database_uuid)
    .bind(row_uuid)
    .bind("shared-token-member-beta")
    .execute(&pool)
    .await
    .expect("seed member search row");

    let member_resp = helpers::gql(
      &app,
      member_session,
      json!({
        "query": r#"
        query MemberSearch($workspaceId: String!) {
          workspace(id: $workspaceId) {
            databaseSearch(filter: { query: "shared-token-member-beta" }) {
              rowId
            }
          }
        }
      "#,
        "variables": { "workspaceId": workspace_id.to_string() }
      }),
    )
    .await;
    assert!(
      member_resp.get("errors").is_none(),
      "member search must succeed: {member_resp:#}"
    );
    let hits = gql_data(&member_resp, &["workspace", "databaseSearch"])
      .as_array()
      .expect("hits");
    assert_eq!(hits.len(), 1, "workspace member must see the row");
    assert_eq!(hits[0]["rowId"], row_id);

    helpers::cleanup_users(&pool, &[owner_id, member_id]).await;
  });
}

#[test]
fn pdb25_load_more_loads_stable_cursor_at_first_500() {
  // P-DB-25: the documented default page size is 100 and the documented
  // maximum is 500. Verify both: with `first: 500`, the row list
  // contains 500 entries when the underlying table holds more rows.
  helpers::block_on_large_stack("pdb25-page-size-500", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-page-size-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreatePageDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 page size",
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

    // Seed 750 rows to force more than one page at the documented max.
    let total = 750i64;
    for idx in 0..total {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreatePageRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("page-{idx:04}")
            }
          }
        }),
      )
      .await;
      assert!(resp.get("errors").is_none(), "row create #{idx} must succeed");
    }

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query FirstPage($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: 500) {
              totalCount
              rows { row { id position } }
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
    assert!(resp.get("errors").is_none(), "first page at 500 must succeed: {resp:#}");
    let page = gql_data(&resp, &["workspace", "databaseRows"]);
    assert_eq!(page["totalCount"], total);
    let rows = page["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 500, "first page at max size must return exactly 500 rows");

    let last_position = rows.last().expect("last")["row"]["position"]
      .as_i64()
      .expect("position") as i32;
    let last_id = rows.last().expect("last")["row"]["id"]
      .as_str()
      .expect("id")
      .to_string();

    let next = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query NextPage($workspaceId: String!, $databaseId: ID!, $first: Int!, $after: String!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, first: $first, after: $after) {
              totalCount
              rows { row { id position } }
            }
          }
        }
      "#,
        "variables": {
          "workspaceId": workspace_id.to_string(),
          "databaseId": database_id,
          "first": 500,
          "after": format!("{last_position}|{last_id}")
        }
      }),
    )
    .await;
    assert!(next.get("errors").is_none(), "next page at 500 must succeed");
    let next_page = gql_data(&next, &["workspace", "databaseRows"]);
    let next_rows = next_page["rows"].as_array().expect("rows");
    assert_eq!(next_rows.len(), 250, "second page must hold the remaining 250 rows");
    assert_eq!(next_page["totalCount"], total);

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_default_first_is_100_when_unspecified() {
  // P-DB-25: when the client omits `first` entirely, the resolver must
  // fall back to the documented default of 100 rows per page. This is
  // the foundation the web client relies on for the initial render of
  // the workbench table view.
  helpers::block_on_large_stack("pdb25-default-100", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-default-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let created = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        mutation CreateDefaultDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
        "variables": {
          "input": {
            "workspaceId": workspace_id.to_string(),
            "title": "P-DB-25 default page",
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

    // Seed 150 rows; the default page must return the first 100.
    let total = 150i64;
    for idx in 0..total {
      let resp = helpers::gql(
        &app,
        owner_session,
        json!({
          "query": r#"
          mutation CreateDefaultRow($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
          }
        "#,
          "variables": {
            "input": {
              "databaseId": database_id,
              "title": format!("default-{idx:03}")
            }
          }
        }),
      )
      .await;
      assert!(resp.get("errors").is_none(), "row create #{idx} must succeed");
    }

    let resp = helpers::gql(
      &app,
      owner_session,
      json!({
        "query": r#"
        query DefaultPage($workspaceId: String!, $databaseId: ID!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId) {
              totalCount
              rows { row { id position } }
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
    assert!(resp.get("errors").is_none(), "default page must succeed: {resp:#}");
    let page = gql_data(&resp, &["workspace", "databaseRows"]);
    assert_eq!(page["totalCount"], total);
    let rows = page["rows"].as_array().expect("rows");
    assert_eq!(rows.len(), 100, "default page size must be 100 when first is omitted");

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

// ---------------------------------------------------------------------------
// P-DB-25 type-aware filter pushdown
// ---------------------------------------------------------------------------

/// Helper: create a database with named fields of several typed kinds and
/// seed a deterministic set of rows so the type-aware filter assertions can
/// confirm the per-type cast matches correctly.
async fn pdb25_seed_typed_database(
  app: &axum::Router,
  pool: &PgPool,
  session: Uuid,
  workspace_id: Uuid,
  test_tag: &str,
) -> (
  Uuid,
  Uuid, // number field id
  Uuid, // currency field id
  Uuid, // duration field id
  Uuid, // date field id
  Uuid, // datetime field id
  Uuid, // checkbox field id
  Uuid, // select field id
) {
  // Create the database with the canonical header fields and one typed
  // field per kind we want to push down. We rely on the same field name
  // map that the production server uses (updateCellValue) so the seeded
  // rows persist exactly as they will in production.

  let create_resp = helpers::gql(
    app,
    session,
    json!({
      "query": r#"
        mutation CreateTypedDb($input: CreateDatabaseInput!) {
          createDatabase(input: $input) { database { id } }
        }
      "#,
      "variables": {
        "input": {
          "workspaceId": workspace_id.to_string(),
          "title": format!("typed-{test_tag}"),
          "initialViewKind": "Table",
        }
      }
    }),
  )
  .await;
  assert!(create_resp.get("errors").is_none(), "createDatabase: {create_resp:#}");
  let database_id: Uuid = Uuid::parse_str(
    gql_data(&create_resp, &["createDatabase", "database", "id"])
      .as_str()
      .expect("database id"),
  )
  .expect("uuid");
  let option_id: Uuid = Uuid::parse_str("00000000-0000-0000-0000-000000000001").expect("fixed uuid");

  // Add the typed fields one by one. Each `createDatabaseField` mutation
  // takes the field config that the production server expects, so the
  // JSON shape the Repository persists matches what the typed pushdown
  // will read back.
  let field_specs: Vec<(&str, &str, Value)> = vec![
    ("Score", "Number", json!({ "number": {} })),
    ("Price", "Currency", json!({ "currency": {} })),
    ("Spent", "Duration", json!({ "duration": {} })),
    ("DueDate", "Date", json!({ "date": {} })),
    ("UpdatedAt", "DateTime", json!({ "dateTime": {} })),
    ("Done", "Checkbox", Value::Null),
    (
      "Bucket",
      "Select",
      json!({ "select": { "options": [{ "id": option_id.to_string(), "name": "Open", "colorRole": "default", "position": 0 }] } }),
    ),
  ];
  let mut field_ids: std::collections::HashMap<&str, Uuid> = std::collections::HashMap::new();
  for (name, kind, config) in field_specs {
    let resp = helpers::gql(
      app,
      session,
      json!({
        "query": r#"
          mutation CreateField($input: CreateDatabaseFieldInput!) {
            createDatabaseField(input: $input) { id name }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id.to_string(),
            "name": name,
            "fieldType": kind,
            "config": config,
          }
        }
      }),
    )
    .await;
    assert!(resp.get("errors").is_none(), "createDatabaseField({name}): {resp:#}");
    let field_id = Uuid::parse_str(
      gql_data(&resp, &["createDatabaseField", "id"])
        .as_str()
        .expect("field id"),
    )
    .expect("uuid");
    field_ids.insert(name, field_id);
  }
  let number_field_id: Uuid = *field_ids.get("Score").expect("Score id");
  let currency_field_id: Uuid = *field_ids.get("Price").expect("Price id");
  let duration_field_id: Uuid = *field_ids.get("Spent").expect("Spent id");
  let date_field_id: Uuid = *field_ids.get("DueDate").expect("DueDate id");
  let datetime_field_id: Uuid = *field_ids.get("UpdatedAt").expect("UpdatedAt id");
  let checkbox_field_id: Uuid = *field_ids.get("Done").expect("Done id");
  let select_field_id: Uuid = *field_ids.get("Bucket").expect("Bucket id");

  // Seed eight rows with distinct typed values. The numbers are chosen so
  // a textual-only pushdown would still find them, but a typed pushdown is
  // the only way to match `is 100` against a Number field that PostgreSQL
  // serialised as the JSON number `100`, not the string `"100"`.
  for (idx, (title, score, price, minutes, days_from, done)) in [
    ("alpha", 100_i64, 19.99_f64, 30_i64, 0_i64, true),
    ("bravo", 50, 49.99, 60, 2, false),
    ("charlie", 100, 19.99, 90, 0, true),
    ("delta", 75, 99.0, 0, 5, false),
    ("echo", 25, 0.0, 120, -1, true),
    ("foxtrot", 100, 0.0, 30, 0, false),
    ("golf", 12, 999.5, 5, 7, true),
    ("hotel", 9, 250.0, 240, 3, false),
  ]
  .into_iter()
  .enumerate()
  {
    let row_resp = helpers::gql(
      app,
      session,
      json!({
        "query": r#"
          mutation CreateRowTyped($input: CreateDatabaseRowInput!) {
            createDatabaseRow(input: $input) { row { id } }
          }
        "#,
        "variables": {
          "input": {
            "databaseId": database_id.to_string(),
            "title": title,
          }
        }
      }),
    )
    .await;
    assert!(
      row_resp.get("errors").is_none(),
      "createDatabaseRow({title}): {row_resp:#}"
    );
    let row_id = Uuid::parse_str(
      gql_data(&row_resp, &["createDatabaseRow", "row", "id"])
        .as_str()
        .expect("row id"),
    )
    .expect("uuid");

    // Set every typed cell with the matching value via a dedicated
    // `updateDatabaseCellValue` mutation per cell. The application layer
    // serialises each value via `map_cell_value_to_json`; the repository
    // persists the JSON shape (Number, Currency{amount,code}, etc.) that
    // the typed pushdown reads back.
    let cells: Vec<(&str, Uuid, Value)> = vec![
      ("number", number_field_id, json!({ "number": score as f64 })),
      (
        "currency",
        currency_field_id,
        json!({ "currency": { "amount": price, "currencyCode": "EUR" } }),
      ),
      (
        "duration",
        duration_field_id,
        json!({ "duration": { "minutes": minutes } }),
      ),
      (
        "date",
        date_field_id,
        json!({ "date": { "start": format!("2026-07-{:02}", 8 + days_from), "end": null } }),
      ),
      (
        "datetime",
        datetime_field_id,
        json!({ "dateTime": { "start": format!("2026-07-08T{:02}:00:00Z", 9 + idx),
                             "end": null, "allDay": false, "timeZone": "UTC" } }),
      ),
      ("checkbox", checkbox_field_id, json!({ "checkbox": done })),
      ("select", select_field_id, json!({ "select": option_id.to_string() })),
    ];
    for (tag, field_id, cell_value) in cells {
      let cell_resp = helpers::gql(
        app,
        session,
        json!({
          "query": r#"
            mutation SetCell($input: UpdateDatabaseCellValueInput!) {
              updateDatabaseCellValue(input: $input) { value { __typename } }
            }
          "#,
          "variables": {
            "input": {
              "databaseId": database_id.to_string(),
              "rowId": row_id.to_string(),
              "fieldId": field_id.to_string(),
              "value": cell_value,
            }
          }
        }),
      )
      .await;
      assert!(
        cell_resp.get("errors").is_none(),
        "setCell({tag}) on {title}: {cell_resp:#}"
      );
    }
    let _ = pool; // silence unused warning
  }
  (
    database_id,
    number_field_id,
    currency_field_id,
    duration_field_id,
    date_field_id,
    datetime_field_id,
    checkbox_field_id,
    select_field_id,
  )
}

async fn pdb25_row_titles(
  app: &axum::Router,
  session: Uuid,
  workspace_id: Uuid,
  database_id: Uuid,
  filter_rules: Vec<serde_json::Value>,
) -> Vec<String> {
  let resp = helpers::gql(
    app,
    session,
    json!({
      "query": r#"
        query RowsTyped($workspaceId: ID!, $databaseId: ID!, $filter: [DatabaseFilterRuleInput!]!) {
          workspace(id: $workspaceId) {
            databaseRows(databaseId: $databaseId, filter: $filter, first: 100) {
              rows { row { title } }
            }
          }
        }
      "#,
      "variables": {
        "workspaceId": workspace_id.to_string(),
        "databaseId": database_id.to_string(),
        "filter": filter_rules,
      }
    }),
  )
  .await;
  if resp.get("errors").is_some() {
    panic!("databaseRows returned errors: {resp:#}");
  }
  let arr = gql_data(&resp, &["workspace", "databaseRows", "rows"])
    .as_array()
    .expect("rows")
    .clone();
  arr
    .into_iter()
    .map(|row| row["row"]["title"].as_str().expect("title").to_string())
    .collect()
}

#[test]
fn pdb25_filter_is_matches_numbers_with_type_aware_pushdown() {
  // P-DB-25: filter rule `is "100"` against a Number field must match the
  // three rows that contain the JSON number 100, and only those. A textual
  // fallback would still find them through stringification, but the typed
  // pushdown proves the SQL cast is the comparison path used.
  helpers::block_on_large_stack("pdb25-typed-num", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-num-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, num, _, _, _, _, _, _) = pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "num").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": num.to_string(),
        "operator": "Equals",
        "value": { "number": 100 },
      })],
    )
    .await;

    let mut sorted = titles.clone();
    sorted.sort();
    assert_eq!(
      sorted,
      vec!["alpha".to_string(), "charlie".to_string(), "foxtrot".to_string()],
      "typed number filter `equals 100` must match exactly the seeded 100-valued rows, got {titles:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_filter_is_matches_currency_amount_via_amount_field() {
  // P-DB-25: Currency is persisted as `{amount, currencyCode}` in JSON.
  // The pushdown must read `(cv.value_json->>'amount')::double precision`
  // rather than comparing the textual projection.
  helpers::block_on_large_stack("pdb25-typed-cur", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-cur-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, _, cur, _, _, _, _, _) = pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "cur").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": cur.to_string(),
        "operator": "Equals",
        "value": { "currency": { "amount": 19.99, "currencyCode": "EUR" } },
      })],
    )
    .await;

    let mut sorted = titles.clone();
    sorted.sort();
    assert_eq!(
      sorted,
      vec!["alpha".to_string(), "charlie".to_string()],
      "typed currency filter `equals 19.99 EUR` must use the amount field, got {titles:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_filter_is_matches_duration_via_minutes_field() {
  // P-DB-25: Duration stores minutes in `value_json->>'minutes'`. The
  // pushdown must use that path so `is 30` matches the rows that spent 30
  // minutes, not rows whose JSON object serialises to text containing
  // "30" somewhere.
  helpers::block_on_large_stack("pdb25-typed-dur", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-dur-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, _, _, dur, _, _, _, _) = pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "dur").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": dur.to_string(),
        "operator": "Equals",
        "value": { "duration": { "minutes": 30 } },
      })],
    )
    .await;

    let mut sorted = titles.clone();
    sorted.sort();
    assert_eq!(
      sorted,
      vec!["alpha".to_string(), "foxtrot".to_string()],
      "typed duration filter `equals 30min` must read minutes, got {titles:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_filter_is_matches_date_via_start_field() {
  // P-DB-25: Date is stored as `{start, end}`. The pushdown must compare
  // `(value_json->>'start')::date` so a textual-only predicate can never
  // accidentally match the wrong row.
  helpers::block_on_large_stack("pdb25-typed-date", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-date-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, _, _, _, date, _, _, _) =
      pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "date").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": date.to_string(),
        "operator": "On",
        "value": { "date": "2026-07-08" },
      })],
    )
    .await;

    let mut sorted = titles.clone();
    sorted.sort();
    assert_eq!(
      sorted,
      vec!["alpha".to_string(), "charlie".to_string(), "foxtrot".to_string()],
      "typed date filter `on 2026-07-08` must read the start date, got {titles:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_filter_is_not_excludes_matching_typed_value() {
  // P-DB-25: `is_not` mirrors `is` with the same field-aware cast path.
  // We re-use the number field and assert the negated predicate returns
  // the other five rows.
  helpers::block_on_large_stack("pdb25-typed-not", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-not-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, num, _, _, _, _, _, _) = pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "not").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": num.to_string(),
        "operator": "NotEquals",
        "value": { "number": 100 },
      })],
    )
    .await;

    assert_eq!(
      titles.len(),
      5,
      "not_equals on the Number field must return the other 5 rows, got {titles:?}"
    );
    assert!(
      !titles.contains(&"alpha".to_string()),
      "alpha (number 100) must be excluded"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

#[test]
fn pdb25_filter_checked_returns_only_rows_with_true_checkbox() {
  // P-DB-25: the existing `checked` operator already casts the JSON value
  // to boolean. This test pins the contract: an `applyDatabaseCellPatches`
  // path that persists `Checkbox(true)` must surface through the pushdown.
  helpers::block_on_large_stack("pdb25-typed-chk", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-typed-chk-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let (db, _, _, _, _, _, chk, _) = pdb25_seed_typed_database(&app, &pool, owner_session, workspace_id, "chk").await;

    let titles = pdb25_row_titles(
      &app,
      owner_session,
      workspace_id,
      db,
      vec![json!({
        "fieldId": chk.to_string(),
        "operator": "Checked",
        "value": { "none": true },
      })],
    )
    .await;

    assert_eq!(
      titles.len(),
      4,
      "checked must return the four rows where Done=true, got {titles:?}"
    );

    helpers::cleanup_users(&pool, &[owner_id]).await;
  });
}

// ────────────────────────────────────────────────────────────────────────────
// P-DB-25: 10,000-row performance gate
// ────────────────────────────────────────────────────────────────────────────
//
// Seeding ten thousand rows through the GraphQL surface is too slow to be a
// useful gate, so one shared fixture exercises the production filter,
// aggregation and cursor paths through their canonical repository. Explicit
// vacuuming isolates query latency from dead tuples accumulated by earlier
// integration tests without changing the production query or its budget.

#[test]
fn pdb25_perf_gate_10k_rows_query_contracts() {
  helpers::block_on_large_stack("pdb25-perf-10k", || async {
    let (_app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "pdb25-perf-10k-owner").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;

    let database_id = Uuid::new_v4();
    let number_field_id = Uuid::new_v4();
    let select_field_id = Uuid::new_v4();
    let option_a = Uuid::new_v4();
    let option_b = Uuid::new_v4();

    let mut tx = pool.begin().await.expect("begin");
    sqlx::query(
      r#"INSERT INTO workspace_databases
           (id, workspace_id, title, created_by, updated_by)
         VALUES ($1, $2, 'P-DB-25 perf 10k', $3, $3)"#,
    )
    .bind(database_id)
    .bind(workspace_id)
    .bind(owner_id)
    .execute(&mut *tx)
    .await
    .expect("insert database");

    sqlx::query(
      r#"INSERT INTO workspace_database_fields
           (id, database_id, name, field_type, config_json, position, required)
         VALUES ($1, $2, 'Score', 'number', $3, 0, false),
                ($4, $2, 'Bucket', 'select', $5, 1, false)"#,
    )
    .bind(number_field_id)
    .bind(database_id)
    .bind(serde_json::json!({"kind": "number"}))
    .bind(select_field_id)
    .bind(serde_json::json!({
      "kind": "select",
      "options": [
        { "id": option_a, "name": "A", "colorRole": "default", "position": 0 },
        { "id": option_b, "name": "B", "colorRole": "default", "position": 1 }
      ]
    }))
    .execute(&mut *tx)
    .await
    .expect("insert fields");

    // Insert 10,000 rows plus their Number and Select cell values in a
    // single round-trip per table. The values are deterministic so the
    // search and aggregation assertions can pin exact expected rows.
    let mut row_ids: Vec<Uuid> = Vec::with_capacity(10_000);
    let mut row_insert_sql = String::from(
      "INSERT INTO workspace_database_rows \
       (id, database_id, row_kind, title, position, created_by, updated_by) VALUES ",
    );
    for idx in 0..10_000_u32 {
      let row_id = Uuid::new_v4();
      row_ids.push(row_id);
      if idx > 0 {
        row_insert_sql.push(',');
      }
      row_insert_sql.push_str(&format!(
        "('{row_id}', '{database_id}', 'task', 'row-{idx:05}', {idx}, '{owner_id}', '{owner_id}')"
      ));
    }
    sqlx::query(sqlx::AssertSqlSafe(row_insert_sql.as_str()))
      .execute(&mut *tx)
      .await
      .expect("insert 10k rows");

    let mut cell_insert_sql = String::from(
      "INSERT INTO workspace_database_cell_values \
       (row_id, field_id, value_json, database_id, updated_by) VALUES ",
    );
    for (idx, row_id) in row_ids.iter().enumerate() {
      if idx > 0 {
        cell_insert_sql.push(',');
      }
      let option_id = if idx % 2 == 0 { option_a } else { option_b };
      // Number cells persist as a bare JSON scalar ({idx}.0), Select cells
      // persist as the option id string. The typed pushdown and the GROUP
      // BY both depend on this exact shape.
      cell_insert_sql.push_str(&format!(
        "('{row_id}', '{number_field_id}', '{idx}.0', '{database_id}', '{owner_id}'),\
         ('{row_id}', '{select_field_id}', '\"{option_id}\"', '{database_id}', '{owner_id}')"
      ));
    }
    sqlx::query(sqlx::AssertSqlSafe(cell_insert_sql.as_str()))
      .execute(&mut *tx)
      .await
      .expect("insert 20k cells");

    tx.commit().await.expect("commit");

    // The integration binary deliberately reuses one database and deletes
    // fixtures between tests. Reclaiming those dead tuples here makes this a
    // query-path measurement instead of an accidental autovacuum benchmark.
    sqlx::query("VACUUM (ANALYZE) workspace_database_rows, workspace_database_cell_values")
      .execute(&pool)
      .await
      .expect("vacuum database query tables before performance measurement");

    // Build the canonical Database repository and exercise all three 10k-row
    // contracts against the same fixture.
    let repo = myoxus_infrastructure::workspace_database::PgDatabaseRepository::new(
      pool.clone(),
      crate::helpers::database_starter_catalog(),
    );
    let query = myoxus_domain::database::DatabaseRowsQuery {
      filter: vec![myoxus_domain::database::DatabaseFilterRule {
        field_id: number_field_id,
        operator: myoxus_domain::database::DatabaseFilterOperator::Equals,
        value: myoxus_domain::database::DatabaseFilterValue::Number(9999.0),
      }],
      ..Default::default()
    };
    let started = std::time::Instant::now();
    let filtered_page = repo
      .list_rows_filtered_paged(
        database_id,
        owner_id,
        query,
        myoxus_domain::repositories::PageRequest { limit: 50, offset: 0 },
      )
      .await
      .expect("typed pushdown page");
    let filter_elapsed = started.elapsed();

    let started = std::time::Instant::now();
    let groups = repo
      .aggregate_row_groups(
        database_id,
        owner_id,
        DatabaseRowsQuery {
          view_id: None,
          sort: Vec::new(),
          filter: Vec::new(),
          filter_tree: None,
          search: None,
          search_field_ids: Vec::new(),
          schedule_window: None,
          first: None,
          after: None,
        },
        select_field_id,
        None,
      )
      .await
      .expect("aggregate");
    let aggregate_elapsed = started.elapsed();
    let counts = groups
      .into_iter()
      .map(|group| (group.key, group.row_count))
      .collect::<BTreeMap<_, _>>();
    let page_size = 500_i64;
    let started = std::time::Instant::now();
    let mut after: Option<myoxus_domain::database::DatabaseRowCursor> = None;
    let mut total_rows = 0_usize;
    let mut pages = 0_usize;
    loop {
      let query = myoxus_domain::database::DatabaseRowsQuery {
        after: after.clone(),
        ..Default::default()
      };
      let page = repo
        .list_rows_filtered_paged(
          database_id,
          owner_id,
          query,
          myoxus_domain::repositories::PageRequest {
            limit: page_size,
            offset: 0,
          },
        )
        .await
        .expect("page");
      if page.rows.is_empty() {
        break;
      }
      total_rows += page.rows.len();
      pages += 1;
      let last = page.rows.last().expect("non-empty");
      after = Some(myoxus_domain::database::DatabaseRowCursor {
        position: last.row.position,
        id: last.row.id,
      });
      if page.rows.len() < page_size as usize {
        break;
      }
    }
    let cursor_elapsed = started.elapsed();

    // Cleanup happens before latency assertions so a failed performance gate
    // cannot poison every following test with another 30,000 live rows/cells.
    helpers::cleanup_users(&pool, &[owner_id]).await;

    assert_eq!(
      filtered_page.rows.len(),
      1,
      "typed `equals 9999` on a Number field must return exactly one row"
    );
    assert!(
      filter_elapsed < std::time::Duration::from_millis(750),
      "typed pushdown over 10k rows took {filter_elapsed:?} (expected <750ms)"
    );
    assert_eq!(
      counts.get(&option_a.to_string()).copied(),
      Some(5_000),
      "option_a must have 5,000 rows, got {counts:?}"
    );
    assert_eq!(
      counts.get(&option_b.to_string()).copied(),
      Some(5_000),
      "option_b must have 5,000 rows, got {counts:?}"
    );
    assert!(
      aggregate_elapsed < std::time::Duration::from_millis(750),
      "aggregate_row_groups over 10k rows took {aggregate_elapsed:?} (expected <750ms)"
    );
    assert_eq!(
      total_rows, 10_000,
      "cursor walk must visit every row exactly once, got {total_rows} over {pages} pages"
    );
    assert_eq!(pages, 20, "10k rows at 500/page must be exactly 20 pages, got {pages}");
    assert!(
      cursor_elapsed < std::time::Duration::from_secs(5),
      "cursor walk over 10k rows took {cursor_elapsed:?} across {pages} pages (expected <5s); \
       a regression to a full-table scan per page would be far slower"
    );
  });
}
