// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

//! P0-02 transport-boundary regressions.
//!
//! These tests deliberately cross the HTTP and GraphQL boundaries. A
//! PermissionService unit test cannot prove that a handler checked the
//! resolved document before loading payloads, history or attachment storage.

use crate::helpers;
use axum::{
  body::Body,
  http::{Request, StatusCode},
};
use http_body_util::BodyExt;
use myoxus_application::auth::AuthStore;
use myoxus_application::permission::AccessController;
use myoxus_infrastructure::auth::SqlxAuthStore;
use serde_json::json;
use sqlx::PgPool;
use tower::ServiceExt;
use uuid::Uuid;

#[test]
fn docx_import_creates_one_populated_page_and_denies_readonly_creation() {
  helpers::block_on_large_stack("docx-import-page-acl", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|config| {
      config.cors.allowed_origins.push("https://docx-client.example".into());
    })
    .await;
    let (owner, owner_session) = helpers::seed_user(&pool, &auth_store, "docx_import_owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth_store, "docx_import_reader").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    add_workspace_role(&pool, workspace, reader, "Reader").await;
    let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://localhost:6380".into());
    let mut broadcasts = redis::Client::open(redis_url)
      .unwrap()
      .get_async_pubsub()
      .await
      .unwrap();
    broadcasts
      .psubscribe(format!("*:ws:broadcast:{workspace}"))
      .await
      .unwrap();
    let mut source = wordcraft_doc::Document::from_text("This content must survive the import");
    source.core.title = "Imported Word title".into();
    use base64::Engine as _;
    let png = base64::engine::general_purpose::STANDARD.decode("iVBORw0KGgoAAAANSUhEUgAAAEAAAAAQCAIAAAAphe5+AAAANklEQVR4nO3PQQkAMAzAwMqb7EmriD2OQSACLjPn/p0XNKAFDWhBA1rQgBY0oAUNaEEDWvDWAoEhID07ckR4AAAAAElFTkSuQmCC").unwrap();
    source
      .media
      .insert("figure.png".into(), std::sync::Arc::new(png.clone()));
    let mut figure = wordcraft_doc::Paragraph::new();
    figure
      .insert_object(
        0,
        wordcraft_doc::InlineObject::Image {
          media: "figure.png".into(),
          w: 48.0,
          h: 12.0,
          alt: "Source figure".into(),
          float: Default::default(),
          crop: [0.0; 4],
          fx: Default::default(),
          ole: None,
        },
        &wordcraft_doc::CharProps::default(),
      )
      .unwrap();
    source.body.push(wordcraft_doc::para_block(figure));
    let bytes = wordcraft_docx::write(&source).expect("real Word package");
    let boundary = "myoxus-docx-import-boundary";
    let upload = |content: &[u8]| {
      let mut body = format!("--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"source.docx\"\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\n\r\n").into_bytes();
      body.extend_from_slice(content);
      body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
      body
    };
    let request = |session, body: Vec<u8>| {
      Request::builder()
        .method("POST")
        .uri(format!("/api/workspaces/{workspace}/docs/import/docx"))
        .header("cookie", format!("affine_session={session}"))
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap()
    };

    let denied = app
      .clone()
      .oneshot(request(reader_session, upload(&bytes)))
      .await
      .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);
    let invalid = app
      .clone()
      .oneshot(request(owner_session, upload(b"not a Word archive")))
      .await
      .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let created = app
      .clone()
      .oneshot(request(owner_session, upload(&bytes)))
      .await
      .unwrap();
    let status = created.status();
    let json: serde_json::Value =
      serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(status, StatusCode::CREATED, "{json}");
    assert_eq!(json["title"], "Imported Word title");
    assert_eq!(json["bestEffort"], true);
    let key = json["id"].as_str().expect("ordinary page key");
    use futures_util::StreamExt as _;
    let mut stream = broadcasts.on_message();
    let delivery = tokio::time::timeout(std::time::Duration::from_secs(5), async {
      let mut delivered = Vec::new();
      for _ in 0..4 {
        let message = stream.next().await.ok_or("broadcast subscription closed")?;
        let payload = message
          .get_payload::<String>()
          .map_err(|_| "invalid broadcast payload")?;
        let value: myoxus_infrastructure::redis::workspace_broadcast::CrossInstanceBroadcast =
          serde_json::from_str(&payload).map_err(|_| "invalid broadcast envelope")?;
        delivered.push(value);
      }
      Ok::<_, &str>(delivered)
    })
    .await;
    drop(stream);
    drop(broadcasts);
    let response = app
      .clone()
      .oneshot(
        Request::builder()
          .uri(format!("/api/workspaces/{workspace}/docs/{key}"))
          .header("cookie", format!("affine_session={owner_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    let snapshot = response.into_body().collect().await.unwrap().to_bytes();
    let extracted = yjs::extract_text_from_yjs(&snapshot).expect("created editable snapshot");
    assert!(extracted.markdown.contains("This content must survive the import"));
    let page_count: i64 = sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id = $1 AND is_workspace_root = false AND title = 'Imported Word title'")
      .bind(workspace).fetch_one(&pool).await.unwrap();
    assert_eq!(page_count, 1, "denied and malformed requests must not create a page");

    let export_request = |session| {
      Request::builder()
        .method("POST")
        .uri(format!("/api/workspaces/{workspace}/docs/{key}/export/docx"))
        .header("origin", "https://docx-client.example")
        .header("cookie", format!("affine_session={session}"))
        .body(Body::empty())
        .unwrap()
    };
    let exported = app.clone().oneshot(export_request(reader_session)).await.unwrap();
    let status = exported.status();
    let headers = exported.headers().clone();
    let bytes = exported.into_body().collect().await.unwrap().to_bytes();
    for key in state.blob().list_all_workspace_blob_keys(workspace).await.unwrap() {
      state
        .blob()
        .delete_imported_blob(workspace, &key)
        .await
        .expect("remove only this test's media");
    }
    let media_directory = std::path::Path::new("test-storage").join(workspace.to_string());
    if media_directory.exists() {
      std::fs::remove_dir_all(media_directory).expect("remove this test's empty workspace storage directories");
    }
    let delivered = delivery
      .expect("committed DOCX must publish live leaf/root updates")
      .expect("broadcast subscription must remain valid");
    let root_key = workspace.to_string();
    assert_eq!(
      delivered
        .iter()
        .map(|value| value.payload["docId"].as_str().unwrap())
        .collect::<Vec<_>>(),
      vec![key, key, root_key.as_str(), root_key.as_str()]
    );
    assert_eq!(
      delivered.iter().map(|value| value.event.as_str()).collect::<Vec<_>>(),
      vec![
        "space:broadcast-doc-update",
        "space:broadcast-doc-updates",
        "space:broadcast-doc-update",
        "space:broadcast-doc-updates"
      ]
    );
    assert_eq!(status, StatusCode::OK, "{}", String::from_utf8_lossy(&bytes));
    assert_eq!(headers["access-control-allow-origin"], "https://docx-client.example");
    let exposed = headers["access-control-expose-headers"].to_str().unwrap();
    assert!(exposed.contains("x-myoxus-conversion-warnings") && exposed.contains("content-disposition"));
    assert_eq!(
      headers["content-type"],
      "application/vnd.openxmlformats-officedocument.wordprocessingml.document"
    );
    assert!(
      headers["content-disposition"]
        .to_str()
        .unwrap()
        .contains("Imported%20Word%20title.docx")
    );
    assert!(
      serde_json::from_str::<Vec<serde_json::Value>>(headers["x-myoxus-conversion-warnings"].to_str().unwrap())
        .unwrap()
        .is_empty()
    );
    let word = wordcraft_docx::read(&bytes).expect("actual server file");
    assert!(
      word.media.values().any(|bytes| bytes.as_ref() == &png),
      "HTTP export must include original private image bytes"
    );
    assert!(
      wordcraft_docx::embedded_fonts(&word)
        .iter()
        .any(|font| font.name == "Inter" && !font.data.is_empty()),
      "The HTTP download must carry its resolved theme font bytes"
    );
    assert_eq!(word.core.title, "Imported Word title");
    assert!(word.body.iter().any(|block| matches!(&**block, wordcraft_doc::Block::Para(paragraph) if paragraph.plain_text().contains("This content must survive the import"))));
    // Target authorization is independent of permission to export the source.
    // A cached native alias must not expose an inaccessible document's title.
    let readable_target = helpers::create_doc(&pool, workspace, owner).await;
    let readable_key: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id=$1")
      .bind(readable_target)
      .fetch_one(&pool)
      .await
      .unwrap();
    let private_workspace = helpers::create_workspace(&pool, owner).await;
    let private_target = helpers::create_doc(&pool, private_workspace, owner).await;
    let private_key: String = sqlx::query_scalar("SELECT external_id FROM docs WHERE id=$1")
      .bind(private_target)
      .fetch_one(&pool)
      .await
      .unwrap();
    let mut reference_source = yjs::YjsDocumentBuilder::new("References");
    let mut allowed = yjs::YjsTextSegment::plain(" ");
    allowed.reference = Some(yjs::MarkdownDocumentReference {
      page_id: readable_key.clone(),
      title: Some("Allowed visible alias".into()),
      description: None,
      params: Some(serde_json::json!({"blockIds":["target-block"]})),
    });
    let mut denied = yjs::YjsTextSegment::plain(" ");
    denied.reference = Some(yjs::MarkdownDocumentReference {
      page_id: private_key.clone(),
      title: Some("PRIVATE CACHED TARGET TITLE".into()),
      description: None,
      params: None,
    });
    let mut malformed = yjs::YjsTextSegment::plain(" ");
    malformed.reference = Some(yjs::MarkdownDocumentReference {
      page_id: readable_key.clone(),
      title: Some("PRIVATE MALFORMED SCOPE".into()),
      description: None,
      params: None,
    });
    reference_source.push_paragraph(&[
      yjs::YjsTextSegment::plain("Reference source "),
      allowed,
      denied,
      malformed,
    ]);
    let scoped_snapshot = {
      use yrs::updates::decoder::Decode;
      use yrs::{Map, ReadTxn, Text, Transact};
      let document = yrs::Doc::new();
      let blocks = document.get_or_insert_map("blocks");
      let mut txn = document.transact_mut();
      txn
        .apply_update(yrs::Update::decode_v1(&reference_source.encode()).unwrap())
        .unwrap();
      let texts = blocks
        .iter(&txn)
        .filter_map(|(_, block)| match block {
          yrs::Out::YMap(block) => block.get(&txn, "prop:text"),
          _ => None,
        })
        .filter_map(|value| match value {
          yrs::Out::YText(text) => Some(text),
          _ => None,
        })
        .collect::<Vec<_>>();
      for text in texts {
        let mut offset = 0;
        for run in text.diff(&txn, |_| ()) {
          let length = match &run.insert {
            yrs::Out::Any(yrs::Any::String(text)) => text.len() as u32,
            _ => 1,
          };
          if let Some(yrs::Any::Map(reference)) = run.attributes.as_deref().and_then(|attrs| attrs.get("reference")) {
            let mut reference = (**reference).clone();
            let scope = if reference.get("pageId") == Some(&yrs::Any::String(private_key.clone().into())) {
              Some(yrs::Any::String(private_workspace.to_string().into()))
            } else if reference.get("title") == Some(&yrs::Any::String("PRIVATE MALFORMED SCOPE".into())) {
              Some(yrs::Any::Null)
            } else {
              None
            };
            if let Some(scope) = scope {
              reference.insert("workspaceId".into(), scope);
              text.format(
                &mut txn,
                offset,
                length,
                yrs::types::Attrs::from([("reference".into(), yrs::Any::Map(std::sync::Arc::new(reference)))]),
              );
            }
          }
          offset += length;
        }
      }
      txn.encode_state_as_update_v1(&yrs::StateVector::default())
    };
    // Metadata-only references must not require reading/archiving file bodies.
    // Their workspace-scoped authority is separate from the source Page ACL.
    let media = [
      (
        format!("docx-file-{}", Uuid::new_v4()),
        workspace,
        "text/plain",
        "Visible file.txt",
      ),
      (
        format!("docx-audio-{}", Uuid::new_v4()),
        workspace,
        "audio/wav",
        "Visible audio.wav",
      ),
      (
        format!("docx-video-{}", Uuid::new_v4()),
        workspace,
        "video/mp4",
        "Visible video.mp4",
      ),
      (
        format!("docx-private-{}", Uuid::new_v4()),
        private_workspace,
        "text/plain",
        "PRIVATE BLOB CACHED NAME",
      ),
    ];
    for (key, scope, mime, _) in &media {
      sqlx::query("INSERT INTO blobs (workspace_id,key,size,mime,status) VALUES ($1,$2,5,$3,'completed')")
        .bind(scope)
        .bind(key)
        .bind(mime)
        .execute(&pool)
        .await
        .unwrap();
    }
    let scoped_snapshot = yjs::append_imported_attachments(
      &scoped_snapshot,
      &media
        .iter()
        .map(|(key, _, mime, name)| yjs::ImportedAttachment {
          source_id: key.clone(),
          name: (*name).into(),
          mime: (*mime).into(),
          size: 5,
        })
        .collect::<Vec<_>>(),
    )
    .unwrap();
    let (reference_doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace, owner, Some("References".into()), scoped_snapshot)
      .await
      .unwrap();
    let references = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!(
            "/api/workspaces/{workspace}/docs/{}/export/docx",
            reference_doc.external_id
          ))
          .header("cookie", format!("affine_session={reader_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(references.status(), StatusCode::OK);
    let warnings: serde_json::Value = serde_json::from_str(
      references
        .headers()
        .get("x-myoxus-conversion-warnings")
        .unwrap()
        .to_str()
        .unwrap(),
    )
    .unwrap();
    assert!(
      warnings
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning["code"] == "media_reference_normalized" && warning["count"] == 3)
    );
    assert!(
      warnings
        .as_array()
        .unwrap()
        .iter()
        .any(|warning| warning["code"] == "media_reference_omitted" && warning["count"] == 1)
    );
    let reference_bytes = references.into_body().collect().await.unwrap().to_bytes();
    let reference_word = wordcraft_docx::read(&reference_bytes).unwrap();
    let paragraphs = reference_word
      .body
      .iter()
      .filter_map(|block| match &**block {
        wordcraft_doc::Block::Para(paragraph) => Some(paragraph),
        _ => None,
      })
      .collect::<Vec<_>>();
    let reference_text = paragraphs
      .iter()
      .map(|paragraph| paragraph.final_text())
      .collect::<String>();
    assert!(reference_text.contains("Allowed visible alias") && reference_text.contains("[Unavailable document]"));
    assert!(!reference_text.contains("PRIVATE CACHED TARGET TITLE"));
    assert!(!reference_text.contains("PRIVATE MALFORMED SCOPE"));
    for label in [
      "Attachment: Visible file.txt",
      "Audio: Visible audio.wav",
      "Video: Visible video.mp4",
    ] {
      assert!(reference_text.contains(label), "{label}");
    }
    assert_eq!(
      reference_text.matches("Binary/player is not embedded in Word.").count(),
      4
    );
    assert!(reference_text.contains("[Attachment unavailable]"));
    assert!(!reference_text.contains("PRIVATE BLOB CACHED NAME"));
    assert!(
      reference_word.media.is_empty(),
      "A Word reference is not an attachment archive"
    );
    let destinations = paragraphs
      .iter()
      .flat_map(|paragraph| &paragraph.runs)
      .filter_map(|run| run.props.link.as_deref())
      .collect::<String>();
    for (key, _, _, _) in &media {
      assert!(
        !reference_text.contains(key) && !destinations.contains(key),
        "Private blob keys must never become Word labels or URLs"
      );
    }
    assert!(destinations.contains(&format!(
      "/workspace/{workspace}/{}?blockIds=",
      reference_doc.external_id
    )));
    for (key, scope, _, _) in &media {
      sqlx::query("DELETE FROM blobs WHERE workspace_id=$1 AND key=$2")
        .bind(scope)
        .bind(key)
        .execute(&pool)
        .await
        .unwrap();
    }
    assert_eq!(reference_text.matches("[Unavailable document]").count(), 2);
    assert!(
      paragraphs.iter().flat_map(|paragraph| &paragraph.runs).any(|run| run
        .props
        .link
        .as_deref()
        .is_some_and(|url| url.contains(&format!("/workspace/{workspace}/{readable_key}"))
          && url.contains("blockIds=target-block")))
    );
    sqlx::query("UPDATE workspace_memberships SET role = 'External' WHERE workspace_id = $1 AND user_id = $2")
      .bind(workspace)
      .bind(reader)
      .execute(&pool)
      .await
      .unwrap();
    let denied_export = app.clone().oneshot(export_request(reader_session)).await.unwrap();
    assert_eq!(denied_export.status(), StatusCode::FORBIDDEN);

    helpers::cleanup_users(&pool, &[owner, reader]).await;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(workspace)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(remaining, 0, "import test must not leave a workspace behind");
  });
}

async fn add_workspace_role(pool: &PgPool, workspace_id: Uuid, user_id: Uuid, role: &str) {
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, $3, 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(user_id)
  .bind(role)
  .execute(pool)
  .await
  .expect("workspace role must be persisted");
}

async fn add_doc_role(pool: &PgPool, doc_id: Uuid, user_id: Uuid, role: &str) {
  sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, $3)")
    .bind(user_id)
    .bind(doc_id)
    .bind(role)
    .execute(pool)
    .await
    .expect("document role must be persisted");
}

/// Exercise the SQLx implementation of the P0 bulk role contract against the
/// migrated schema, including the no-query-equivalent empty input behavior.
#[test]
fn sqlx_bulk_document_roles_returns_only_explicit_overrides() {
  helpers::block_on_large_stack("p002-bulk-role-sql", || async {
    let pool = helpers::setup_pool().await;
    let owner_id = helpers::create_user(&pool, "p002_bulk_owner", false).await;
    let granted_id = helpers::create_user(&pool, "p002_bulk_granted", false).await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    let first_doc = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let second_doc = helpers::create_doc(&pool, workspace_id, owner_id).await;
    add_doc_role(&pool, first_doc, granted_id, "Reader").await;

    let store = SqlxAuthStore::from_pool(pool.clone());
    let roles = store
      .get_doc_roles_bulk(granted_id, &[first_doc, second_doc])
      .await
      .expect("bulk SQL role read");
    assert_eq!(roles.get(&first_doc), Some(&myoxus_domain::entities::DocRole::Reader));
    assert!(
      !roles.contains_key(&second_doc),
      "bulk role read must omit absent overrides"
    );
    assert!(
      store
        .get_doc_roles_bulk(granted_id, &[])
        .await
        .expect("empty bulk SQL role read")
        .is_empty(),
      "empty bulk role read must return an empty map"
    );

    helpers::cleanup_users(&pool, &[owner_id, granted_id]).await;
  });
}

fn graphql_errors(value: &serde_json::Value) -> bool {
  value
    .get("errors")
    .and_then(serde_json::Value::as_array)
    .is_some_and(|errors| !errors.is_empty())
}

/// A reader can resolve document metadata, but the permanent-delete mutation
/// must still fail at the document action boundary.
#[test]
fn reader_can_resolve_metadata_but_cannot_hard_delete() {
  helpers::block_on_large_stack("p002-reader-hard-delete", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "p002_transport_owner").await;
    let (reader_id, reader_session) = helpers::seed_user(&pool, &auth_store, "p002_transport_reader").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    add_workspace_role(&pool, workspace_id, reader_id, "Reader").await;
    let doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;

    let loaded = helpers::gql(
    &app,
    reader_session,
    json!({
      "query": "query($workspaceId: String!, $docId: String!) { workspace(id: $workspaceId) { doc(docId: $docId) { id } } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() }
    }),
  )
  .await;
    assert!(!graphql_errors(&loaded), "reader metadata load must succeed: {loaded}");
    assert_eq!(loaded["data"]["workspace"]["doc"]["id"], doc_id.to_string());

    let denied_delete = helpers::gql(
    &app,
    reader_session,
    json!({
      "query": "mutation($input: DeleteDocumentPermanentlyInput!) { deleteDocumentPermanently(input: $input) { deleted } }",
      "variables": { "input": { "workspaceId": workspace_id.to_string(), "docId": doc_id.to_string() } }
    }),
  )
  .await;
    assert!(
      graphql_errors(&denied_delete),
      "reader hard-delete must be denied: {denied_delete}"
    );
    let still_present: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM docs WHERE id = $1)")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .expect("document existence query");
    assert!(still_present, "denied reader delete must not remove the document");

    let permission = myoxus_application::permission::PermissionService::new(auth_store.clone());
    let resource = myoxus_application::permission::DocResource {
      user_id: reader_id,
      workspace_id,
      doc_id,
    };
    assert!(
      !permission
        .can(&resource, myoxus_domain::permission::DocAction::Update)
        .await
    );
    assert!(
      !permission
        .can(&resource, myoxus_domain::permission::DocAction::Delete)
        .await
    );

    helpers::cleanup_users(&pool, &[owner_id, reader_id]).await;
    let _ = owner_session;
  });
}

/// An External workspace member keeps workspace-level visibility for list
/// surfaces, but receives no document payload through any normal read route
/// when no explicit document role exists.
#[test]
fn external_cannot_read_payload_history_search_timestamp_or_attachment() {
  helpers::block_on_large_stack("p002-external-transport", || async {
    let (app, pool, auth_store) = helpers::setup_app_with_template_registry_and_search_service().await;
    let (owner_id, _owner_session) = helpers::seed_user(&pool, &auth_store, "p002_external_owner").await;
    let (external_id, external_session) = helpers::seed_user(&pool, &auth_store, "p002_external_reader").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    add_workspace_role(&pool, workspace_id, external_id, "External").await;
    let doc_id = helpers::create_doc(&pool, workspace_id, owner_id).await;
    let doc_key = doc_id.to_string();

    let (status, _) = helpers::get_json(
      &app,
      external_session,
      &format!("/api/workspaces/{workspace_id}/docs/{doc_key}"),
    )
    .await;
    assert_eq!(status, 403, "payload read must be denied before the doc load");

    let (status, _) = helpers::get_json(
      &app,
      external_session,
      &format!("/api/workspaces/{workspace_id}/docs/{doc_key}/histories/0"),
    )
    .await;
    assert_eq!(
      status, 403,
      "history read must be denied before timestamp parsing/storage"
    );

    let (status, _) = helpers::get_json(
      &app,
      external_session,
      &format!("/rpc/workspaces/{workspace_id}/docs/{doc_key}/content"),
    )
    .await;
    assert_eq!(
      status, 403,
      "RPC content read must be denied before SQL payload projection"
    );

    let (status, _) = helpers::get_json(
      &app,
      external_session,
      &format!("/api/workspaces/{workspace_id}/docs/{doc_key}/comment-attachments/missing"),
    )
    .await;
    assert_eq!(status, 403, "comment attachment read must be denied by document ACL");

    crate::document_event_acl_test::assert_workspace_timestamp_denied(
      &app,
      &format!("affine_session={external_session}"),
      workspace_id,
    )
    .await;

    let (status, search) = helpers::get_json(
      &app,
      external_session,
      &format!("/api/workspaces/{workspace_id}/search?q=secret"),
    )
    .await;
    assert_eq!(status, 200, "workspace search remains a valid filtered response");
    assert!(
      search["items"].as_array().is_some_and(Vec::is_empty),
      "search must omit unreadable documents rather than projecting their snippets: {search}"
    );

    helpers::cleanup_users(&pool, &[owner_id, external_id]).await;
  });
}

/// The workspace root is authorized by the resolved document identity, not by
/// a client-visible prefix or by workspace membership alone.
#[test]
fn workspace_root_obeys_doc_action_without_prefix_bypass() {
  helpers::block_on_large_stack("p002-workspace-root", || async {
    let (app, pool, auth_store) = helpers::setup_app().await;
    let (owner_id, owner_session) = helpers::seed_user(&pool, &auth_store, "p002_root_owner").await;
    let (external_id, external_session) = helpers::seed_user(&pool, &auth_store, "p002_root_external").await;
    let workspace_id = helpers::create_workspace(&pool, owner_id).await;
    add_workspace_role(&pool, workspace_id, external_id, "External").await;

    sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, created_by, updated_by) VALUES ($1, $2, $1, 'Workspace Root', TRUE, 'system', $3, $3)",
  )
  .bind(workspace_id)
  .bind(workspace_id.to_string())
  .bind(owner_id)
  .execute(&pool)
  .await
  .expect("workspace root must be persisted");

    let owner_view = helpers::gql(
    &app,
    owner_session,
    json!({
      "query": "query($workspaceId: String!, $docId: String!) { workspace(id: $workspaceId) { doc(docId: $docId) { id } } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": workspace_id.to_string() }
    }),
  )
  .await;
    assert!(
      !graphql_errors(&owner_view),
      "owner must read the workspace root: {owner_view}"
    );

    let external_view = helpers::gql(
    &app,
    external_session,
    json!({
      "query": "query($workspaceId: String!, $docId: String!) { workspace(id: $workspaceId) { doc(docId: $docId) { id } } }",
      "variables": { "workspaceId": workspace_id.to_string(), "docId": workspace_id.to_string() }
    }),
  )
  .await;
    assert!(
      graphql_errors(&external_view),
      "workspace root must not bypass document ACL: {external_view}"
    );

    helpers::cleanup_users(&pool, &[owner_id, external_id]).await;
  });
}

#[test]
fn office_blocks_and_from_blob_enforce_acls_partition_blocks_and_fanout_leaf_before_root() {
  helpers::block_on_large_stack("office-blocks-from-blob-acl", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|_| {}).await;
    let (owner, owner_session) = helpers::seed_user(&pool, &auth_store, "office_blocks_owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth_store, "office_blocks_reader").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    add_workspace_role(&pool, workspace, reader, "Reader").await;

    // Seed one existing target Page for `/docs/import/office/blocks`.
    let target_doc_key = format!("target-page-{}", Uuid::new_v4());
    let target_doc_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, created_by, updated_by) VALUES ($1, $2, $3, 'Target Page', FALSE, $4, $4)",
    )
    .bind(target_doc_id)
    .bind(&target_doc_key)
    .bind(workspace)
    .bind(owner)
    .execute(&pool)
    .await
    .unwrap();

    // Build a real DOCX containing body text and a footnote.
    let mut source = wordcraft_doc::Document::new();
    source.core.title = "Inserted Office Section".into();
    let mut p = wordcraft_doc::Paragraph::with_text("Inserted office body", wordcraft_doc::CharProps::default());
    p.insert_object(
      p.text.len(),
      wordcraft_doc::InlineObject::NoteRef {
        id: 1,
        kind: wordcraft_doc::para::NoteKind::Footnote,
        custom: String::new(),
      },
      &wordcraft_doc::CharProps::default(),
    )
    .unwrap();
    source.body = vec![wordcraft_doc::para_block(p)];
    source.parts.insert(
      1,
      wordcraft_doc::Part {
        kind: wordcraft_doc::PartKind::Footnote,
        blocks: vec![wordcraft_doc::para_block(wordcraft_doc::Paragraph::with_text(
          "Inserted footnote detail",
          wordcraft_doc::CharProps::default(),
        ))],
        body: Default::default(),
      },
    );
    let docx_bytes = wordcraft_docx::write(&source).unwrap();

    let boundary = "myoxus-office-blocks-boundary";
    let build_blocks_body = |target: &str| {
      let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"targetDocId\"\r\n\r\n{target}\r\n--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"section.docx\"\r\nContent-Type: application/vnd.openxmlformats-officedocument.wordprocessingml.document\r\n\r\n"
      )
      .into_bytes();
      body.extend_from_slice(&docx_bytes);
      body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
      body
    };

    // Read-only user receives 403 on `/docs/import/office/blocks`.
    let denied_blocks = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/import/office/blocks"))
          .header("cookie", format!("affine_session={reader_session}"))
          .header("content-type", format!("multipart/form-data; boundary={boundary}"))
          .body(Body::from(build_blocks_body(&target_doc_key)))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(denied_blocks.status(), StatusCode::FORBIDDEN);

    // Owner extracts stripped blocks without creating a new Page.
    let ok_blocks = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/import/office/blocks"))
          .header("cookie", format!("affine_session={owner_session}"))
          .header("content-type", format!("multipart/form-data; boundary={boundary}"))
          .body(Body::from(build_blocks_body(&target_doc_key)))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(ok_blocks.status(), StatusCode::OK);
    let blocks_json: serde_json::Value =
      serde_json::from_slice(&ok_blocks.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(blocks_json["title"], "Inserted Office Section");
    assert_eq!(blocks_json["bestEffort"], true);
    assert!(!blocks_json["contentRootIds"].as_array().unwrap().is_empty());
    assert_eq!(blocks_json["footnoteDefinitionIds"].as_array().unwrap().len(), 1);
    assert!(
      blocks_json["blocks"].as_array().unwrap().iter().all(|b| !matches!(
        b["flavour"].as_str(),
        Some("myoxus:page" | "myoxus:surface" | "myoxus:note")
      )),
      "wrapper shells must never appear in /blocks response: {blocks_json}"
    );
    let docs_before_blob: i64 =
      sqlx::query_scalar("SELECT count(*) FROM docs WHERE workspace_id = $1 AND is_workspace_root = false")
        .bind(workspace)
        .fetch_one(&pool)
        .await
        .unwrap();
    assert_eq!(docs_before_blob, 1, "/blocks must not create a new Page");

    // Upload the DOCX as a workspace attachment blob for `/docs/import/office/from-blob`.
    let blob_key = format!("attachments/test-{}.docx", Uuid::new_v4());
    state
      .blob()
      .upload_single_part_blob(
        workspace,
        &blob_key,
        bytes::Bytes::from(docx_bytes.clone()),
        "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
        None,
        None,
      )
      .await
      .unwrap();

    // Read-only user receives 403 on `/docs/import/office/from-blob`.
    let denied_from_blob = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/import/office/from-blob"))
          .header("cookie", format!("affine_session={reader_session}"))
          .header("content-type", "application/json")
          .body(Body::from(
            json!({ "blobKey": blob_key, "filename": "attached.docx" }).to_string(),
          ))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(denied_from_blob.status(), StatusCode::FORBIDDEN);

    // Subscribe to Redis broadcast to confirm leaf-before-root fan-out order.
    let redis_url = std::env::var("TEST_REDIS_URL").unwrap_or_else(|_| "redis://localhost:6380".into());
    let mut broadcasts = redis::Client::open(redis_url)
      .unwrap()
      .get_async_pubsub()
      .await
      .unwrap();
    broadcasts
      .psubscribe(format!("*:ws:broadcast:{workspace}"))
      .await
      .unwrap();

    let created = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/import/office/from-blob"))
          .header("cookie", format!("affine_session={owner_session}"))
          .header("content-type", "application/json")
          .body(Body::from(
            json!({ "blobKey": blob_key, "filename": "attached.docx" }).to_string(),
          ))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(created.status(), StatusCode::CREATED);
    let created_json: serde_json::Value =
      serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes()).unwrap();
    let new_doc_key = created_json["id"].as_str().expect("created doc id").to_string();
    assert_eq!(created_json["title"], "Inserted Office Section");

    use futures_util::StreamExt as _;
    let mut stream = broadcasts.on_message();
    let mut seen_doc_keys = Vec::new();
    let _ = tokio::time::timeout(std::time::Duration::from_secs(5), async {
      while seen_doc_keys.len() < 2 {
        let Some(message) = stream.next().await else {
          break;
        };
        if let Ok(payload) = message.get_payload::<String>()
          && let Ok(env) =
            serde_json::from_str::<myoxus_infrastructure::redis::workspace_broadcast::CrossInstanceBroadcast>(&payload)
          && let Some(doc_id) = env.payload.get("docId").and_then(|v| v.as_str())
          && !seen_doc_keys.iter().any(|seen| seen == doc_id)
        {
          seen_doc_keys.push(doc_id.to_string());
        }
      }
    })
    .await;
    drop(stream);
    drop(broadcasts);
    assert_eq!(
      seen_doc_keys,
      vec![new_doc_key.clone(), workspace.to_string()],
      "from-blob must publish committed leaf before workspace root on Redis"
    );

    // Original attachment blob must remain completely untouched.
    let still_there = state.blob().get_blob(workspace, &blob_key).await.unwrap();
    assert_eq!(still_there.data.as_ref(), docx_bytes.as_slice());

    for key in state.blob().list_all_workspace_blob_keys(workspace).await.unwrap() {
      let _ = state.blob().hard_delete_blob(workspace, &key).await;
    }
    helpers::cleanup_users(&pool, &[owner, reader]).await;
  });
}

#[test]
fn pptx_import_and_export_roundtrip_enforces_acl_and_transcodes_webp() {
  helpers::block_on_large_stack("pptx-import-export-acl", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|config| {
      config.cors.allowed_origins.push("https://pptx-client.example".into());
    })
    .await;
    let (owner, owner_session) = helpers::seed_user(&pool, &auth_store, "pptx_import_owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth_store, "pptx_import_reader").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    add_workspace_role(&pool, workspace, reader, "Reader").await;

    // Build a real 2-slide .pptx package containing a chart (rendered to WebP on import and
    // transcoded back to PNG on export), speaker notes, hidden slide, and transition.
    let mut pres = deckcraft_model::Presentation::default();
    pres.props.title = "Board Deck Q4".into();
    let layout_id = pres.slides[0].layout;
    {
      let s1 = std::sync::Arc::make_mut(&mut pres.slides[0]);
      s1.shapes.clear();
      s1.notes = deckcraft_model::TextBody::from_text("Opening remarks for Q4");
      s1.transition = Some(deckcraft_model::Transition {
        kind: "fade".into(),
        duration_ms: 500,
        ..Default::default()
      });
      s1.shapes.push(deckcraft_model::Shape {
        id: deckcraft_model::ShapeId(10),
        name: "!!cover-title".into(),
        xfrm: Some(deckcraft_geom::Xfrm::new(40.0, 40.0, 840.0, 72.0)),
        ph: Some(deckcraft_model::Placeholder {
          kind: deckcraft_model::PhType::Title,
          idx: 0,
          ..Default::default()
        }),
        text: Some(deckcraft_model::TextBody::from_text("Board Deck Q4")),
        ..Default::default()
      });
      s1.shapes.push(deckcraft_model::Shape {
        id: deckcraft_model::ShapeId(11),
        name: "KPI Chart".into(),
        xfrm: Some(deckcraft_geom::Xfrm::new(60.0, 140.0, 400.0, 260.0)),
        kind: deckcraft_model::ShapeKind::Chart(Box::new(deckcraft_model::chart::Chart::sample(
          deckcraft_model::chart::ChartType::Bar,
        ))),
        ..Default::default()
      });
    }
    let mut s2 = deckcraft_model::Slide {
      id: deckcraft_model::SlideId(200),
      layout: layout_id,
      hidden: true,
      notes: deckcraft_model::TextBody::from_text("Backup Q&A notes"),
      ..Default::default()
    };
    s2.shapes.push(deckcraft_model::Shape {
      id: deckcraft_model::ShapeId(20),
      name: "Appendix Title".into(),
      xfrm: Some(deckcraft_geom::Xfrm::new(40.0, 40.0, 840.0, 72.0)),
      text_box: true,
      fill: Some(deckcraft_model::Fill::None),
      text: Some(deckcraft_model::TextBody::from_text("Appendix Details")),
      ..Default::default()
    });
    pres.slides.push(std::sync::Arc::new(s2));
    pres.fix_next_id();
    let pptx_bytes = deckcraft_pptx::export(&pres).expect("real pptx package");

    let boundary = "myoxus-pptx-import-boundary";
    let upload = |filename: &str, content: &[u8]| {
      let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\nContent-Type: application/vnd.openxmlformats-officedocument.presentationml.presentation\r\n\r\n"
      )
      .into_bytes();
      body.extend_from_slice(content);
      body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
      body
    };
    let import_req = |session, body: Vec<u8>| {
      Request::builder()
        .method("POST")
        .uri(format!("/api/workspaces/{workspace}/docs/import/pptx"))
        .header("cookie", format!("affine_session={session}"))
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap()
    };

    // Reader cannot import into workspace.
    let denied = app
      .clone()
      .oneshot(import_req(reader_session, upload("deck.pptx", &pptx_bytes)))
      .await
      .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    // Corrupt archive is rejected cleanly with 422.
    let invalid = app
      .clone()
      .oneshot(import_req(owner_session, upload("broken.pptx", b"not a valid pptx")))
      .await
      .unwrap();
    assert_eq!(invalid.status(), StatusCode::UNPROCESSABLE_ENTITY);

    // Owner imports valid presentation.
    let created = app
      .clone()
      .oneshot(import_req(owner_session, upload("board.pptx", &pptx_bytes)))
      .await
      .unwrap();
    let status = created.status();
    let json: serde_json::Value =
      serde_json::from_slice(&created.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(status, StatusCode::CREATED, "{json}");
    assert_eq!(json["title"], "Board Deck Q4");
    assert_eq!(json["slideCount"], 2);
    assert_eq!(json["bestEffort"], true);
    let key = json["id"].as_str().expect("created presentation doc id");

    // Verify primary_mode = 'presentation' was persisted in document_presentation_state.
    let primary_mode: Option<String> = sqlx::query_scalar(
      "SELECT p.primary_mode FROM docs d LEFT JOIN document_presentation_state p ON p.doc_id = d.id WHERE d.workspace_id = $1 AND d.external_id = $2",
    )
    .bind(workspace)
    .bind(key)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(primary_mode.as_deref(), Some("presentation"));

    // Reader can export the imported presentation as valid .pptx with WebP -> PNG transcode.
    let exported = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/{key}/export/pptx"))
          .header("origin", "https://pptx-client.example")
          .header("cookie", format!("affine_session={reader_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    let export_status = exported.status();
    let export_headers = exported.headers().clone();
    let exported_bytes = exported.into_body().collect().await.unwrap().to_bytes();
    assert_eq!(
      export_status,
      StatusCode::OK,
      "{}",
      String::from_utf8_lossy(&exported_bytes)
    );
    assert_eq!(
      export_headers["content-type"],
      "application/vnd.openxmlformats-officedocument.presentationml.presentation"
    );
    assert!(
      export_headers["content-disposition"]
        .to_str()
        .unwrap()
        .contains("Board%20Deck%20Q4.pptx")
    );
    assert_eq!(
      export_headers["access-control-allow-origin"],
      "https://pptx-client.example"
    );

    let reparsed = deckcraft_pptx::import(&exported_bytes).expect("exported bytes must parse as valid pptx");
    assert_eq!(reparsed.slides.len(), 2);
    assert!(!reparsed.slides[0].hidden);
    assert!(reparsed.slides[1].hidden);
    assert_eq!(reparsed.slides[0].notes_text().trim(), "Opening remarks for Q4");
    assert_eq!(reparsed.slides[1].notes_text().trim(), "Backup Q&A notes");
    // Chart was rasterized to WebP on import and transcoded to PNG on export!
    // Embedded fonts (`application/x-fontdata`) also reside in `reparsed.media`.
    let image_media: Vec<_> = reparsed
      .media
      .iter()
      .filter(|media| media.content_type.starts_with("image/"))
      .collect();
    assert_eq!(image_media.len(), 1);
    assert_eq!(image_media[0].content_type, "image/png");
    assert_eq!(&image_media[0].data[0..4], b"\x89PNG");

    // Exporting a plain Page doc with 0 Edgeless frames returns 422 empty_pptx.
    let page_doc_id = Uuid::new_v4();
    let page_snapshot = yjs::YjsDocumentBuilder::new("Plain Page Only").encode();
    let (plain_doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace, owner, Some("Plain Page Only".into()), page_snapshot)
      .await
      .unwrap();
    let _ = page_doc_id;
    let empty_export = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!(
            "/api/workspaces/{workspace}/docs/{}/export/pptx",
            plain_doc.external_id
          ))
          .header("cookie", format!("affine_session={owner_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(empty_export.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let err_json: serde_json::Value =
      serde_json::from_slice(&empty_export.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(err_json["code"], "empty_pptx");

    for blob_key in state.blob().list_all_workspace_blob_keys(workspace).await.unwrap() {
      let _ = state.blob().delete_imported_blob(workspace, &blob_key).await;
    }
    let media_directory = std::path::Path::new("test-storage").join(workspace.to_string());
    if media_directory.exists() {
      let _ = std::fs::remove_dir_all(media_directory);
    }
    helpers::cleanup_users(&pool, &[owner, reader]).await;
  });
}

#[test]
fn office_import_endpoint_accepts_multi_format_and_unlocks_password_protected_files() {
  helpers::block_on_large_stack("office-import-multi-format", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|_| {}).await;
    let (owner, owner_session) = helpers::seed_user(&pool, &auth_store, "office_multi_owner").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    let owner_cookie = format!("affine_session={owner_session}");

    let build_multipart = |filename: &str, bytes: &[u8], password: Option<&str>| {
      let boundary = "----myoxus-office-multi-test";
      let mut body = Vec::new();
      body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
      body.extend_from_slice(
        format!("Content-Disposition: form-data; name=\"file\"; filename=\"{filename}\"\r\n").as_bytes(),
      );
      body.extend_from_slice(b"Content-Type: application/octet-stream\r\n\r\n");
      body.extend_from_slice(bytes);
      body.extend_from_slice(b"\r\n");
      if let Some(pw) = password {
        body.extend_from_slice(format!("--{boundary}\r\n").as_bytes());
        body.extend_from_slice(b"Content-Disposition: form-data; name=\"password\"\r\n\r\n");
        body.extend_from_slice(pw.as_bytes());
        body.extend_from_slice(b"\r\n");
      }
      body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
      (boundary, body)
    };

    let post_office = |filename: &str, bytes: &[u8], password: Option<&str>| {
      let (boundary, body) = build_multipart(filename, bytes, password);
      Request::builder()
        .method("POST")
        .uri(format!("/api/workspaces/{workspace}/docs/import/office"))
        .header("cookie", &owner_cookie)
        .header("content-type", format!("multipart/form-data; boundary={boundary}"))
        .body(Body::from(body))
        .unwrap()
    };

    // 1. Multi-format happy path: `.odt`, `.rtf`, `.doc`
    let mut shared = craft_wordmodel::Document::new();
    shared.core.title = "Multi Format Sample".into();
    shared.body = vec![
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        "Hello multi-format Office",
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
    ];
    let odt_bytes = craft_odf::text::export(&shared).expect("export odt");
    let doc_bytes = craft_doc_binary::write(&shared).expect("write doc");
    let rtf_bytes = br"{\rtf1\ansi\pard Hello RTF Office\par}";

    for (name, bytes) in [
      ("sample.odt", odt_bytes.as_slice()),
      ("sample.doc", doc_bytes.as_slice()),
      ("sample.rtf", rtf_bytes.as_slice()),
    ] {
      let res = app.clone().oneshot(post_office(name, bytes, None)).await.unwrap();
      assert_eq!(res.status(), StatusCode::CREATED, "expected 201 for {name}");
    }

    // 2. Password-protected `.odt` -> 422 password_required -> 422 invalid_password -> 201 Created
    let locked_odt = craft_odf::text::encrypt(&odt_bytes, "secret-pass").expect("encrypt odt");

    let missing_pw = app
      .clone()
      .oneshot(post_office("locked.odt", &locked_odt, None))
      .await
      .unwrap();
    assert_eq!(missing_pw.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let missing_json: serde_json::Value =
      serde_json::from_slice(&missing_pw.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(missing_json["code"], "password_required");

    let wrong_pw = app
      .clone()
      .oneshot(post_office("locked.odt", &locked_odt, Some("nope")))
      .await
      .unwrap();
    assert_eq!(wrong_pw.status(), StatusCode::UNPROCESSABLE_ENTITY);
    let wrong_json: serde_json::Value =
      serde_json::from_slice(&wrong_pw.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(wrong_json["code"], "invalid_password");

    let unlocked = app
      .clone()
      .oneshot(post_office("locked.odt", &locked_odt, Some("secret-pass")))
      .await
      .unwrap();
    assert_eq!(unlocked.status(), StatusCode::CREATED);

    for key in state.blob().list_all_workspace_blob_keys(workspace).await.unwrap() {
      let _ = state.blob().hard_delete_blob(workspace, &key).await;
    }
    helpers::cleanup_users(&pool, &[owner]).await;
  });
}

#[test]
fn office_preview_allows_readonly_blobs_read_mutates_nothing_and_rejects_outsiders() {
  helpers::block_on_large_stack("office-preview-acl-zero-mutation", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|_| {}).await;
    let (owner, _owner_session) = helpers::seed_user(&pool, &auth_store, "office_preview_owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth_store, "office_preview_reader").await;
    let (outsider, outsider_session) = helpers::seed_user(&pool, &auth_store, "office_preview_outsider").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    add_workspace_role(&pool, workspace, reader, "Reader").await;

    let mut shared = craft_wordmodel::Document::new();
    shared.core.title = "Read-Only Preview Spec".into();
    shared.body = vec![
      craft_wordmodel::Block::Para(craft_wordmodel::Paragraph::with_text(
        "Read-only preview body paragraph",
        craft_wordmodel::CharProps::default(),
      ))
      .into(),
    ];
    let odt_bytes = craft_odf::text::export(&shared).expect("export odt");
    let blob_key = "attachments/readonly-preview.odt";
    state
      .blob()
      .upload_single_part_blob(
        workspace,
        blob_key,
        bytes::Bytes::from(odt_bytes),
        "application/vnd.oasis.opendocument.text",
        None,
        None,
      )
      .await
      .expect("seed odt blob");

    let blobs_before = state.blob().list_all_workspace_blob_keys(workspace).await.unwrap();
    let docs_before: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace)
      .fetch_one(&pool)
      .await
      .unwrap();

    // Outsider receives 403.
    let outsider_res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/office-preview"))
          .header("cookie", format!("affine_session={outsider_session}"))
          .header("content-type", "application/json")
          .body(Body::from(
            serde_json::json!({ "blobKey": blob_key, "filename": "readonly-preview.odt" }).to_string(),
          ))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(outsider_res.status(), StatusCode::FORBIDDEN);

    // Read-only viewer succeeds with 200 OK and zero mutations.
    let reader_res = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/office-preview"))
          .header("cookie", format!("affine_session={reader_session}"))
          .header("content-type", "application/json")
          .body(Body::from(
            serde_json::json!({ "blobKey": blob_key, "filename": "readonly-preview.odt" }).to_string(),
          ))
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(reader_res.status(), StatusCode::OK);
    let preview_json: serde_json::Value =
      serde_json::from_slice(&reader_res.into_body().collect().await.unwrap().to_bytes()).unwrap();
    assert_eq!(preview_json["format"], "odt");
    assert_eq!(preview_json["truncated"], false);
    assert_eq!(preview_json["bestEffort"], true);
    assert!(
      serde_json::to_string(&preview_json["blocks"])
        .unwrap()
        .contains("Read-only preview body paragraph")
    );

    let blobs_after = state.blob().list_all_workspace_blob_keys(workspace).await.unwrap();
    let docs_after: i64 = sqlx::query_scalar("SELECT COUNT(*) FROM docs WHERE workspace_id = $1")
      .bind(workspace)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(blobs_before, blobs_after, "preview must not create or alter blobs");
    assert_eq!(docs_before, docs_after, "preview must not create docs");

    for key in blobs_after {
      let _ = state.blob().hard_delete_blob(workspace, &key).await;
    }
    helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
  });
}

#[test]
fn office_export_odt_returns_strict_odt_for_reader_and_rejects_outsiders() {
  helpers::block_on_large_stack("office-export-odt-acl", || async {
    let (app, pool, auth_store, state) = helpers::setup_app_with_config_override_and_state(|_| {}).await;
    let (owner, _owner_session) = helpers::seed_user(&pool, &auth_store, "office_odt_owner").await;
    let (reader, reader_session) = helpers::seed_user(&pool, &auth_store, "office_odt_reader").await;
    let (outsider, outsider_session) = helpers::seed_user(&pool, &auth_store, "office_odt_outsider").await;
    let workspace = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, workspace, owner).await;
    add_workspace_role(&pool, workspace, reader, "Reader").await;

    let mut builder = yjs::YjsDocumentBuilder::new("Quarterly ODT Report");
    builder.push_heading(1, &[yjs::YjsTextSegment::plain("Executive Summary")]);
    builder.push_paragraph(&[yjs::YjsTextSegment::plain("Exported as OpenDocument Text.")]);
    let snapshot = builder.encode();
    let (doc, _) = state
      .doc()
      .create_page_from_snapshot_with_sync_updates(workspace, owner, Some("Quarterly ODT Report".into()), snapshot)
      .await
      .expect("seed page doc");
    let doc_key = doc.external_id;

    // Outsider receives 403 Forbidden.
    let denied = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/{doc_key}/export/odt"))
          .header("cookie", format!("affine_session={outsider_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(denied.status(), StatusCode::FORBIDDEN);

    // Read-only workspace member receives 200 OK with strict ODT ZIP & headers.
    let response = app
      .clone()
      .oneshot(
        Request::builder()
          .method("POST")
          .uri(format!("/api/workspaces/{workspace}/docs/{doc_key}/export/odt"))
          .header("cookie", format!("affine_session={reader_session}"))
          .body(Body::empty())
          .unwrap(),
      )
      .await
      .unwrap();
    assert_eq!(response.status(), StatusCode::OK);
    assert_eq!(
      response.headers()[axum::http::header::CONTENT_TYPE],
      "application/vnd.oasis.opendocument.text"
    );
    let disposition = response.headers()[axum::http::header::CONTENT_DISPOSITION]
      .to_str()
      .unwrap();
    assert!(disposition.contains(".odt"), "disposition={disposition}");
    assert!(
      response.headers().contains_key("x-myoxus-conversion-warnings"),
      "ODT export must return conversion warnings header"
    );
    let bytes = response.into_body().collect().await.unwrap().to_bytes();
    assert!(
      bytes.starts_with(b"PK\x03\x04"),
      "ODT payload must start with ZIP signature"
    );
    let mut pkg = craft_odf::Package::open(&bytes, &craft_odf::Limits::default()).expect("open returned ODT package");
    pkg
      .manifest_strict()
      .expect("returned ODT must have strict ODF 1.3 manifest");
    let imported = craft_odf::text::import(&bytes).expect("re-read exported ODT");
    let all_text: String = imported
      .body
      .iter()
      .filter_map(|b| b.as_para().map(|p| p.final_text()))
      .collect();
    assert!(all_text.contains("Executive Summary"));
    assert!(all_text.contains("Exported as OpenDocument Text."));

    helpers::cleanup_users(&pool, &[owner, reader, outsider]).await;
  });
}

#[test]
fn xlsx_import_retries_create_one_document_and_recheck_permissions() {
  helpers::block_on_large_stack("xlsx-import-retry", || async {
    use myoxus_application::xlsx::{XLSX_MIME, blank_workbook};
    let (app, pool, auth, state) = helpers::setup_app_with_state().await;
    let (owner, _) = helpers::seed_user(&pool, &auth, "xlsx-owner").await;
    let (writer, session) = helpers::seed_user(&pool, &auth, "xlsx-writer").await;
    let ws = helpers::create_workspace(&pool, owner).await;
    helpers::create_workspace_root_doc(&pool, ws, owner).await;
    add_workspace_role(&pool, ws, writer, "Collaborator").await;
    let original = blank_workbook().unwrap();
    let operation = Uuid::new_v4();
    let import = |content: &[u8]| {
      let mut body=format!("--book\r\nContent-Disposition: form-data; name=\"operationId\"\r\n\r\n{operation}\r\n--book\r\nContent-Disposition: form-data; name=\"file\"; filename=\"Plan.xlsx\"\r\nContent-Type: {XLSX_MIME}\r\n\r\n").into_bytes();
      body.extend_from_slice(content);
      body.extend_from_slice(b"\r\n--book--\r\n");
      app.clone().oneshot(
        Request::post(format!("/api/workspaces/{ws}/docs/import/xlsx"))
          .header("cookie", format!("affine_session={session}"))
          .header("content-type", "multipart/form-data; boundary=book")
          .body(Body::from(body))
          .unwrap(),
      )
    };
    let (a, b) = tokio::join!(import(&original), import(&original));
    let mut ids = Vec::new();
    let mut statuses = Vec::new();
    for response in [a.unwrap(), b.unwrap(), import(&original).await.unwrap()] {
      statuses.push(response.status().as_u16());
      let body: serde_json::Value =
        serde_json::from_slice(&response.into_body().collect().await.unwrap().to_bytes()).unwrap();
      assert_eq!(body["title"], "Plan", "{body}");
      ids.push(Uuid::parse_str(body["id"].as_str().unwrap()).unwrap());
    }
    statuses.sort();
    assert_eq!(statuses, [200, 200, 201]);
    let doc = ids[0];
    assert_eq!(ids, [doc; 3]);
    let count: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM document_workbooks w JOIN docs d ON w.doc_id=d.id WHERE d.workspace_id=$1",
    )
    .bind(ws)
    .fetch_one(&pool)
    .await
    .unwrap();
    assert_eq!(count, 1);
    assert_eq!(import(b"changed").await.unwrap().status(), StatusCode::CONFLICT);
    let history = state.doc().capture_history_snapshot(doc).await.unwrap();
    let download = |selection: serde_json::Value| {
      app.clone().oneshot(
        Request::post(format!("/api/workspaces/{ws}/docs/{doc}/export/xlsx"))
          .header("cookie", format!("affine_session={session}"))
          .header("content-type", "application/json")
          .body(Body::from(selection.to_string()))
          .unwrap(),
      )
    };
    let capture = json!({"selection":"history","historyId":history.to_string()});
    let selected = download(capture.clone()).await.unwrap();
    assert_eq!(selected.status(), StatusCode::OK);
    assert_eq!(selected.headers()["content-type"], XLSX_MIME);
    assert_eq!(selected.headers()["cache-control"], "no-store");
    assert_eq!(selected.into_body().collect().await.unwrap().to_bytes(), original);
    assert_eq!(
      download(json!({"expectedHead":Uuid::new_v4()})).await.unwrap().status(),
      StatusCode::CONFLICT
    );
    sqlx::query("UPDATE workspace_memberships SET role='Reader' WHERE workspace_id=$1 AND user_id=$2")
      .bind(ws)
      .bind(writer)
      .execute(&pool)
      .await
      .unwrap();
    assert_eq!(import(&original).await.unwrap().status(), StatusCode::FORBIDDEN);
    sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id=$1 AND user_id=$2")
      .bind(ws)
      .bind(writer)
      .execute(&pool)
      .await
      .unwrap();
    for selection in [capture, json!({"selection":"original"})] {
      assert_eq!(download(selection).await.unwrap().status(), StatusCode::FORBIDDEN);
    }
    helpers::cleanup_users(&pool, &[writer, owner]).await;
  });
}
