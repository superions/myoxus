//! Integration tests for complex blob storage scenarios (multipart, range requests, redirects).
use crate::helpers;

use axum::{body::Body, http::Request};
use bytes::Bytes;
use http_body_util::BodyExt;
use myoxus_api::{build_router_for_integration_tests as build_router, config::AppConfig, state::ApiState};
use myoxus_application::admin::AdminService;
use myoxus_application::auth::AuthService;
use myoxus_application::doc::DocService;
use myoxus_application::ports::blob::BlobStatus;
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::workspace::WorkspaceService;
use myoxus_infrastructure::admin::SqlxAdminStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::blob::SqlxBlobStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use sqlx::PgPool;
use std::sync::Arc;
use tower::ServiceExt;

async fn setup_app() -> (axum::Router, Arc<ApiState>, PgPool) {
  let pool = helpers::setup_pool().await;

  let config = AppConfig::load().expect("AppConfig::load failed");
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    crate::helpers::database_starter_catalog(),
  ));
  let admin_store = Arc::new(SqlxAdminStore::new(pool.clone()));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let blob_store = Arc::new(SqlxBlobStore::new(pool.clone()));

  let storage = Arc::new(StorageAdapter::new_fs("./test-storage").expect("StorageAdapter::new_fs failed"));

  let auth_service = AuthService::new(
    auth_store,
    Arc::new(myoxus_infrastructure::mail::LogMailAdapter),
    storage.clone(),
    3600,
    3600,
  );
  let workspace_service = WorkspaceService::new(workspace_store);
  let admin_service = AdminService::new(admin_store);
  let doc_service = DocService::new(doc_store);
  let blob_service = Arc::new(BlobService::new(
    blob_store,
    storage.clone(),
    "test-sign-key".to_string(),
  ));

  let state = Arc::new(ApiState::with_services(
    config,
    auth_service,
    workspace_service,
    admin_service,
    doc_service,
    blob_service,
    storage,
  ));
  (build_router((*state).clone()), state, pool)
}

#[tokio::test]
// INV: blob upload creates a metadata row; download returns the correct bytes; HMAC presign URL resolves
async fn inv_blob_lifecycle_hmac_and_status_correct() {
  let (_app, state, pool) = setup_app().await;

  // 1. Setup User and Workspace
  let admin = state
    .auth()
    .store
    .fulfill_user("storage_admin@example.com", Some("Storage Admin"), None)
    .await
    .expect("test setup");
  let ws = state
    .workspace()
    .create_workspace(admin.id, None, None)
    .await
    .expect("create_workspace failed");
  let ws_id = ws.id;

  let blob_key = "test-file.txt";
  let content = Bytes::from("Hello Hardened Storage");
  let mime = "text/plain";

  // 2. Initialize Metadata
  let meta = state
    .blob()
    .initialize_upload(ws_id, blob_key, content.len() as u64, mime)
    .await
    .expect("test setup");
  assert_eq!(meta.status, BlobStatus::Pending);
  assert_eq!(meta.workspace_id, ws_id);
  assert_eq!(meta.key, blob_key);
  assert!(meta.blob_id != uuid::Uuid::nil());
  assert_eq!(meta.checksum, None);

  // 2. Generate and Verify HMAC Token (Parity with Legacy)
  let exp = chrono::Utc::now().timestamp() + 3600;
  let token = state
    .blob()
    .sign_upload("/upload", &[&ws_id.to_string(), blob_key], exp);

  assert!(
    state
      .blob()
      .verify_token("/upload", &[&ws_id.to_string(), blob_key], &token)
  );
  assert!(
    !state
      .blob()
      .verify_token("/upload", &[&ws_id.to_string(), "wrong-key"], &token)
  );

  // 3. Write Blob (Simulating Proxy Controller success)
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", ws_id, blob_key),
      body: content.clone(),
      content_type: Some(mime.to_string()),
    })
    .await
    .expect("test setup");

  // 4. Complete Upload
  state
    .blob()
    .complete_upload(ws_id, blob_key)
    .await
    .expect("complete_upload failed");

  // 5. Verify and Read
  let read_res = state.blob().get_blob(ws_id, blob_key).await.expect("get_blob failed");
  assert_eq!(read_res.data, content);

  helpers::cleanup_users(&pool, &[admin.id]).await;
}

#[tokio::test]
// INV: blob download endpoint respects range headers and returns correct Content-Type
async fn inv_blob_download_range_and_headers_correct() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("download_owner@example.com", Some("Download Owner"), None)
    .await
    .expect("test setup");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-download".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let key = "folder/download.txt";
  let payload = Bytes::from_static(b"Hello Download Endpoint");

  state
    .blob()
    .initialize_upload(workspace.id, key, payload.len() as u64, "text/plain")
    .await
    .expect("test setup");
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", workspace.id, key),
      content_type: Some("text/plain".to_string()),
      body: payload.clone(),
    })
    .await
    .expect("test setup");
  state
    .blob()
    .complete_upload(workspace.id, key)
    .await
    .expect("complete_upload failed");

  let full = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!("/api/workspaces/{}/blobs/{}", workspace.id, key))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::empty())
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  assert_eq!(full.status(), axum::http::StatusCode::OK);
  assert_eq!(
    full
      .headers()
      .get("content-disposition")
      .expect("download response must include content disposition")
      .to_str()
      .expect("content disposition header must be UTF-8"),
    "attachment; filename=\"download.txt\""
  );
  assert_eq!(
    full
      .headers()
      .get("cache-control")
      .expect("download response must include cache-control")
      .to_str()
      .expect("cache-control header must be UTF-8"),
    "private, max-age=3600"
  );
  let full_body = full
    .into_body()
    .collect()
    .await
    .expect("collect body failed")
    .to_bytes();
  assert_eq!(full_body, payload);

  let ranged = app
    .clone()
    .oneshot(
      Request::builder()
        .method("GET")
        .uri(format!("/api/workspaces/{}/blobs/{}", workspace.id, key))
        .header("cookie", format!("affine_session={}", session.id))
        .header("range", "bytes=0-4")
        .body(Body::empty())
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  assert_eq!(ranged.status(), axum::http::StatusCode::PARTIAL_CONTENT);
  assert_eq!(
    ranged
      .headers()
      .get("content-range")
      .expect("ranged response must include content-range")
      .to_str()
      .expect("content-range header must be UTF-8"),
    "bytes 0-4/23"
  );
  let ranged_body = ranged
    .into_body()
    .collect()
    .await
    .expect("collect body failed")
    .to_bytes();
  assert_eq!(ranged_body, Bytes::from_static(b"Hello"));

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: uploading a comment attachment creates a blob_metadata row bound to the workspace
async fn inv_upload_comment_attachment_binds_blob_record() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("comment_owner@example.com", Some("Comment Owner"), None)
    .await
    .expect("test setup");
  state
    .auth()
    .store
    .set_email_verified(owner.id, chrono::Utc::now())
    .await
    .expect("verify comment attachment owner");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-comment".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let doc = state
    .doc()
    .create_page(workspace.id, owner.id, Some("Attachment Doc".to_string()))
    .await
    .expect("test setup");

  let payload = b"comment attachment payload";
  let boundary = "X-BOUNDARY-COMMENT-ATTACH";
  let operations = serde_json::json!({
        "query": "mutation UploadCommentAttachment($workspaceId: String!, $docId: String!, $attachment: Upload!) { uploadCommentAttachment(workspaceId: $workspaceId, docId: $docId, attachment: $attachment) }",
        "variables": {
            "workspaceId": workspace.id.to_string(),
            "docId": doc.id.to_string(),
            "attachment": null
        }
    })
    .to_string();
  let map = serde_json::json!({ "0": ["variables.attachment"] }).to_string();

  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"comment.txt\"\r\n");
  body.extend_from_slice(b"Content-Type: text/plain\r\n\r\n");
  body.extend_from_slice(payload);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(body))
        .expect("test setup"),
    )
    .await
    .expect("test setup");

  let json: serde_json::Value = serde_json::from_slice(
    &response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(json.get("errors").is_none(), "unexpected graphql errors: {json}");
  let key = json["data"]["uploadCommentAttachment"]
    .as_str()
    .expect("expected JSON string field")
    .to_string();

  let stored_blob = state
    .blob()
    .get_blob(workspace.id, &key)
    .await
    .expect("get_blob failed");
  assert_eq!(stored_blob.data, Bytes::copy_from_slice(payload));

  let bound_count: i64 = sqlx::query_scalar(
    "SELECT COUNT(*) FROM comment_attachments WHERE workspace_id = $1 AND doc_id = $2 AND storage_key = $3",
  )
  .bind(workspace.id)
  .bind(doc.id)
  .bind(&key)
  .fetch_one(&pool)
  .await
  .expect("test setup");
  assert_eq!(bound_count, 1);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: blob soft-delete sets deleted_at; retention GC is idempotent and does not fail on second run
async fn inv_blob_soft_delete_and_retention_gc_are_idempotent() {
  let (_app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("gc_owner@example.com", Some("GC Owner"), None)
    .await
    .expect("test setup");
  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let key = "retention/old.bin";
  let payload = Bytes::from_static(b"retention-gc-payload");

  state
    .blob()
    .initialize_upload(workspace.id, key, payload.len() as u64, "application/octet-stream")
    .await
    .expect("test setup");
  state
    .storage()
    .write_blob(myoxus_application::ports::BlobWriteRequest {
      key: format!("{}/{}", workspace.id, key),
      content_type: Some("application/octet-stream".to_string()),
      body: payload,
    })
    .await
    .expect("test setup");
  state
    .blob()
    .complete_upload(workspace.id, key)
    .await
    .expect("complete_upload failed");

  // The retention query is intentionally global. Keep this invariant test on
  // an isolated historical cutoff so unrelated soft-delete fixtures cannot
  // alter its candidate count when the integration binary runs in parallel.
  let retention_cutoff = chrono::Utc::now() - chrono::Duration::days(36_500);
  let delete_at = retention_cutoff - chrono::Duration::hours(1);
  let first_soft_delete = state
    .blob()
    .soft_delete_blob(workspace.id, key, delete_at)
    .await
    .expect("test setup");
  let second_soft_delete = state
    .blob()
    .soft_delete_blob(workspace.id, key, delete_at)
    .await
    .expect("test setup");
  assert!(first_soft_delete);
  assert!(second_soft_delete);

  let metadata_after_delete = state
    .blob()
    .get_blob_metadata(workspace.id, key)
    .await
    .expect("get_blob_metadata failed");
  assert!(
    metadata_after_delete.is_none(),
    "soft-deleted blobs must be hidden from active metadata reads"
  );

  let candidates = state
    .blob()
    .list_blob_gc_candidates(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(candidates.len(), 1);
  assert_eq!(candidates[0].workspace_id, workspace.id);
  assert_eq!(candidates[0].key, key);

  let purged = state
    .blob()
    .purge_retained_deleted_blobs(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(purged, 1);

  let purged_again = state
    .blob()
    .purge_retained_deleted_blobs(retention_cutoff, 10)
    .await
    .expect("test setup");
  assert_eq!(purged_again, 0, "second purge pass must be idempotent");

  let remaining: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
    .bind(workspace.id)
    .bind(key)
    .fetch_one(&pool)
    .await
    .expect("test setup");
  assert_eq!(remaining, 0);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

#[tokio::test]
// INV: createComment can link pre-uploaded attachment keys to a comment row in DB
async fn inv_create_comment_can_link_uploaded_attachment_keys() {
  let (app, state, pool) = setup_app().await;

  let owner = state
    .auth()
    .store
    .fulfill_user("comment_link_owner@example.com", Some("Comment Link Owner"), None)
    .await
    .expect("test setup");
  state
    .auth()
    .store
    .set_email_verified(owner.id, chrono::Utc::now())
    .await
    .expect("verify comment link owner");
  let session = state
    .auth()
    .store
    .create_session(myoxus_application::auth::NewSession {
      id: uuid::Uuid::new_v4(),
      user_id: owner.id,
      csrf_token: "csrf-comment-link".to_string(),
      user_agent: None,
      ip_address: None,
      expires_at: chrono::Utc::now() + chrono::Duration::hours(1),
      refresh_after: chrono::Utc::now() + chrono::Duration::minutes(30),
      created_at: chrono::Utc::now(),
    })
    .await
    .expect("test setup");

  let workspace = state
    .workspace()
    .create_workspace(owner.id, None, None)
    .await
    .expect("create_workspace failed");
  let doc = state
    .doc()
    .create_page(workspace.id, owner.id, Some("Attachment Link Doc".to_string()))
    .await
    .expect("test setup");

  let payload = b"attachment-for-comment-link";
  let boundary = "X-BOUNDARY-COMMENT-LINK-ATTACH";
  let operations = serde_json::json!({
        "query": "mutation UploadCommentAttachment($workspaceId: String!, $docId: String!, $attachment: Upload!) { uploadCommentAttachment(workspaceId: $workspaceId, docId: $docId, attachment: $attachment) }",
        "variables": {
            "workspaceId": workspace.id.to_string(),
            "docId": doc.id.to_string(),
            "attachment": null
        }
    })
    .to_string();
  let map = serde_json::json!({ "0": ["variables.attachment"] }).to_string();

  let mut body = Vec::new();
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"operations\"\r\n\r\n");
  body.extend_from_slice(operations.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"map\"\r\n\r\n");
  body.extend_from_slice(map.as_bytes());
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
  body.extend_from_slice(b"Content-Disposition: form-data; name=\"0\"; filename=\"comment-link.txt\"\r\n");
  body.extend_from_slice(b"Content-Type: text/plain\r\n\r\n");
  body.extend_from_slice(payload);
  body.extend_from_slice(b"\r\n");
  body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());

  let upload_response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(body))
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  let upload_json: serde_json::Value = serde_json::from_slice(
    &upload_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(
    upload_json.get("errors").is_none(),
    "unexpected graphql errors: {upload_json}"
  );
  let attachment_key = upload_json["data"]["uploadCommentAttachment"]
    .as_str()
    .expect("test setup")
    .to_string();

  let create_comment_payload = serde_json::json!({
      "query": "mutation CreateComment($workspaceId: String!, $docId: String!, $body: JSON!, $attachmentKeys: [String!]) { createComment(workspaceId: $workspaceId, docId: $docId, body: $body, attachmentKeys: $attachmentKeys) { id } }",
      "variables": {
          "workspaceId": workspace.id.to_string(),
          "docId": doc.id.to_string(),
          "body": { "text": "comment with attachment" },
          "attachmentKeys": [attachment_key]
      }
  });

  let create_comment_response = app
    .clone()
    .oneshot(
      Request::builder()
        .method("POST")
        .uri("/graphql")
        .header("content-type", "application/json")
        .header("cookie", format!("affine_session={}", session.id))
        .body(Body::from(create_comment_payload.to_string()))
        .expect("test setup"),
    )
    .await
    .expect("test setup");
  let create_comment_json: serde_json::Value = serde_json::from_slice(
    &create_comment_response
      .into_body()
      .collect()
      .await
      .expect("collect body failed")
      .to_bytes(),
  )
  .expect("JSON parse failed");
  assert!(
    create_comment_json.get("errors").is_none(),
    "unexpected graphql errors: {create_comment_json}"
  );
  let comment_id = uuid::Uuid::parse_str(
    create_comment_json["data"]["createComment"]["id"]
      .as_str()
      .expect("expected JSON string field"),
  )
  .expect("UUID parse failed");

  let linked_count: i64 = sqlx::query_scalar(
        "SELECT COUNT(*) FROM comment_attachments WHERE workspace_id = $1 AND doc_id = $2 AND storage_key = $3 AND comment_id = $4"
    )
    .bind(workspace.id)
    .bind(doc.id)
    .bind(
        create_comment_payload["variables"]["attachmentKeys"][0]
            .as_str()
            .expect("test setup"),
    )
    .bind(comment_id)
    .fetch_one(&pool)
    .await
    .expect("test setup");
  assert_eq!(linked_count, 1);

  helpers::cleanup_users(&pool, &[owner.id]).await;
}

/// V1P2-02: Verify that the authoritative global blob reference inventory and
/// `unused.sql` protect every real object-storage prefix/table, fail closed on
/// any dirty `document_blob_usage` row, and exclude non-object-storage owners.
#[tokio::test]
async fn authoritative_global_blob_reference_inventory_protects_all_namespaces_and_fences_dirty_usage() {
  use myoxus_application::ports::blob::{
    BlobReferenceInventoryPort, BlobStore, StorageKeyReferenceStatus, StorageObjectNamespace,
  };
  use myoxus_infrastructure::blob::SqlxBlobReferenceInventory;
  use uuid::Uuid;

  let pool = helpers::setup_pool().await;
  let inventory = SqlxBlobReferenceInventory::new(pool.clone());
  let blob_store = SqlxBlobStore::new(pool.clone());

  // Clear any pre-existing dirty usage markers left by earlier serial tests so
  // we observe a deterministic clean baseline before testing our dirty fence.
  sqlx::query("UPDATE document_blob_usage SET dirty = false WHERE dirty = true")
    .execute(&pool)
    .await
    .expect("clear stale dirty flags in isolated test db");

  let user_id = helpers::create_user(&pool, "blob-inv-owner", false).await;
  let ws_id = helpers::create_workspace(&pool, user_id).await;
  let doc_id = helpers::create_doc(&pool, ws_id, user_id).await;
  sqlx::query(
    "INSERT INTO document_blob_usage (workspace_id, doc_id, keys, dirty)
     VALUES ($1, $2, ARRAY[]::text[], false)
     ON CONFLICT (workspace_id, doc_id) DO UPDATE SET dirty = false",
  )
  .bind(ws_id)
  .bind(doc_id)
  .execute(&pool)
  .await
  .expect("mark test doc usage clean");

  let tag = Uuid::new_v4().simple().to_string();

  // 1. Seed workspace blobs protected by each of the 4 newly added `unused.sql`
  //    sources (`git_sync_blob_promotions`, `git_sync_file_baselines`,
  //    `git_sync_file_conflicts`, `pdf_export_jobs`) plus an unreferenced blob.
  let promo_stage_key = format!("git-sync-staging/{ws_id}/{tag}");
  let promo_final_rel = format!("git-sync/promo-{tag}.png");
  let promo_final_full = format!("{ws_id}/{promo_final_rel}");
  let baseline_rel = format!("git-sync/baseline-{tag}.png");
  let baseline_full = format!("{ws_id}/{baseline_rel}");
  let conflict_rel = format!("git-sync/conflict-{tag}.png");
  let conflict_full = format!("{ws_id}/{conflict_rel}");
  let pdf_blob_id = Uuid::new_v4();
  let pdf_rel = format!("pdf-export/{pdf_blob_id}");
  let pdf_full = format!("{ws_id}/{pdf_rel}");
  let pdf_root_full = format!("pdf-export/{pdf_blob_id}");
  let unref_rel = format!("unreferenced-{tag}.bin");
  let unref_full = format!("{ws_id}/{unref_rel}");

  for rel in [&promo_final_rel, &baseline_rel, &conflict_rel, &pdf_rel, &unref_rel] {
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, size, mime, status)
       VALUES ($1, $2, 128, 'application/octet-stream', 'completed')",
    )
    .bind(ws_id)
    .bind(rel)
    .execute(&pool)
    .await
    .expect("seed blob row");
  }

  let profile_id = Uuid::new_v4();
  let run_id = Uuid::new_v4();
  let promo_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url)
     VALUES ($1, $2, $3, 'https://example.invalid/repo.git')",
  )
  .bind(profile_id)
  .bind(ws_id)
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed git_sync_profiles");
  sqlx::query(
    "INSERT INTO git_sync_runs (id, profile_id, direction, status, job_id)
     VALUES ($1, $2, 'Bidirectional', 'Running', 'v1p2-02-test-job')",
  )
  .bind(run_id)
  .bind(profile_id)
  .execute(&pool)
  .await
  .expect("seed git_sync_runs");
  sqlx::query(
    "INSERT INTO git_sync_blob_promotions (id, run_id, profile_id, workspace_id, stage_key, final_key, db_committed)
     VALUES ($1, $2, $3, $4, $5, $6, false)",
  )
  .bind(promo_id)
  .bind(run_id)
  .bind(profile_id)
  .bind(ws_id)
  .bind(&promo_stage_key)
  .bind(&promo_final_full)
  .execute(&pool)
  .await
  .expect("seed git_sync_blob_promotions");
  sqlx::query(
    "INSERT INTO git_sync_file_baselines (profile_id, blob_key, repo_path, content_hash)
     VALUES ($1, $2, $3, $4)",
  )
  .bind(profile_id)
  .bind(&baseline_rel)
  .bind(format!("assets/{tag}.png"))
  .bind("a".repeat(64))
  .execute(&pool)
  .await
  .expect("seed git_sync_file_baselines");
  sqlx::query(
    "INSERT INTO git_sync_file_conflicts (profile_id, run_id, repo_path, blob_key)
     VALUES ($1, $2, $3, $4)",
  )
  .bind(profile_id)
  .bind(run_id)
  .bind(format!("assets/conflict-{tag}.png"))
  .bind(&conflict_rel)
  .execute(&pool)
  .await
  .expect("seed git_sync_file_conflicts");

  let pdf_job_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO pdf_export_jobs (id, workspace_id, doc_id, requested_by, options_hash, status, output_blob_id)
     VALUES ($1, $2, $3, $4, $5, 'done', $6)",
  )
  .bind(pdf_job_id)
  .bind(ws_id)
  .bind(doc_id)
  .bind(user_id)
  .bind(format!("hash-{tag}"))
  .bind(pdf_blob_id)
  .execute(&pool)
  .await
  .expect("seed pdf_export_jobs");

  // 2. Seed staging & multipart references.
  let upload_id = Uuid::new_v4().to_string();
  let mp_blob_rel = format!("mp-{tag}.bin");
  let ws_multipart_key = format!("{ws_id}/multipart/{upload_id}/00001");
  let global_multipart_key = format!("__multipart/{upload_id}/00001");
  sqlx::query(
    "INSERT INTO blobs (workspace_id, key, size, mime, status, upload_id)
     VALUES ($1, $2, 1024, 'application/octet-stream', 'uploading', $3)",
  )
  .bind(ws_id)
  .bind(&mp_blob_rel)
  .bind(&upload_id)
  .execute(&pool)
  .await
  .expect("seed active uploading multipart blob");
  sqlx::query(
    "INSERT INTO multipart_blob_parts (workspace_id, key, upload_id, part_number, etag)
     VALUES ($1, $2, $3, 1, '\"etag-1\"')",
  )
  .bind(ws_id)
  .bind(&mp_blob_rel)
  .bind(&upload_id)
  .execute(&pool)
  .await
  .expect("seed multipart_blob_parts");

  let xws_op_id = Uuid::new_v4();
  let xws_stage_key = format!("workspace-content/{xws_op_id}/objects/{}", "b".repeat(64));
  sqlx::query(
    "INSERT INTO workspace_content_operations (id, idempotency_id, actor_id, kind, source_workspace_id, status, manifest_hash)
     VALUES ($1, $2, $3, 'copy', $4, 'running', $5)",
  )
  .bind(xws_op_id)
  .bind(Uuid::new_v4())
  .bind(user_id)
  .bind(ws_id)
  .bind("c".repeat(64))
  .execute(&pool)
  .await
  .expect("seed workspace_content_operations");
  sqlx::query(
    "INSERT INTO workspace_content_operation_staging (operation_id, sequence, resource_workspace_id, resource_kind, resource_id, object_key, content_hash, size_bytes, publication_status)
     VALUES ($1, 1, $2, 'document', $3, $4, $5, 64, 'staged')",
  )
  .bind(xws_op_id)
  .bind(ws_id)
  .bind(doc_id.to_string())
  .bind(&xws_stage_key)
  .bind("b".repeat(64))
  .execute(&pool)
  .await
  .expect("seed workspace_content_operation_staging");

  let ws_import_id = Uuid::new_v4();
  let ws_import_key = format!("workspace-import/{user_id}/{ws_import_id}");
  sqlx::query(
    "INSERT INTO workspace_imports (id, actor_id, status, staging_object_key, config_fingerprint, expires_at)
     VALUES ($1, $2, 'staged', $3, $4, NOW() + INTERVAL '1 day')",
  )
  .bind(ws_import_id)
  .bind(user_id)
  .bind(&ws_import_key)
  .bind(format!("fp-{tag}"))
  .execute(&pool)
  .await
  .expect("seed workspace_imports");

  // 3. Seed global & asset namespaces.
  let avatar_rel = format!("u-{tag}.png");
  let avatar_full = format!("avatars/{avatar_rel}");
  sqlx::query("UPDATE users SET avatar_key = $2 WHERE id = $1")
    .bind(user_id)
    .bind(&avatar_rel)
    .execute(&pool)
    .await
    .expect("seed user avatar_key");

  let copilot_session_id = Uuid::new_v4();
  let copilot_output_key = format!("copilot-output/{ws_id}/{user_id}/{}", Uuid::new_v4());
  let copilot_legacy_key = format!("copilot/legacy-{tag}.pdf");
  sqlx::query("INSERT INTO copilot_sessions (id, user_id, workspace_id, title) VALUES ($1, $2, $3, 'inv-test')")
    .bind(copilot_session_id)
    .bind(user_id)
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("seed copilot_sessions");
  sqlx::query(
    "INSERT INTO copilot_messages (session_id, role, content)
     VALUES ($1, 'assistant', jsonb_build_object('__attachmentRefs', jsonb_build_array(
       jsonb_build_object('blobKey', $2::text),
       jsonb_build_object('blobKey', $3::text)
     )))",
  )
  .bind(copilot_session_id)
  .bind(&copilot_output_key)
  .bind(&copilot_legacy_key)
  .execute(&pool)
  .await
  .expect("seed copilot_messages");

  let pdf_brand_id = Uuid::new_v4();
  let pdf_brand_key = format!("pdf-brand/{ws_id}/{tag}/logo");
  let style_static_id = Uuid::new_v4();
  let style_static_key = format!("style-static-{tag}.svg");
  sqlx::query(
    "INSERT INTO brand_assets (id, scope, workspace_id, slot, variant, quality_class, storage_kind, storage_key, public_path, mime, sha256)
     VALUES ($1, 'workspace', $2, 'logo', 'large', 'print', 'pdf_blob', $3, NULL, 'image/png', $4),
            ($5, 'workspace', $2, 'product_mark', 'mark', 'web', 'style_static', $6, '/style/test.svg', 'image/svg+xml', $4)",
  )
  .bind(pdf_brand_id)
  .bind(ws_id)
  .bind(&pdf_brand_key)
  .bind("d".repeat(64))
  .bind(style_static_id)
  .bind(&style_static_key)
  .execute(&pool)
  .await
  .expect("seed brand_assets");

  let pdf_font_id = Uuid::new_v4();
  let pdf_font_key = format!("pdf-fonts/{tag}/test.ttf");
  sqlx::query(
    "INSERT INTO pdf_fonts (id, family_name, style, weight, blob_key, sha256, license, license_status, uploaded_by)
     VALUES ($1, $2, 'normal', 400, $3, $4, 'OFL-1.1', 'approved', $5)",
  )
  .bind(pdf_font_id)
  .bind(format!("InvFont-{tag}"))
  .bind(&pdf_font_key)
  .bind(format!("f{tag:0<63}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_fonts");

  let font_family_id = Uuid::new_v4();
  let uploaded_font_asset_key = format!("pdf-fonts/uploaded-{tag}.ttf");
  sqlx::query(
    "INSERT INTO font_families (id, slug, display_name, css_family, generic_class, source, license_spdx, license_status)
     VALUES ($1, $2, $2, $2, 'sans', 'uploaded', 'OFL-1.1', 'approved')",
  )
  .bind(font_family_id)
  .bind(format!("uploaded-font-{tag}"))
  .execute(&pool)
  .await
  .expect("seed uploaded font_families");
  sqlx::query(
    "INSERT INTO font_assets (family_id, usage, format, style, weight_min, weight_max, weight_default, asset_key, sha256, mime)
     VALUES ($1, 'pdf', 'ttf', 'normal', 400, 400, 400, $2, $3, 'font/ttf')",
  )
  .bind(font_family_id)
  .bind(&uploaded_font_asset_key)
  .bind("e".repeat(64))
  .execute(&pool)
  .await
  .expect("seed uploaded font_assets");

  let pdf_icc_id = Uuid::new_v4();
  let pdf_icc_key = format!("pdf-icc/{tag}/profile.icc");
  sqlx::query(
    "INSERT INTO pdf_icc_profiles (id, name, profile_type, blob_key, sha256, uploaded_by)
     VALUES ($1, $2, 'sRGB', $3, $4, $5)",
  )
  .bind(pdf_icc_id)
  .bind(format!("icc-{tag}"))
  .bind(&pdf_icc_key)
  .bind(format!("1{tag:0<63}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_icc_profiles");

  let pdf_tpl_id = Uuid::new_v4();
  let pdf_tpl_key = format!("pdf-templates/{pdf_tpl_id}/main.typ");
  sqlx::query(
    "INSERT INTO pdf_templates (id, slug, name, version, schema_version, created_by)
     VALUES ($1, $2, $2, '1.0.0', '1', $3)",
  )
  .bind(pdf_tpl_id)
  .bind(format!("tpl-{tag}"))
  .bind(user_id)
  .execute(&pool)
  .await
  .expect("seed pdf_templates");
  sqlx::query(
    "INSERT INTO pdf_template_files (template_id, file_path, blob_key, content_hash)
     VALUES ($1, 'main.typ', $2, $3)",
  )
  .bind(pdf_tpl_id)
  .bind(&pdf_tpl_key)
  .bind("2".repeat(64))
  .execute(&pool)
  .await
  .expect("seed pdf_template_files");

  let tpl_entry_id = Uuid::new_v4();
  let tpl_rev_id = Uuid::new_v4();
  let tpl_import_job_id = Uuid::new_v4();
  let tpl_bundle_key = format!("template-registry/bundles/deck-{tag}/1.0.0/{}.zip", "3".repeat(64));
  let tpl_cover_key = format!(
    "template-registry/previews/deck-{tag}/1.0.0/{}/cover.webp",
    "3".repeat(64)
  );
  let tpl_layout_key = format!(
    "template-registry/previews/deck-{tag}/1.0.0/{}/layouts/two-column.webp",
    "3".repeat(64)
  );
  let tpl_import_blob_key = format!("template-registry/imports/{tpl_import_job_id}.zip");
  sqlx::query("INSERT INTO template_catalog_entries (id, slug, title) VALUES ($1, $2, 'Inv Deck')")
    .bind(tpl_entry_id)
    .bind(format!("deck-{tag}"))
    .execute(&pool)
    .await
    .expect("seed template_catalog_entries");
  sqlx::query(
    "INSERT INTO template_revisions (id, template_id, version, state, bundle_blob_id, preview_blob_id)
     VALUES ($1, $2, '1.0.0', 'published', $3, $4)",
  )
  .bind(tpl_rev_id)
  .bind(tpl_entry_id)
  .bind(&tpl_bundle_key)
  .bind(&tpl_cover_key)
  .execute(&pool)
  .await
  .expect("seed template_revisions");
  sqlx::query(
    "INSERT INTO template_import_jobs (id, uploaded_blob_id, state)
     VALUES ($1, $2, 'pending')",
  )
  .bind(tpl_import_job_id)
  .bind(&tpl_import_blob_key)
  .execute(&pool)
  .await
  .expect("seed template_import_jobs");

  // --- Assertions on `unused.sql` ---
  let filter_keys = vec![
    promo_final_rel.clone(),
    baseline_rel.clone(),
    conflict_rel.clone(),
    pdf_rel.clone(),
    unref_rel.clone(),
  ];
  let (unused_total, unused_rows) = blob_store
    .unused_blob_page(ws_id, 0, 20, Some(&filter_keys))
    .await
    .expect("unused_blob_page query")
    .expect("unused_blob_page must be ready when dirty=false");
  assert_eq!(
    unused_total, 1,
    "only the genuinely unreferenced blob may appear in unused.sql"
  );
  assert_eq!(unused_rows[0].key, unref_rel);

  // --- Assertions on `collect_global_references` AND live `check_storage_key_status` ---
  let snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect global references");
  assert!(snapshot.workspace_usage_fence_ready);

  let expected_protected = [
    (&promo_final_full, StorageObjectNamespace::WorkspaceBlob),
    (&baseline_full, StorageObjectNamespace::WorkspaceBlob),
    (&conflict_full, StorageObjectNamespace::WorkspaceBlob),
    (&pdf_full, StorageObjectNamespace::WorkspaceBlob),
    (&pdf_root_full, StorageObjectNamespace::PdfExport),
    (&promo_stage_key, StorageObjectNamespace::GitSyncStaging),
    (&ws_multipart_key, StorageObjectNamespace::MultipartStaging),
    (&global_multipart_key, StorageObjectNamespace::MultipartStaging),
    (&xws_stage_key, StorageObjectNamespace::WorkspaceContentStaging),
    (&ws_import_key, StorageObjectNamespace::WorkspaceImportStaging),
    (&avatar_full, StorageObjectNamespace::Avatars),
    (&copilot_output_key, StorageObjectNamespace::Copilot),
    (&copilot_legacy_key, StorageObjectNamespace::Copilot),
    (&pdf_brand_key, StorageObjectNamespace::PdfBrand),
    (&pdf_font_key, StorageObjectNamespace::PdfFonts),
    (&uploaded_font_asset_key, StorageObjectNamespace::PdfFonts),
    (&pdf_icc_key, StorageObjectNamespace::PdfIcc),
    (&pdf_tpl_key, StorageObjectNamespace::PdfTemplates),
    (&tpl_bundle_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_cover_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_layout_key, StorageObjectNamespace::TemplateRegistry),
    (&tpl_import_blob_key, StorageObjectNamespace::TemplateRegistry),
  ];

  for (key, expected_ns) in expected_protected {
    assert_eq!(
      snapshot.classify_key(key, "copilot/"),
      (expected_ns, StorageKeyReferenceStatus::Referenced),
      "snapshot must protect live key {key}"
    );
    let live = inventory
      .check_storage_key_status(key, "copilot/")
      .await
      .expect("live status check");
    assert_eq!(
      live,
      StorageKeyReferenceStatus::Referenced,
      "live check must protect key {key}"
    );
  }

  // Non-object-storage `style_static` must NOT be inserted into `live_storage_keys`.
  assert!(
    !snapshot.live_storage_keys.contains(&style_static_key),
    "style_static brand asset must stay excluded from object-storage inventory"
  );

  // Genuine unreferenced objects across namespaces are classified Unreferenced.
  for unref_key in [
    unref_full.as_str(),
    "startup-probe/probe-1.txt",
    "copilot-output/00000000-0000-0000-0000-000000000000/00000000-0000-0000-0000-000000000000/orphan",
    "template-registry/previews/missing/1.0.0/dead/layouts/missing.webp",
  ] {
    assert_eq!(
      snapshot.classify_key(unref_key, "copilot/").1,
      StorageKeyReferenceStatus::Unreferenced,
      "unreferenced key {unref_key} must be classified Unreferenced"
    );
    assert_eq!(
      inventory
        .check_storage_key_status(unref_key, "copilot/")
        .await
        .expect("live check for unreferenced"),
      StorageKeyReferenceStatus::Unreferenced
    );
  }

  // --- Global dirty `document_blob_usage` fence ---
  sqlx::query("UPDATE document_blob_usage SET dirty = true WHERE workspace_id = $1 AND doc_id = $2")
    .bind(ws_id)
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("set dirty fence");

  let fenced_snapshot = inventory
    .collect_global_references("copilot/")
    .await
    .expect("collect fenced snapshot");
  assert!(!fenced_snapshot.workspace_usage_fence_ready);
  assert_eq!(
    fenced_snapshot.classify_key(&unref_full, "copilot/"),
    (StorageObjectNamespace::WorkspaceBlob, StorageKeyReferenceStatus::Fenced),
    "dirty document_blob_usage must fence workspace blob classification fail-closed"
  );
  assert_eq!(
    inventory
      .check_storage_key_status(&unref_full, "copilot/")
      .await
      .expect("live fenced check"),
    StorageKeyReferenceStatus::Fenced
  );
  assert!(
    blob_store
      .unused_blob_page(ws_id, 0, 20, Some(&filter_keys))
      .await
      .expect("unused_blob_page while dirty")
      .is_none(),
    "unused.sql must fail closed when any document_blob_usage row is dirty"
  );

  // Clean up all seeded records explicitly, asserting every delete succeeds.
  sqlx::query("DELETE FROM template_import_jobs WHERE id = $1")
    .bind(tpl_import_job_id)
    .execute(&pool)
    .await
    .expect("cleanup template_import_jobs");
  sqlx::query("DELETE FROM template_revisions WHERE id = $1")
    .bind(tpl_rev_id)
    .execute(&pool)
    .await
    .expect("cleanup template_revisions");
  sqlx::query("DELETE FROM template_catalog_entries WHERE id = $1")
    .bind(tpl_entry_id)
    .execute(&pool)
    .await
    .expect("cleanup template_catalog_entries");
  sqlx::query("DELETE FROM pdf_template_files WHERE template_id = $1")
    .bind(pdf_tpl_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_template_files");
  sqlx::query("DELETE FROM pdf_templates WHERE id = $1")
    .bind(pdf_tpl_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_templates");
  sqlx::query("DELETE FROM pdf_icc_profiles WHERE id = $1")
    .bind(pdf_icc_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_icc_profiles");
  sqlx::query("DELETE FROM font_assets WHERE family_id = $1")
    .bind(font_family_id)
    .execute(&pool)
    .await
    .expect("cleanup font_assets");
  sqlx::query("DELETE FROM font_families WHERE id = $1")
    .bind(font_family_id)
    .execute(&pool)
    .await
    .expect("cleanup font_families");
  sqlx::query("DELETE FROM pdf_fonts WHERE id = $1")
    .bind(pdf_font_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_fonts");
  sqlx::query("DELETE FROM brand_assets WHERE id = ANY($1)")
    .bind([pdf_brand_id, style_static_id].as_slice())
    .execute(&pool)
    .await
    .expect("cleanup brand_assets");
  sqlx::query("DELETE FROM copilot_sessions WHERE id = $1")
    .bind(copilot_session_id)
    .execute(&pool)
    .await
    .expect("cleanup copilot_sessions");
  sqlx::query("DELETE FROM workspace_imports WHERE id = $1")
    .bind(ws_import_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_imports");
  sqlx::query("DELETE FROM workspace_content_operation_staging WHERE operation_id = $1")
    .bind(xws_op_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_content_operation_staging");
  sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
    .bind(xws_op_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace_content_operations");
  sqlx::query("DELETE FROM multipart_blob_parts WHERE workspace_id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup multipart_blob_parts");
  sqlx::query("DELETE FROM pdf_export_jobs WHERE id = $1")
    .bind(pdf_job_id)
    .execute(&pool)
    .await
    .expect("cleanup pdf_export_jobs");
  sqlx::query("DELETE FROM git_sync_blob_promotions WHERE id = $1")
    .bind(promo_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_blob_promotions");
  sqlx::query("DELETE FROM git_sync_file_conflicts WHERE profile_id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_file_conflicts");
  sqlx::query("DELETE FROM git_sync_file_baselines WHERE profile_id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_file_baselines");
  sqlx::query("DELETE FROM git_sync_runs WHERE id = $1")
    .bind(run_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_runs");
  sqlx::query("DELETE FROM git_sync_profiles WHERE id = $1")
    .bind(profile_id)
    .execute(&pool)
    .await
    .expect("cleanup git_sync_profiles");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws_id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  helpers::cleanup_users(&pool, &[user_id]).await;
}
