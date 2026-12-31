//! Compatibility tests for the workspace-doc REST endpoints (fetch, history, render).
use crate::helpers;

use std::sync::Arc;

use axum::{
  body::Body,
  http::Request,
  http::{StatusCode, header::COOKIE},
};
use http_body_util::BodyExt;
use myoxus_application::doc::DocService;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use serde_json::Value;
use sqlx::{PgPool, Row};
use tower::ServiceExt;
use uuid::Uuid;

/// Returns (app, pool, auth_store) — no global DB wipe so parallel tests are safe.
async fn setup_clean_app() -> (axum::Router, PgPool, Arc<SqlxAuthStore>) {
  helpers::setup_app().await
}

/// Creates an admin user + session and returns `(cookie_string, user_id)`.
///
/// Uses helper-based session creation (no setup endpoint) so it works even when
/// other tests have already seeded admin users into the DB.
async fn bootstrap_admin_session(pool: &PgPool, auth_store: &Arc<SqlxAuthStore>) -> (String, Uuid) {
  let (user_id, session_id) = helpers::seed_admin(pool, auth_store).await;
  let cookie = format!("affine_session={session_id}");
  (cookie, user_id)
}

#[test]
fn rpc_markdown_projects_the_shared_fixture_from_snapshot_and_tail() {
  helpers::block_on_large_stack("rpc-markdown-shared-fixture", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_id) = bootstrap_admin_session(&pool, &auth_store).await;
    let workspace_id = helpers::create_workspace(&pool, user_id).await;
    let doc_id = Uuid::new_v4();
    let external_id = "MarkdownPipelineFixture9xK";
    let source = include_str!(concat!(
      env!("CARGO_MANIFEST_DIR"),
      "/../../../build/fixtures/seed-documents/complex/03-operations-runbook-fixture.md"
    ));
    let snapshot = myoxus_application::markdown::prepare_markdown_import("RPC fixture", source)
      .expect("prepare shared fixture")
      .yjs_binary;
    let tail = yjs::apply_document_mutation(
      &snapshot,
      &yjs::DocumentMutation::AppendBlocks {
        fragment: myoxus_application::doc::document_fragment_from_markdown("Later update payload")
          .expect("prepare tail fragment"),
      },
    )
    .expect("build later update")
    .delta;

    sqlx::query(
      "INSERT INTO docs (id, external_id, workspace_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, 'RPC fixture', $4, $4)",
    )
    .bind(doc_id)
    .bind(external_id)
    .bind(workspace_id)
    .bind(user_id)
    .execute(&pool)
    .await
    .expect("insert fixture document");
    sqlx::query(
      "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence)
       VALUES ($1, $2, $3, 0)",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(snapshot)
    .execute(&pool)
    .await
    .expect("insert fixture snapshot");
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3, 1)",
    )
    .bind(doc_id)
    .bind(workspace_id)
    .bind(tail)
    .execute(&pool)
    .await
    .expect("insert fixture tail");

    let markdown = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(format!("/rpc/workspaces/{workspace_id}/docs/{external_id}/markdown"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("Markdown request"),
      )
      .await
      .expect("Markdown response");
    assert_eq!(markdown.status(), StatusCode::OK);
    let markdown = String::from_utf8(
      markdown
        .into_body()
        .collect()
        .await
        .expect("collect Markdown")
        .to_bytes()
        .to_vec(),
    )
    .expect("UTF-8 Markdown");
    assert!(markdown.starts_with("# RPC fixture\n\n"));
    assert!(markdown.contains("| :--- | :---: | ---: | --- |"));
    assert!(markdown.contains("```mermaid"));
    assert!(markdown.contains("Later update payload"));

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[user_id]).await;
  });
}

#[test]
fn workspace_docs_history_and_comment_attachment_routes_are_functional() {
  helpers::block_on_large_stack("workspace-docs-history-and-attachments", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_uuid) = bootstrap_admin_session(&pool, &auth_store).await;

    let create_ws_query = r#"{"query":"mutation { auth { createWorkspace { id } } }"}"#;
    let ws_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/graphql")
          .header("content-type", "application/json")
          .header(COOKIE, &session_cookie)
          .body(Body::from(create_ws_query))
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(ws_response.status(), 200);
    let ws_body = ws_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    let ws_json: Value = serde_json::from_slice(&ws_body).expect("JSON parse failed");
    let workspace_id = ws_json["data"]["auth"]["createWorkspace"]["id"]
      .as_str()
      .expect("workspace id")
      .to_string();
    let workspace_uuid = uuid::Uuid::parse_str(&workspace_id).expect("UUID parse failed");

    let doc_uuid = uuid::Uuid::new_v4();
    let doc_payload = yjs::merge_updates(Vec::new()).expect("valid empty yjs update");
    let history_payload = vec![9_u8, 8, 7];
    // The workspace root doc is created by `createWorkspace` with id = workspace_uuid.
    // Insert its content as a doc_update (not a snapshot), which is the normal state
    // after the client's first sync push — root docs rarely reach the 500-update
    // compaction threshold needed to create a snapshot.
    let root_doc_update = yjs::create_initial_workspace_doc("Root Doc Name");
    // merged_doc_payload re-encodes through merge_updates, so pre-compute the expected output.
    let root_doc_payload = yjs::merge_updates(vec![root_doc_update.clone()]).expect("merge root doc");
    let root_history_payload = vec![1_u8, 2, 3];
    sqlx::query(
      r#"
      INSERT INTO docs (id, workspace_id, title, meta, is_workspace_root, public_mode, created_by, updated_by)
      VALUES ($1, $2, $3, '{}'::jsonb, false, 'page', $4, $4)
    "#,
    )
    .bind(doc_uuid)
    .bind(workspace_uuid)
    .bind("REST Compat Doc")
    .bind(user_uuid)
    .execute(&pool)
    .await
    .expect("test setup");
    // Child doc gets a snapshot (simulating compaction after many edits).
    sqlx::query(
      r#"
      INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at)
      VALUES ($1, $2, $3, 0, now())
    "#,
    )
    .bind(doc_uuid)
    .bind(workspace_uuid)
    .bind(doc_payload.clone())
    .execute(&pool)
    .await
    .expect("test setup");
    // Root doc only has a doc_update (no snapshot) — this is the normal state for
    // workspace root docs.  Before the fix (P101-ELECTRON-01), the alias resolver
    // would incorrectly prefer the child doc (which has a snapshot) over the root
    // doc, causing the workspace name/avatar to be missing.
    sqlx::query(
      r#"
      INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
      VALUES ($1, $1, $2, 1)
      ON CONFLICT DO NOTHING
    "#,
    )
    .bind(workspace_uuid)
    .bind(root_doc_update)
    .execute(&pool)
    .await
    .expect("test setup");
    let history_id: i64 = sqlx::query_scalar(
      r#"
      INSERT INTO doc_histories (doc_id, workspace_id, snapshot, created_at)
      VALUES ($1, $2, $3, now() - interval '5 minutes')
      RETURNING id
    "#,
    )
    .bind(doc_uuid)
    .bind(workspace_uuid)
    .bind(history_payload.clone())
    .fetch_one(&pool)
    .await
    .expect("test setup");
    sqlx::query(
      r#"
      INSERT INTO doc_histories (doc_id, workspace_id, snapshot, created_at)
      VALUES ($1, $2, $3, now() - interval '4 minutes')
    "#,
    )
    .bind(workspace_uuid)
    .bind(workspace_uuid)
    .bind(root_history_payload.clone())
    .execute(&pool)
    .await
    .expect("test setup");

    let attachment_key = "att.bin";
    let attachment_payload = b"attachment-payload".to_vec();
    let storage_path = format!("./test-storage/{workspace_uuid}/{attachment_key}");
    if let Some(parent) = std::path::Path::new(&storage_path).parent() {
      std::fs::create_dir_all(parent).expect("create_dir_all failed");
    }
    std::fs::write(&storage_path, &attachment_payload).expect("fs::write failed");
    sqlx::query(
      r#"
      INSERT INTO comment_attachments (workspace_id, doc_id, storage_key, mime_type, size_bytes, created_by)
      VALUES ($1, $2, $3, $4, $5, $6)
    "#,
    )
    .bind(workspace_uuid)
    .bind(doc_uuid)
    .bind(attachment_key)
    .bind("application/octet-stream")
    .bind(attachment_payload.len() as i64)
    .bind(user_uuid)
    .execute(&pool)
    .await
    .expect("test setup");

    let doc_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/api/workspaces/{workspace_uuid}/docs/{doc_uuid}"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(doc_response.status(), 200);
    assert_eq!(
      doc_response.headers().get("publish-mode").and_then(|v| v.to_str().ok()),
      Some("page")
    );
    let doc_body = doc_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    assert_eq!(doc_body.to_vec(), doc_payload);

    let workspace_alias_doc_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/api/workspaces/{workspace_uuid}/docs/{workspace_uuid}"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(workspace_alias_doc_response.status(), 200);
    assert_eq!(
      workspace_alias_doc_response
        .headers()
        .get("publish-mode")
        .and_then(|v| v.to_str().ok()),
      Some("page")
    );
    let workspace_alias_body = workspace_alias_doc_response
      .into_body()
      .collect()
      .await
      .expect("test setup")
      .to_bytes();
    assert_eq!(workspace_alias_body.to_vec(), root_doc_payload);

    let timestamp_row = sqlx::query("SELECT EXTRACT(EPOCH FROM now())::bigint * 1000 AS ts")
      .fetch_one(&pool)
      .await
      .expect("test setup");
    let timestamp_ms = timestamp_row.get::<i64, _>("ts");
    let history_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!(
            "/api/workspaces/{workspace_uuid}/docs/{doc_uuid}/histories/{timestamp_ms}"
          ))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(history_response.status(), 200);
    let history_body = history_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    assert_eq!(history_body.to_vec(), history_payload);

    let exact_response = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(format!(
            "/api/workspaces/{workspace_uuid}/docs/{doc_uuid}/histories/by-id/{history_id}"
          ))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(exact_response.status(), 200);
    assert_eq!(
      exact_response.into_body().collect().await.unwrap().to_bytes().as_ref(),
      history_payload.as_slice()
    );

    // Read access to both documents does not make their snapshot IDs interchangeable.
    for (guid, id, expected) in [
      (workspace_uuid, history_id.to_string(), 404),
      (doc_uuid, "not-an-id".to_string(), 400),
    ] {
      let response = app
        .clone()
        .oneshot(
          Request::builder()
            .uri(format!(
              "/api/workspaces/{workspace_uuid}/docs/{guid}/histories/by-id/{id}"
            ))
            .header(COOKIE, &session_cookie)
            .body(Body::empty())
            .unwrap(),
        )
        .await
        .unwrap();
      assert_eq!(response.status(), expected);
    }

    let workspace_alias_history = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!(
            "/api/workspaces/{workspace_uuid}/docs/{workspace_uuid}/histories/{timestamp_ms}"
          ))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(workspace_alias_history.status(), 200);
    let workspace_alias_history_body = workspace_alias_history
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    assert_eq!(workspace_alias_history_body.to_vec(), root_history_payload);

    let attachment_response = app
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!(
            "/api/workspaces/{workspace_uuid}/docs/{doc_uuid}/comment-attachments/{attachment_key}"
          ))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(attachment_response.status(), 200);
    let attachment_body = attachment_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    assert_eq!(attachment_body.to_vec(), attachment_payload);
  });
}

#[test]
fn workspace_doc_lists_hide_non_root_docs_without_snapshot_or_update() {
  helpers::block_on_large_stack("workspace-doc-list-content-filter", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_uuid) = bootstrap_admin_session(&pool, &auth_store).await;
    let workspace_uuid = helpers::create_workspace(&pool, user_uuid).await;
    let empty_doc = Uuid::new_v4();
    let content_doc = Uuid::new_v4();

    sqlx::query(
      r#"
      INSERT INTO docs (id, workspace_id, title, meta, is_workspace_root, created_by, updated_by)
      VALUES
        ($1, $3, 'empty-list-regression', '{}'::jsonb, false, $4, $4),
        ($2, $3, 'content-list-regression', '{}'::jsonb, false, $4, $4)
    "#,
    )
    .bind(empty_doc)
    .bind(content_doc)
    .bind(workspace_uuid)
    .bind(user_uuid)
    .execute(&pool)
    .await
    .expect("seed docs");

    sqlx::query("INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence) VALUES ($1, $2, $3, 0)")
      .bind(content_doc)
      .bind(workspace_uuid)
      .bind(vec![1_u8, 2, 3])
      .execute(&pool)
      .await
      .expect("seed content snapshot");
    sqlx::query(
    "INSERT INTO search_content (workspace_id, doc_id, title, plain_text) VALUES ($1, $2, 'content-list-regression', 'visible content')",
  )
  .bind(workspace_uuid)
  .bind(content_doc)
  .execute(&pool)
  .await
  .expect("seed search document");

    let service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
    let docs = service
      .list_workspace_docs(workspace_uuid, 50, 0)
      .await
      .expect("list workspace docs");
    assert!(
      docs.iter().any(|doc| doc.id == content_doc),
      "doc with content must remain visible in repository list"
    );
    assert!(
      docs.iter().all(|doc| doc.id != empty_doc),
      "non-root doc without snapshot/update must not be exposed as loadable"
    );

    let response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/rpc/workspaces/{workspace_uuid}/content"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("build content request"),
      )
      .await
      .expect("content request");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response
      .into_body()
      .collect()
      .await
      .expect("collect content response")
      .to_bytes();
    let payload: Value = serde_json::from_slice(&body).expect("content response json");
    let doc_ids = payload["docs"]
      .as_array()
      .expect("docs array")
      .iter()
      .map(|doc| doc["externalId"].as_str().expect("externalId").to_string())
      .collect::<Vec<_>>();
    assert!(
      doc_ids.contains(&content_doc.to_string()),
      "content doc must remain in RPC content list: {doc_ids:?}"
    );
    assert!(
      !doc_ids.contains(&empty_doc.to_string()),
      "empty non-root doc must not appear in RPC content list: {doc_ids:?}"
    );

    helpers::cleanup_workspaces(&pool, &[workspace_uuid]).await;
    helpers::cleanup_users(&pool, &[user_uuid]).await;
  });
}

#[test]
fn workspace_content_roundtrips_only_external_document_keys() {
  helpers::block_on_large_stack("workspace-content-external-keys", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_id) = bootstrap_admin_session(&pool, &auth_store).await;
    let workspace_id = helpers::create_workspace(&pool, user_id).await;
    let uuid_default_id = Uuid::new_v4();
    let nano_internal_id = Uuid::new_v4();
    let nano_external_id = "p02b-NanoRouteKey5qL8vN";
    let collision_decoy_internal_id = Uuid::new_v4();
    let collision_target_internal_id = Uuid::new_v4();
    let collision_external_id = collision_decoy_internal_id.to_string();

    for (id, external_id, title, plain_text) in [
      (
        uuid_default_id,
        uuid_default_id.to_string(),
        "P02B UUID Default",
        "uuid default content",
      ),
      (
        nano_internal_id,
        nano_external_id.to_string(),
        "P02B Nano",
        "nano content",
      ),
      (
        collision_decoy_internal_id,
        "p02b-collision-decoy".to_string(),
        "P02B Collision Decoy",
        "collision decoy content",
      ),
      (
        collision_target_internal_id,
        collision_external_id.clone(),
        "P02B Collision Target",
        "collision target content",
      ),
    ] {
      sqlx::query(
        "INSERT INTO docs
           (id, external_id, workspace_id, title, is_workspace_root, created_by, updated_by)
         VALUES ($1, $2, $3, $4, false, $5, $5)",
      )
      .bind(id)
      .bind(&external_id)
      .bind(workspace_id)
      .bind(title)
      .bind(user_id)
      .execute(&pool)
      .await
      .expect("insert P02B document");
      sqlx::query(
        "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence)
         VALUES ($1, $2, $3, 0)",
      )
      .bind(id)
      .bind(workspace_id)
      .bind(vec![1_u8])
      .execute(&pool)
      .await
      .expect("insert P02B content marker");
      sqlx::query(
        "INSERT INTO search_content (workspace_id, doc_id, title, plain_text)
         VALUES ($1, $2, $3, $4)",
      )
      .bind(workspace_id)
      .bind(id)
      .bind(title)
      .bind(plain_text)
      .execute(&pool)
      .await
      .expect("insert P02B search content");
    }

    let list_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/rpc/workspaces/{workspace_id}/content"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("build workspace-content request"),
      )
      .await
      .expect("workspace-content response");
    assert_eq!(list_response.status(), StatusCode::OK);
    let list_body = list_response
      .into_body()
      .collect()
      .await
      .expect("collect workspace-content response")
      .to_bytes();
    let list: Value = serde_json::from_slice(&list_body).expect("workspace-content JSON");
    assert_eq!(
      list
        .as_object()
        .expect("workspace-content object")
        .keys()
        .map(String::as_str)
        .collect::<std::collections::BTreeSet<_>>(),
      ["docs", "workspaceId"]
        .into_iter()
        .collect::<std::collections::BTreeSet<_>>()
    );
    assert_eq!(list["workspaceId"], workspace_id.to_string());

    for (expected_key, expected_title) in [
      (uuid_default_id.to_string(), "P02B UUID Default"),
      (nano_external_id.to_string(), "P02B Nano"),
      (collision_external_id, "P02B Collision Target"),
    ] {
      let listed = list["docs"]
        .as_array()
        .expect("workspace-content docs")
        .iter()
        .find(|doc| doc["externalId"] == expected_key)
        .unwrap_or_else(|| panic!("missing external document key {expected_key}: {list}"));
      assert_eq!(listed["externalId"], expected_key);
      assert_eq!(listed["docId"], listed["externalId"], "legacy alias drifted");
      assert_eq!(listed["workspaceId"], workspace_id.to_string());
      assert_eq!(listed["title"], expected_title);
      assert!(listed["updatedAt"].is_string());
      assert_eq!(
        listed
          .as_object()
          .expect("workspace-content document")
          .keys()
          .map(String::as_str)
          .collect::<std::collections::BTreeSet<_>>(),
        ["docId", "externalId", "plainText", "title", "updatedAt", "workspaceId"]
          .into_iter()
          .collect::<std::collections::BTreeSet<_>>(),
        "RPC response shape changed"
      );

      // Canonical consumers feed externalId back into the unchanged route.
      let direct_response = app
        .clone()
        .oneshot(
          Request::builder()
            .method("GET")
            .uri(format!("/rpc/workspaces/{workspace_id}/docs/{expected_key}/content"))
            .header(COOKIE, &session_cookie)
            .body(Body::empty())
            .expect("build direct content request"),
        )
        .await
        .expect("direct content response");
      assert_eq!(direct_response.status(), StatusCode::OK);
      let direct_body = direct_response
        .into_body()
        .collect()
        .await
        .expect("collect direct content response")
        .to_bytes();
      let direct: Value = serde_json::from_slice(&direct_body).expect("direct content JSON");
      assert_eq!(&direct, listed, "listed externalId did not round-trip unchanged");

      // A stale 0.41.7 consumer still reads docId and must reach the byte-identical response.
      let legacy_key = listed["docId"].as_str().expect("legacy docId");
      let legacy_response = app
        .clone()
        .oneshot(
          Request::builder()
            .method("GET")
            .uri(format!("/rpc/workspaces/{workspace_id}/docs/{legacy_key}/content"))
            .header(COOKIE, &session_cookie)
            .body(Body::empty())
            .expect("build legacy direct content request"),
        )
        .await
        .expect("legacy direct content response");
      assert_eq!(legacy_response.status(), StatusCode::OK);
      let legacy_body = legacy_response
        .into_body()
        .collect()
        .await
        .expect("collect legacy direct content response")
        .to_bytes();
      assert_eq!(legacy_body, direct_body, "legacy docId response changed response bytes");
    }

    assert!(
      !String::from_utf8_lossy(&list_body).contains(&nano_internal_id.to_string()),
      "workspace-content leaked the NanoID document's internal UUID"
    );
    assert!(
      !String::from_utf8_lossy(&list_body).contains(&collision_target_internal_id.to_string()),
      "workspace-content leaked the UUID-shaped collision target's internal UUID"
    );

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[user_id]).await;
  });
}

#[test]
fn workspace_pseudo_db_doc_requests_return_not_found_instead_of_bad_request() {
  helpers::block_on_large_stack("workspace-pseudo-db-doc-404", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_id) = bootstrap_admin_session(&pool, &auth_store).await;

    let create_ws_query = r#"{"query":"mutation { auth { createWorkspace { id } } }"}"#;
    let ws_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/graphql")
          .header("content-type", "application/json")
          .header(COOKIE, &session_cookie)
          .body(Body::from(create_ws_query))
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(ws_response.status(), StatusCode::OK);
    let ws_body = ws_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    let ws_json: Value = serde_json::from_slice(&ws_body).expect("JSON parse failed");
    let workspace_id = ws_json["data"]["auth"]["createWorkspace"]["id"]
      .as_str()
      .expect("workspace id")
      .to_string();
    let workspace_uuid = Uuid::parse_str(&workspace_id).expect("workspace uuid");

    let response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/api/workspaces/{workspace_id}/docs/db$docProperties"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(
      response.status(),
      StatusCode::NOT_FOUND,
      "db$ pseudo docs are internal sync projections and must not be served as REST document content"
    );

    let rpc_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/rpc/workspaces/{workspace_id}/docs/db$docProperties"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(rpc_response.status(), StatusCode::NOT_FOUND);

    for method in ["POST", "PUT", "PATCH"] {
      let rest_write = app
        .clone()
        .oneshot(
          Request::builder()
            .method(method)
            .uri(format!("/api/workspaces/{workspace_id}/docs/db$docProperties"))
            .header("content-type", "application/json")
            .header(COOKIE, &session_cookie)
            .body(Body::from(
              r#"{"createdAt":"2001-01-01T00:00:00Z","updatedBy":"00000000-0000-0000-0000-000000000000"}"#,
            ))
            .expect("test setup"),
        )
        .await
        .expect("test setup");
      assert_eq!(
        rest_write.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "REST db$docProperties must not expose a write surface for system facts via {method}"
      );

      let rpc_write = app
        .clone()
        .oneshot(
          Request::builder()
            .method(method)
            .uri(format!("/rpc/workspaces/{workspace_id}/docs/db$docProperties"))
            .header("content-type", "application/json")
            .header(COOKIE, &session_cookie)
            .body(Body::from(
              r#"{"createdAt":"2001-01-01T00:00:00Z","updatedBy":"00000000-0000-0000-0000-000000000000"}"#,
            ))
            .expect("test setup"),
        )
        .await
        .expect("test setup");
      assert_eq!(
        rpc_write.status(),
        StatusCode::METHOD_NOT_ALLOWED,
        "RPC db$docProperties must not expose a write surface for system facts via {method}"
      );
    }

    helpers::cleanup_workspaces(&pool, &[workspace_uuid]).await;
    helpers::cleanup_users(&pool, &[user_id]).await;
  });
}

#[test]
fn workspace_alias_doc_returns_empty_payload_when_root_doc_has_no_snapshot() {
  helpers::block_on_large_stack("workspace-alias-empty-root-doc", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, _user_id) = bootstrap_admin_session(&pool, &auth_store).await;

    let create_ws_query = r#"{"query":"mutation { auth { createWorkspace { id } } }"}"#;
    let ws_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/graphql")
          .header("content-type", "application/json")
          .header(COOKIE, &session_cookie)
          .body(Body::from(create_ws_query))
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(ws_response.status(), StatusCode::OK);
    let ws_body = ws_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    let ws_json: Value = serde_json::from_slice(&ws_body).expect("JSON parse failed");
    let workspace_id = ws_json["data"]["auth"]["createWorkspace"]["id"]
      .as_str()
      .expect("workspace id")
      .to_string();

    let response = app
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/api/workspaces/{workspace_id}/docs/{workspace_id}"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    assert!(body.is_empty());
  });
}

/// P101-ELECTRON-01: When the root doc has only doc_updates (no snapshot) and
/// a child doc has a snapshot, requesting `docs/{workspace_id}` must return
/// the root doc's content — not the child doc's.
///
/// Before the fix, `resolve_workspace_doc_alias` prioritized docs with
/// snapshots over the actual root doc, so the client received the wrong Yjs
/// binary and couldn't extract workspace name/avatar from the `meta` Y.Map.
#[test]
fn inv_p101_root_doc_returned_even_when_child_has_snapshot() {
  helpers::block_on_large_stack("workspace-root-doc-alias-priority", || async {
    let (app, pool, auth_store) = setup_clean_app().await;
    let (session_cookie, user_uuid) = bootstrap_admin_session(&pool, &auth_store).await;

    let create_ws_query = r#"{"query":"mutation { auth { createWorkspace { id } } }"}"#;
    let ws_response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri("/graphql")
          .header("content-type", "application/json")
          .header(COOKIE, &session_cookie)
          .body(Body::from(create_ws_query))
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(ws_response.status(), StatusCode::OK);
    let ws_body = ws_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    let ws_json: Value = serde_json::from_slice(&ws_body).expect("JSON parse failed");
    let workspace_id = ws_json["data"]["auth"]["createWorkspace"]["id"]
      .as_str()
      .expect("workspace id")
      .to_string();
    let workspace_uuid = uuid::Uuid::parse_str(&workspace_id).expect("UUID parse");

    // Insert root doc content as a doc_update (the normal state — root docs
    // rarely get compacted into snapshots).
    let root_update = yjs::create_initial_workspace_doc("My Workspace");
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $1, $2, 1) ON CONFLICT DO NOTHING",
    )
    .bind(workspace_uuid)
    .bind(&root_update)
    .execute(&pool)
    .await
    .expect("insert root doc update");

    // Create a child doc WITH a snapshot (simulating a heavily-edited page).
    let child_uuid = uuid::Uuid::new_v4();
    let child_payload = yjs::merge_updates(Vec::new()).expect("empty yjs");
    sqlx::query(
    "INSERT INTO docs (id, workspace_id, title, meta, is_workspace_root, created_by, updated_by) VALUES ($1, $2, 'Child', '{}'::jsonb, false, $3, $3)",
  )
  .bind(child_uuid)
  .bind(workspace_uuid)
  .bind(user_uuid)
  .execute(&pool)
  .await
  .expect("insert child doc");
    sqlx::query(
    "INSERT INTO doc_snapshots (doc_id, workspace_id, payload, last_sequence, updated_at) VALUES ($1, $2, $3, 0, now())",
  )
  .bind(child_uuid)
  .bind(workspace_uuid)
  .bind(&child_payload)
  .execute(&pool)
  .await
  .expect("insert child snapshot");

    // Request docs/{workspace_id} — must return root doc content, not child.
    let response = app
      .oneshot(
        Request::builder()
          .method("GET")
          .uri(format!("/api/workspaces/{workspace_uuid}/docs/{workspace_uuid}"))
          .header(COOKIE, &session_cookie)
          .body(Body::empty())
          .expect("test setup"),
      )
      .await
      .expect("test setup");
    assert_eq!(response.status(), StatusCode::OK);
    let body = response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes();
    // The body must NOT be empty (root doc has content) and must NOT equal the
    // child doc payload (which would mean the alias resolved to the wrong doc).
    assert!(!body.is_empty(), "root doc body must not be empty");
    assert_ne!(body.to_vec(), child_payload, "must return root doc, not child doc");
  });
}

#[test]
fn dko11_okf_bundle_http_preview_and_export_support_workspace_and_folder_subtrees() {
  helpers::block_on_large_stack("dko11-okf-bundle-http-export", || async {
    use myoxus_application::organizer::{
      CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService,
    };
    use myoxus_application::workspace_export::OkfBundleExportService;
    use myoxus_application::workspace_overview::WorkspaceOverviewStore;
    use std::io::{Cursor, Read};

    let (_, pool, auth_store, state) = helpers::setup_app_with_state().await;
    let starter_catalog = helpers::database_starter_catalog();
    let workspace_store: Arc<dyn myoxus_application::workspace::WorkspaceStore> = Arc::new(
      myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), starter_catalog.clone()),
    );
    let metadata_service = Arc::new(myoxus_application::document_metadata::DocumentMetadataService::new(
      Arc::new(myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository::new(pool.clone())),
    ));
    let tag_repo: Arc<dyn myoxus_domain::workspace_tags::WorkspaceTagRepository> = Arc::new(
      myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository::new(pool.clone(), starter_catalog),
    );
    let overview_store: Arc<dyn WorkspaceOverviewStore> =
      Arc::new(myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore::new(pool.clone()));
    let version_repo: Arc<dyn myoxus_domain::repositories::DocumentVersionRepository> =
      Arc::new(myoxus_infrastructure::document_version::PgDocumentVersionRepository::new(pool.clone()));

    let okf_service = Arc::new(
      OkfBundleExportService::new(
        state.permission_service(),
        workspace_store,
        state.doc().clone(),
        metadata_service,
        tag_repo,
        state.blob_service(),
        overview_store.clone(),
      )
      .with_version_repo(version_repo)
      .with_auth_store(auth_store.clone()),
    );
    let state = state.with_okf_bundle_export_service(okf_service);
    let app = myoxus_api::build_router_for_integration_tests(state.clone());

    let (owner_cookie, owner_id) = bootstrap_admin_session(&pool, &auth_store).await;
    let (external_id, external_session) = helpers::seed_user(&pool, &auth_store, "okf-ext").await;
    let external_cookie = format!("affine_session={external_session}");
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;

    sqlx::query(
      "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, created_at, updated_at)
       VALUES ($1, $2, 'External', 'Accepted', now(), now())",
    )
    .bind(workspace_id)
    .bind(external_id)
    .execute(&pool)
    .await
    .expect("seed external member");

    // Seed workspace blob referenced by concept doc.
    let blob_key = "okf-diagram-blob";
    let png_bytes: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 1, 2, 3, 4];
    state
      .blob_service()
      .upload_single_part_blob(
        workspace_id,
        blob_key,
        bytes::Bytes::from(png_bytes.clone()),
        "image/png",
        Some("image/png".to_string()),
        None,
      )
      .await
      .expect("upload referenced blob");

    // Seed two content docs: one outside the Guides folder and one inside Guides
    // linking to the outside doc, referencing the image blob, a native citation,
    // and a non-source local footnote.
    let outside_yjs = yjs::markdown_to_yjs("Root Reference", "Root reference note.").expect("outside yjs");
    let (outside_doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace_id, owner_id, Some("Root Reference".into()), outside_yjs)
      .await
      .expect("create outside doc");

    let guide_ref_lookup = myoxus_application::markdown::MarkdownReferenceLookup::new_myoxus_uri(
      workspace_id,
      [myoxus_application::markdown::AuthorizedMarkdownDocument {
        external_id: outside_doc.external_id.clone(),
        title: "Root Reference".into(),
      }],
    )
    .expect("ref lookup");
    let inside_md = format!(
      "See [Root Reference](myoxus://{workspace_id}/{}).\n\n![Diagram](diagram.png)\n\nCited spec[^s1] and aside[^n1].\n\n[^s1]: {{\"type\":\"url\",\"url\":\"https%3A%2F%2Fexample.com%2Fspec\",\"title\":\"OKF Spec\"}}\n\n[^n1]: Local editorial note without link.\n",
      outside_doc.external_id
    );
    let inside_yjs = yjs::markdown_to_yjs_with_link_resolver("Deployment Guide", &inside_md, &|target| {
      guide_ref_lookup.resolve_link(target)
    })
    .expect("inside yjs");
    let inside_yjs = yjs::rewrite_snapshot_resource_uris(
      &inside_yjs.yjs_binary,
      &std::collections::HashMap::from([("diagram.png".to_string(), blob_key.to_string())]),
    )
    .expect("rewrite image uri");
    let (inside_doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace_id, owner_id, Some("Deployment Guide".into()), inside_yjs)
      .await
      .expect("create inside doc");

    // Seed a template doc and a guide doc — neither must appear in OKF export.
    let tpl_yjs = yjs::markdown_to_yjs("Excluded Template", "Template body").expect("tpl yjs");
    let (tpl_doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace_id, owner_id, Some("Excluded Template".into()), tpl_yjs)
      .await
      .expect("create template doc");
    {
      let mut tx = pool.begin().await.expect("begin tx");
      sqlx::query("UPDATE docs SET doc_kind = 'template' WHERE id = $1")
        .bind(tpl_doc.id)
        .execute(&mut *tx)
        .await
        .expect("mark template kind");
      sqlx::query("INSERT INTO document_template_state (doc_id, state, source) VALUES ($1, 'managed', 'document')")
        .bind(tpl_doc.id)
        .execute(&mut *tx)
        .await
        .expect("insert template state");
      tx.commit().await.expect("commit template");
    }

    // Seed Organizer hierarchy: Guides -> Deploy, with inside_doc filed inside Guides.
    let organizer = OrganizerService::new(state.doc().clone());
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: "folder-guides".into(),
          parent_id: None,
          name: "Guides".into(),
          index: Some("a0".into()),
        },
      )
      .await
      .expect("create Guides folder");
    organizer
      .create_folder(
        workspace_id,
        CreateOrganizerFolder {
          id: "folder-deploy".into(),
          parent_id: Some("folder-guides".into()),
          name: "Deploy".into(),
          index: Some("a0".into()),
        },
      )
      .await
      .expect("create Deploy folder");
    organizer
      .create_link(
        workspace_id,
        CreateOrganizerLink {
          id: "entry-inside".into(),
          parent_id: "folder-guides".into(),
          link_type: OrganizerLinkType::Doc,
          target_id: inside_doc.external_id.clone(),
          target_workspace_id: None,
          index: Some("a1".into()),
        },
      )
      .await
      .expect("link inside doc into Guides");

    // Create root overview & Guides folder overview (`doc_kind = 'overview'`).
    let root_overview_yjs =
      yjs::markdown_to_yjs("Workspace Intro", "Welcome to the knowledge base.").expect("root ov yjs");
    overview_store
      .create_overview_document_atomic(workspace_id, None, owner_id, "Workspace Intro", root_overview_yjs)
      .await
      .expect("create root overview");
    let folder_overview_yjs =
      yjs::markdown_to_yjs("Guides Intro", "Operational guides overview prose.").expect("folder ov yjs");
    overview_store
      .create_overview_document_atomic(
        workspace_id,
        Some("folder-guides"),
        owner_id,
        "Guides Intro",
        folder_overview_yjs,
      )
      .await
      .expect("create guides overview");

    // 1. CSRF guard rejects cross-site Sec-Fetch-Site.
    let csrf_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle/preview"))
          .header(COOKIE, &owner_cookie)
          .header("content-type", "application/json")
          .header("sec-fetch-site", "cross-site")
          .body(Body::from(r#"{"includeLog":true}"#))
          .expect("csrf request"),
      )
      .await
      .expect("csrf response");
    assert_eq!(csrf_resp.status(), StatusCode::FORBIDDEN);

    // 2. External member is denied fail-closed (403).
    let ext_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle/preview"))
          .header(COOKIE, &external_cookie)
          .header("content-type", "application/json")
          .body(Body::from(r#"{"includeLog":true}"#))
          .expect("external request"),
      )
      .await
      .expect("external response");
    assert_eq!(ext_resp.status(), StatusCode::FORBIDDEN);

    // 3. Unknown folderId returns 404.
    let missing_folder_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle/preview"))
          .header(COOKIE, &owner_cookie)
          .header("content-type", "application/json")
          .body(Body::from(r#"{"folderId":"does-not-exist"}"#))
          .expect("missing folder req"),
      )
      .await
      .expect("missing folder resp");
    assert_eq!(missing_folder_resp.status(), StatusCode::NOT_FOUND);

    // 4. Workspace preview returns accurate counts and zero errors/warnings.
    let preview_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle/preview"))
          .header(COOKIE, &owner_cookie)
          .header("content-type", "application/json")
          .body(Body::from(r#"{"includeLog":true}"#))
          .expect("preview req"),
      )
      .await
      .expect("preview resp");
    assert_eq!(preview_resp.status(), StatusCode::OK);
    let preview_json: Value = serde_json::from_slice(
      &preview_resp
        .into_body()
        .collect()
        .await
        .expect("collect preview")
        .to_bytes(),
    )
    .expect("parse preview");
    assert_eq!(preview_json["documentCount"], 2, "only OrdinaryContent docs exported");
    assert_eq!(preview_json["overviewCount"], 2);
    assert_eq!(preview_json["assetCount"], 1);
    assert_eq!(preview_json["validation"]["errorCount"], 0);
    assert_eq!(preview_json["validation"]["warningCount"], 0);

    // Helper: unzip and run myoxus_okf::validate_bundle on downloaded ZIP bytes.
    let validate_okf_zip = |zip_bytes: &[u8]| -> (std::collections::BTreeMap<String, String>, Vec<String>) {
      let mut archive = zip::ZipArchive::new(Cursor::new(zip_bytes)).expect("open okf zip");
      let mut md_files = std::collections::BTreeMap::new();
      let mut assets = Vec::new();
      for i in 0..archive.len() {
        let mut entry = archive.by_index(i).expect("zip entry");
        let name = entry.name().expect("entry name").into_owned();
        assert!(
          !name.eq_ignore_ascii_case("myoxus-export-report.json"),
          "pure OKF bundle must not contain myoxus-export-report.json"
        );
        if name.ends_with(".md") {
          let mut text = String::new();
          entry.read_to_string(&mut text).expect("read md");
          md_files.insert(name, text);
        } else if !entry.is_dir() {
          assets.push(name);
        }
      }
      let report = myoxus_okf::validate_bundle(&myoxus_okf::OkfBundleInput {
        markdown_files: md_files
          .iter()
          .map(|(path, content)| myoxus_okf::OkfBundleFile {
            path: path.clone(),
            content: content.clone(),
          })
          .collect(),
        asset_paths: assets.clone(),
      });
      assert!(
        report.is_clean(),
        "exported OKF bundle must pass myoxus_okf::validate_bundle cleanly, got: {:?}",
        report.findings
      );
      (md_files, assets)
    };

    // 5. Full workspace `.okf.zip` export streams cleanly without double compression.
    let ws_export_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle"))
          .header(COOKIE, &owner_cookie)
          .header("content-type", "application/json")
          .header("accept-encoding", "gzip")
          .body(Body::from(r#"{"includeLog":true}"#))
          .expect("ws export req"),
      )
      .await
      .expect("ws export resp");
    assert_eq!(ws_export_resp.status(), StatusCode::OK);
    assert_eq!(
      ws_export_resp
        .headers()
        .get("content-type")
        .and_then(|v| v.to_str().ok()),
      Some("application/zip")
    );
    assert!(
      ws_export_resp.headers().get("content-encoding").is_none(),
      "application/zip must not be double-compressed by CompressionLayer"
    );
    assert_eq!(
      ws_export_resp
        .headers()
        .get("x-myoxus-okf-documents")
        .and_then(|v| v.to_str().ok()),
      Some("2")
    );
    assert_eq!(
      ws_export_resp
        .headers()
        .get("x-myoxus-okf-errors")
        .and_then(|v| v.to_str().ok()),
      Some("0")
    );
    assert_eq!(
      ws_export_resp
        .headers()
        .get("x-myoxus-okf-warnings")
        .and_then(|v| v.to_str().ok()),
      Some("0")
    );
    let ws_zip_bytes = ws_export_resp
      .into_body()
      .collect()
      .await
      .expect("collect ws zip")
      .to_bytes();
    let (ws_md, ws_assets) = validate_okf_zip(&ws_zip_bytes);
    assert!(ws_md["index.md"].contains("okf_version: \"0.3\""));
    assert!(ws_md["index.md"].contains("Welcome to the knowledge base."));
    assert!(!ws_md["guides/index.md"].starts_with("---"));
    assert!(ws_md["guides/index.md"].contains("Operational guides overview prose."));
    assert!(ws_md.contains_key("guides/deploy/index.md"));
    assert!(ws_md.contains_key("log.md"));
    assert!(!ws_md["log.md"].starts_with("---"));
    assert_eq!(ws_assets.len(), 1);
    assert!(
      !ws_md.values().any(|content| content.contains("Excluded Template")),
      "template doc must not leak into OKF export"
    );

    // 6. Folder-subtree `.okf.zip` export puts Guides overview at root `index.md`
    //    and serializes authorized out-of-scope links as `myoxus://` (never workspace.invalid).
    let folder_export_resp = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace_id}/export/okf-bundle"))
          .header(COOKIE, &owner_cookie)
          .header("content-type", "application/json")
          .body(Body::from(r#"{"folderId":"folder-guides","includeLog":true}"#))
          .expect("folder export req"),
      )
      .await
      .expect("folder export resp");
    assert_eq!(folder_export_resp.status(), StatusCode::OK);
    assert_eq!(
      folder_export_resp
        .headers()
        .get("x-myoxus-okf-documents")
        .and_then(|v| v.to_str().ok()),
      Some("1")
    );
    let folder_zip_bytes = folder_export_resp
      .into_body()
      .collect()
      .await
      .expect("collect folder zip")
      .to_bytes();
    let (folder_md, folder_assets) = validate_okf_zip(&folder_zip_bytes);
    assert!(folder_md["index.md"].contains("okf_version: \"0.3\""));
    assert!(folder_md["index.md"].contains("Operational guides overview prose."));
    assert!(folder_md.contains_key("deploy/index.md"));
    assert!(!folder_md["deploy/index.md"].starts_with("---"));
    let deploy_guide = &folder_md["deployment-guide.md"];
    assert!(
      deploy_guide.contains(&format!("myoxus://{workspace_id}/{}", outside_doc.external_id)),
      "out-of-scope authorized link must use myoxus:// URI, got:\n{deploy_guide}"
    );
    assert!(!deploy_guide.contains("workspace.invalid"));
    assert!(deploy_guide.contains("x-myoxus-doc-id:"));
    assert!(deploy_guide.contains("x-myoxus-workspace-id:"));
    assert_eq!(folder_assets.len(), 1);

    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id, external_id]).await;
  });
}

#[test]
fn wd04c_word_doc_search_copilot_preview_obsidian_okf_selection_contract() {
  helpers::block_on_large_stack("wd04c-word-doc-export-contract", || async {
    use futures_util::FutureExt;
    use myoxus_application::{
      copilot::context_prompt::materialize_selected_document,
      doc::preview::{DocumentPreviewSourceService, PreviewSourceRequest},
      document_metadata::DocumentMetadataService,
      organizer::{CreateOrganizerFolder, CreateOrganizerLink, OrganizerLinkType, OrganizerService},
      word_doc::{BlankWordDocOptions, WordDocPackageSelection, craft_docx},
      workspace_export::{
        ObsidianVaultExportService, OkfBundleExportRequest, OkfBundleExportService, WorkspaceExportProvenance,
        WorkspaceExportProvenancePort,
      },
      workspace_overview::WorkspaceOverviewStore,
    };
    use myoxus_domain::entities::DocEditorKind;
    use std::io::{Cursor, Read};
    use std::panic::AssertUnwindSafe;

    struct EmptyProvenance;
    #[async_trait::async_trait]
    impl WorkspaceExportProvenancePort for EmptyProvenance {
      async fn latest_obsidian_provenance(
        &self,
        _workspace_id: Uuid,
      ) -> myoxus_application::auth::AuthResult<Vec<WorkspaceExportProvenance>> {
        Ok(Vec::new())
      }
    }

    let (_, pool, auth_store, state) = helpers::setup_app_with_state().await;
    let starter_catalog = helpers::database_starter_catalog();
    let workspace_store: Arc<dyn myoxus_application::workspace::WorkspaceStore> = Arc::new(
      myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), starter_catalog.clone()),
    );
    let metadata_repo =
      Arc::new(myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository::new(pool.clone()));
    let metadata_service = Arc::new(DocumentMetadataService::new(metadata_repo.clone()));
    let tag_repo: Arc<dyn myoxus_domain::workspace_tags::WorkspaceTagRepository> = Arc::new(
      myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository::new(pool.clone(), starter_catalog),
    );
    let overview_store: Arc<dyn WorkspaceOverviewStore> =
      Arc::new(myoxus_infrastructure::workspace_overview::SqlxWorkspaceOverviewStore::new(pool.clone()));
    let word_docs = state.word_doc_service();

    let obsidian_service = Arc::new(
      ObsidianVaultExportService::new(
        state.permission_service(),
        workspace_store.clone(),
        state.doc().clone(),
        metadata_service.clone(),
        tag_repo.clone(),
        state.blob_service(),
        Arc::new(EmptyProvenance),
      )
      .with_word_docs(word_docs.clone()),
    );
    let okf_service = Arc::new(
      OkfBundleExportService::new(
        state.permission_service(),
        workspace_store,
        state.doc().clone(),
        metadata_service.clone(),
        tag_repo,
        state.blob_service(),
        overview_store,
      )
      .with_word_docs(word_docs.clone()),
    );
    let state = state.with_okf_bundle_export_service(okf_service.clone());
    let app = myoxus_api::build_router_for_integration_tests(state.clone());

    let (owner_cookie, owner_id) = bootstrap_admin_session(&pool, &auth_store).await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    helpers::create_workspace_root_doc(&pool, workspace_id, owner_id).await;

    let run = AssertUnwindSafe(async {
      // Seed an Organizer folder and create a WordDocument whose title ends with `.docx`
      // (proving no `.docx.docx` double-extension regression).
      let organizer = OrganizerService::new(state.doc().clone());
      organizer
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: "folder-reports".into(),
            parent_id: None,
            name: "Reports".into(),
            index: Some("a0".into()),
          },
        )
        .await
        .expect("create folder");

      let created = word_docs
        .create_blank(
          workspace_id,
          owner_id,
          BlankWordDocOptions {
            title: "Annual Report.docx".into(),
            folder_id: None,
            locale: Some("de-DE".into()),
            body_font: None,
            heading_font: None,
            doc_kind: None,
          },
        )
        .await
        .expect("create word doc");
      let word_doc_id = created.commit.document.id;
      let word_doc_ext = created.commit.document.external_id.clone();

      organizer
        .create_link(
          workspace_id,
          CreateOrganizerLink {
            id: "entry-word-report".into(),
            parent_id: "folder-reports".into(),
            link_type: OrganizerLinkType::Doc,
            target_id: word_doc_ext.clone(),
            target_workspace_id: None,
            index: Some("a0".into()),
          },
        )
        .await
        .expect("link word doc into folder");

      // Inject heading, body text, and an internal WordDoc image blob reference into Yjs state.
      let internal_blob_key = "wd-internal-img";
      let loose_blob_key = "loose-unlinked-blob";
      let png_bytes: Vec<u8> = vec![0x89, b'P', b'N', b'G', 0x0D, 0x0A, 0x1A, 0x0A, 9, 8, 7, 6];
      for key in [internal_blob_key, loose_blob_key] {
        state
          .blob_service()
          .upload_single_part_blob(
            workspace_id,
            key,
            bytes::Bytes::from(png_bytes.clone()),
            "image/png",
            Some("image/png".to_string()),
            None,
          )
          .await
          .expect("upload blob");
      }

      let current_yjs = state
        .doc()
        .load_full_doc(workspace_id, word_doc_id)
        .await
        .expect("load word doc yjs");
      let ydoc = myoxus_application::word_doc::text_extract::decode_word_doc_yjs(&current_yjs).expect("decode word yjs");
      let delta = {
        use yrs::{Any, Map, MapPrelim, OffsetKind, Out, ReadTxn, StateVector, Text, Transact};
        let _ = OffsetKind::Utf16;
        let sv = ydoc.transact().state_vector();
        let mut txn = ydoc.transact_mut();
        let Some(root) = txn.get_map(yjs::WORD_DOC_ROOT_KEY) else {
          panic!("missing word doc root");
        };
        if let Some(Out::YMap(stories)) = root.get(&txn, "stories")
          && let Some(Out::YMap(body)) = stories.get(&txn, "body")
          && let Some(Out::YMap(blocks)) = body.get(&txn, "blocks")
        {
          let first_block = blocks.iter(&txn).next().and_then(|(_, out)| match out {
            Out::YMap(m) => Some(m),
            _ => None,
          });
          if let Some(para) = first_block {
            para.insert(
              &mut txn,
              "props",
              Any::Map(Arc::new(std::collections::HashMap::from([(
                "style".to_string(),
                Any::String("Überschrift 1".into()),
              )]))),
            );
            if let Some(Out::YText(text)) = para.get(&txn, "text") {
              text.insert(&mut txn, 0, "Quarterly Summary Report");
            }
          }
        }
        if let Some(Out::YMap(objects)) = root.get(&txn, "objects") {
          let img = objects.insert(&mut txn, "obj-wd-img", MapPrelim::default());
          img.insert(&mut txn, "type", Any::String("image".into()));
          img.insert(
            &mut txn,
            "blobKey",
            Any::String(format!("{workspace_id}/{internal_blob_key}").into()),
          );
        }
        txn.encode_state_as_update_v1(&sv)
      };
      state
        .doc()
        .push_update(
          workspace_id,
          word_doc_id,
          delta,
          chrono::Utc::now().timestamp_millis(),
          myoxus_application::doc::DocSpaceKind::Workspace,
        )
        .await
        .expect("push word doc update");

      // 1. Copilot pure-Yjs extraction (`materialize_selected_document`).
      let copilot_doc = materialize_selected_document(state.doc(), workspace_id, word_doc_id, 64 * 1024)
        .await
        .expect("copilot materialize");
      assert!(!copilot_doc.is_empty);
      assert!(
        copilot_doc.markdown.contains("# Quarterly Summary Report"),
        "expected heading markdown, got: {}",
        copilot_doc.markdown
      );

      // 2. Hover preview returns `DocEditorKind::WordDocument` with non-empty excerpt.
      let identities = state
        .doc()
        .preview_source_identities(workspace_id, &[word_doc_id])
        .await
        .expect("preview identities");
      let preview_svc = DocumentPreviewSourceService::new(state.doc().load.clone(), state.blob_service());
      let preview_src = preview_svc
        .prepare(PreviewSourceRequest {
          workspace_id,
          doc_id: word_doc_id,
          identity: identities[&word_doc_id].clone(),
          limits: myoxus_public_render::PreviewProjectionLimits {
            max_input_bytes: 1024 * 1024,
            max_source_blocks: 64,
            max_projected_blocks: 16,
            max_text_chars: 120,
            max_depth: 8,
            max_table_rows: 10,
            max_table_columns: 10,
            max_visuals: 4,
          },
          max_media_bytes: 1024 * 1024,
          max_svg_input_bytes: 1024 * 1024,
        })
        .await
        .expect("preview prepare");
      assert_eq!(preview_src.editor_kind, DocEditorKind::WordDocument);
      assert!(!preview_src.empty);
      assert!(!preview_src.ir.document.blocks.is_empty());

      // 3. Obsidian Vault export emits `<folder>/<slug>.docx` (no `.docx.docx`)
      //    and excludes `internal_blob_key` (while keeping `loose_blob_key`) in `sources.zip`.
      let vault = obsidian_service
        .export(owner_id, workspace_id)
        .await
        .expect("obsidian export");
      let mut vault_zip = zip::ZipArchive::new(Cursor::new(&vault.bytes)).expect("open vault zip");
      let vault_names: Vec<String> = (0..vault_zip.len())
        .map(|i| vault_zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
      assert!(
        vault_names.iter().any(|n| n == "Reports/Annual Report.docx"),
        "missing expected docx path in vault: {vault_names:?}"
      );
      assert!(
        !vault_names.iter().any(|n| n.ends_with(".docx.docx")),
        "double extension leaked in vault: {vault_names:?}"
      );
      let mut recovery_bytes = Vec::new();
      vault_zip
        .by_name(".myoxus-recovery/sources.zip")
        .expect("sources.zip exists for loose blob")
        .read_to_end(&mut recovery_bytes)
        .expect("read sources.zip");
      let mut recovery_zip = zip::ZipArchive::new(Cursor::new(&recovery_bytes)).expect("open sources.zip");
      let recovery_names: Vec<String> = (0..recovery_zip.len())
        .map(|i| recovery_zip.by_index(i).unwrap().name().unwrap().to_string())
        .collect();
      assert!(
        !recovery_names.iter().any(|n| n.contains(internal_blob_key)),
        "WordDoc internal image leaked into sources.zip: {recovery_names:?}"
      );
      assert!(
        recovery_names.iter().any(|n| n.contains(loose_blob_key)),
        "unrelated loose blob missing from sources.zip: {recovery_names:?}"
      );

      // 4. OKF bundle preview & export: `assets/documents/reports/annual-report.docx`, zero errors.
      let source_ref = myoxus_application::permission::DocResource {
        user_id: owner_id,
        workspace_id,
        doc_id: word_doc_id,
      };
      let wd_record = word_docs
        .read_record(&source_ref, WordDocPackageSelection::Current)
        .await
        .expect("read word doc record");
      let okf_preview = okf_service
        .preview(owner_id, workspace_id, OkfBundleExportRequest::default())
        .await
        .expect("okf preview");
      assert_eq!(okf_preview.validation.error_count, 0, "OKF findings: {:?}", okf_preview.validation.findings);
      assert!(
        okf_preview.estimated_uncompressed_bytes >= wd_record.selected_package.package_bytes as usize,
        "OKF preview must include WordDoc package size"
      );
      let okf_artifact = okf_service
        .export(owner_id, workspace_id, OkfBundleExportRequest::default())
        .await
        .expect("okf export");
      assert_eq!(
        okf_artifact.summary.validation.error_count, 0,
        "OKF export findings: {:?}",
        okf_artifact.summary.validation.findings
      );
      let okf_bytes = std::fs::read(okf_artifact.archive.file.path()).expect("read okf zip");
      let mut okf_zip = zip::ZipArchive::new(Cursor::new(&okf_bytes)).expect("open okf zip");
      let mut okf_names = Vec::new();
      let mut docx_payload = Vec::new();
      for i in 0..okf_zip.len() {
        let mut entry = okf_zip.by_index(i).unwrap();
        let name = entry.name().unwrap().to_string();
        if name == "assets/documents/reports/annual-report.docx" {
          entry.read_to_end(&mut docx_payload).unwrap();
        }
        okf_names.push(name);
      }
      assert!(
        okf_names.iter().any(|n| n == "assets/documents/reports/annual-report.docx"),
        "expected WordDoc asset in OKF zip: {okf_names:?}"
      );
      assert!(craft_docx::read(&docx_payload).is_ok(), "exported docx must parse cleanly");

      // 5. Selection ZIP export: `.docx` and native `.pdf` (audited, zero `pdf_export_jobs`).
      let sel_docx_resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri(format!("/api/workspaces/{workspace_id}/export/selection"))
            .header(COOKIE, &owner_cookie)
            .header("content-type", "application/json")
            .body(Body::from(
              serde_json::json!({ "docIds": [word_doc_ext], "pageFormat": "docx" }).to_string(),
            ))
            .unwrap(),
        )
        .await
        .unwrap();
      assert_eq!(sel_docx_resp.status(), StatusCode::OK);
      let sel_docx_bytes = sel_docx_resp.into_body().collect().await.unwrap().to_bytes();
      let mut sel_docx_zip = zip::ZipArchive::new(Cursor::new(&sel_docx_bytes)).unwrap();
      assert!(sel_docx_zip.by_index(0).unwrap().name().unwrap().ends_with(".docx"));

      let sel_pdf_resp = app
        .clone()
        .oneshot(
          Request::builder()
            .method("POST")
            .uri(format!("/api/workspaces/{workspace_id}/export/selection"))
            .header(COOKIE, &owner_cookie)
            .header("content-type", "application/json")
            .body(Body::from(
              serde_json::json!({ "docIds": [word_doc_ext], "pageFormat": "pdf" }).to_string(),
            ))
            .unwrap(),
        )
        .await
        .unwrap();
      assert_eq!(sel_pdf_resp.status(), StatusCode::OK);
      let sel_pdf_bytes = sel_pdf_resp.into_body().collect().await.unwrap().to_bytes();
      let mut sel_pdf_zip = zip::ZipArchive::new(Cursor::new(&sel_pdf_bytes)).unwrap();
      let mut pdf_bytes = Vec::new();
      let mut entry = sel_pdf_zip.by_index(0).unwrap();
      assert!(entry.name().unwrap().ends_with(".pdf"));
      entry.read_to_end(&mut pdf_bytes).unwrap();
      assert!(pdf_bytes.starts_with(b"%PDF-"), "expected PDF header bytes");
      let job_count: i64 = sqlx::query_scalar("SELECT count(*) FROM pdf_export_jobs WHERE doc_id = $1")
        .bind(word_doc_id)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(job_count, 0);

      // 6. Git-Sync CLI exclusion SQL predicate excludes `document_word_docs`.
      let excluded_hits: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM docs WHERE workspace_id = $1 AND deleted_at IS NULL AND NOT blocked AND doc_kind = 'content' AND NOT EXISTS (SELECT 1 FROM document_word_docs wd WHERE wd.doc_id = docs.id)",
      )
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .unwrap();
      assert_eq!(excluded_hits, 0);
    })
    .catch_unwind()
    .await;

    let _ = sqlx::query("DELETE FROM admin_audit_log WHERE event_key = 'word_doc.pdf_exported' AND actor_user_id = $1")
      .bind(owner_id)
      .execute(&pool)
      .await;
    helpers::cleanup_workspaces(&pool, &[workspace_id]).await;
    helpers::cleanup_users(&pool, &[owner_id]).await;
    if let Err(payload) = run {
      std::panic::resume_unwind(payload);
    }
  });
}
