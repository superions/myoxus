//! Integration tests for document history snapshots (create, list, restore).
use futures_util::FutureExt;
use myoxus_application::auth::AuthStore;
use myoxus_application::doc::DocService;
use myoxus_application::workspace::WorkspaceStore;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use sqlx::PgPool;
use std::sync::Arc;
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Doc, GetString, Map, ReadTxn, Text, Transact, Update};

async fn setup_db() -> PgPool {
  let database_url =
    std::env::var("TEST_DATABASE_URL").expect("doc history tests require the isolated TEST_DATABASE_URL");
  let pool = PgPool::connect(&database_url)
    .await
    .expect("Failed to connect to database");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("Failed to run migrations");
  pool
}

fn create_text_update(doc: &Doc, content: &str) -> Vec<u8> {
  let text = doc.get_or_insert_text("content");
  let mut tx = doc.transact_mut();
  text.insert(&mut tx, 0, content);
  tx.encode_update_v1()
}

fn read_text(bytes: &[u8]) -> String {
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(bytes).unwrap())
    .unwrap();
  doc.get_or_insert_text("content").get_string(&doc.transact())
}

#[tokio::test]
async fn test_doc_history_and_rollback() {
  let pool = setup_db().await;
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    std::sync::Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  ));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let doc_service = DocService::new(doc_store.clone());

  let user = auth_store
    .fulfill_user(
      &format!("history-{}@example.com", Uuid::new_v4()),
      Some("History Tester"),
      None,
    )
    .await
    .unwrap();
  let ws = workspace_store
    .create_workspace(user.id, myoxus_application::workspace::WorkspaceName::default_name())
    .await
    .unwrap();
  let doc_id = Uuid::new_v4();
  sqlx::query("INSERT INTO docs (id, workspace_id, title) VALUES ($1, $2, 'History Doc')")
    .bind(doc_id)
    .bind(ws.id)
    .execute(&pool)
    .await
    .unwrap();

  let result = std::panic::AssertUnwindSafe(async {
    // 1. Version 1: "V1"
    let ydoc1 = Doc::new();
    let up1 = create_text_update(&ydoc1, "V1");
    doc_service
      .push_update(ws.id, doc_id, up1, 1, myoxus_application::doc::DocSpaceKind::Workspace)
      .await
      .unwrap();
    let (dirty_revision, first_pending_at): (i64, chrono::DateTime<chrono::Utc>) = sqlx::query_as(
      "SELECT dirty_revision, first_pending_at FROM document_edit_capture_state WHERE workspace_id=$1 AND doc_id=$2",
    )
    .bind(ws.id)
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("accepted content write records automatic-capture intent");
    assert_eq!(dirty_revision, 1);
    assert!(
      first_pending_at <= chrono::Utc::now(),
      "the accepted write, not a later polling pass, owns the interval anchor"
    );
    let h1_id = doc_service.capture_history_snapshot(doc_id).await.unwrap();
    let acknowledged: (i64, Option<chrono::DateTime<chrono::Utc>>) = sqlx::query_as(
      "SELECT last_captured_revision, due_at FROM document_edit_capture_state WHERE workspace_id=$1 AND doc_id=$2",
    )
    .bind(ws.id)
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("current manual capture acknowledges pending automatic work");
    assert_eq!(acknowledged, (1, None));

    // 2. Version 2: "V2" (V1 + V2)
    let up2 = create_text_update(&ydoc1, "V2");
    doc_service
      .push_update(ws.id, doc_id, up2, 2, myoxus_application::doc::DocSpaceKind::Workspace)
      .await
      .unwrap();
    let _h2_id = doc_service.capture_history_snapshot(doc_id).await.unwrap();

    // 3. Current state is "V2V1"
    let current_binary = doc_service.load_full_doc(ws.id, doc_id).await.unwrap();
    let temp_doc = Doc::new();
    {
      let mut tx = temp_doc.transact_mut();
      tx.apply_update(Update::decode_v1(&current_binary).unwrap())
        .expect("apply yjs update");
    }
    assert!(
      temp_doc
        .get_or_insert_text("content")
        .get_string(&temp_doc.transact())
        .contains("V1")
    );
    assert!(
      temp_doc
        .get_or_insert_text("content")
        .get_string(&temp_doc.transact())
        .contains("V2")
    );

    // 4. List History
    let history = doc_service.list_history(ws.id, doc_id, 0, 10).await.unwrap();
    assert!(history.len() >= 2);

    // 5. Rollback to V1
    doc_service.rollback_to_history(doc_id, h1_id).await.unwrap();

    assert_eq!(
      read_text(&doc_service.load_full_doc(ws.id, doc_id).await.unwrap()),
      "V1"
    );
    let recovery = doc_service
      .list_history(ws.id, doc_id, 0, 10)
      .await
      .unwrap()
      .into_iter()
      .find(|entry| entry.id != h1_id && entry.id != _h2_id)
      .expect("restore retains the previous content as an unnamed snapshot");
    assert_eq!(
      read_text(&doc_service.history_entry(recovery.id).await.unwrap().unwrap().snapshot),
      "V2V1"
    );
    let restored_revision = doc_service.history.revision(ws.id, doc_id).await.unwrap();
    let request = |expected_sequence| myoxus_application::doc::history::HistoryRestoreRequest {
      workspace_id: ws.id,
      doc_id,
      history_id: recovery.id,
      expected_sequence,
      actor: myoxus_domain::audit::AuditActor::system(),
      named: None,
    };
    assert!(
      doc_service
        .history
        .restore(request(Some(restored_revision - 1)))
        .await
        .is_err()
    );
    assert_eq!(
      doc_service.history.revision(ws.id, doc_id).await.unwrap(),
      restored_revision
    );
    assert_eq!(doc_service.list_history(ws.id, doc_id, 0, 10).await.unwrap().len(), 3);
    assert_eq!(
      read_text(&doc_service.load_full_doc(ws.id, doc_id).await.unwrap()),
      "V1"
    );

    doc_service
      .history
      .restore(request(Some(restored_revision)))
      .await
      .unwrap();
    assert_eq!(
      read_text(&doc_service.load_full_doc(ws.id, doc_id).await.unwrap()),
      "V2V1"
    );
    // A lost success response must not permit a second commit with the old revision.
    assert!(
      doc_service
        .history
        .restore(request(Some(restored_revision)))
        .await
        .is_err()
    );
    assert_eq!(doc_service.list_history(ws.id, doc_id, 0, 10).await.unwrap().len(), 4);
    assert_eq!(
      doc_service.history.revision(ws.id, doc_id).await.unwrap(),
      restored_revision + 1
    );
    let updates: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id=$1")
      .bind(doc_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert_eq!(updates, 4, "restore appends deltas; it never resets existing updates");

    // Structurally valid Yjs can still contain an impossible calendar answer.
    // Restoring it must fail before recovery, live content or notification writes.
    let invalid_doc = Doc::new();
    let blocks = invalid_doc.get_or_insert_map("blocks");
    let invalid_snapshot = {
      let mut tx = invalid_doc.transact_mut();
      let page = blocks.insert(&mut tx, "page", yrs::MapPrelim::default());
      page.insert(&mut tx, "sys:id", "page");
      page.insert(&mut tx, "sys:flavour", "myoxus:page");
      page.insert(&mut tx, "sys:children", yrs::ArrayPrelim::from(["p"]));
      page.insert(&mut tx, "prop:title", yrs::TextPrelim::new("Field draft"));
      let paragraph = blocks.insert(&mut tx, "p", yrs::MapPrelim::default());
      paragraph.insert(&mut tx, "sys:id", "p");
      paragraph.insert(&mut tx, "sys:flavour", "myoxus:paragraph");
      paragraph.insert(&mut tx, "sys:children", yrs::ArrayPrelim::default());
      let text = paragraph.insert(&mut tx, "prop:text", yrs::TextPrelim::default());
      text.insert_with_attributes(
        &mut tx,
        0,
        " ",
        yrs::types::Attrs::from([(
          "documentField".into(),
          yrs::Any::from_json(
            &serde_json::json!({
              "type": "input", "id": "date", "definition": {
                "kind": "date", "label": "Date", "required": false
              }, "value": "2026-02-30"
            })
            .to_string(),
          )
          .unwrap(),
        )]),
      );
      tx.encode_state_as_update_v1(&Default::default())
    };
    let invalid_history = sqlx::query_scalar::<_, i64>(
      "INSERT INTO doc_histories (doc_id, workspace_id, snapshot) VALUES ($1,$2,$3) RETURNING id",
    )
    .bind(doc_id)
    .bind(ws.id)
    .bind(invalid_snapshot)
    .fetch_one(&pool)
    .await
    .unwrap();
    let counts = || async {
      sqlx::query_as::<_, (i64, i64, i64, i64)>(
        "SELECT (SELECT count(*) FROM doc_updates WHERE doc_id=$1),
              (SELECT count(*) FROM doc_histories WHERE doc_id=$1),
              (SELECT count(*) FROM outbox_events WHERE aggregate_id=$2),
              (SELECT count(*) FROM document_change_batches WHERE doc_id=$1)",
      )
      .bind(doc_id)
      .bind(doc_id.to_string())
      .fetch_one(&pool)
      .await
      .unwrap()
    };
    let before = counts().await;
    let mut invalid_request = request(Some(restored_revision + 1));
    invalid_request.history_id = invalid_history;
    assert!(matches!(
      doc_service.history.restore(invalid_request).await,
        Err(myoxus_application::doc::history::HistoryCaptureError::Document(
          myoxus_application::auth::AuthError::InvalidInput(code)
        )) if code == "MIX_DOCUMENT_FIELD_INVALID"
    ));
    assert_eq!(
      counts().await,
      before,
      "rejected fields cannot leave durable side effects"
    );
    assert_eq!(
      doc_service.history.revision(ws.id, doc_id).await.unwrap(),
      restored_revision + 1
    );
    assert_eq!(
      read_text(&doc_service.load_full_doc(ws.id, doc_id).await.unwrap()),
      "V2V1"
    );
  })
  .catch_unwind()
  .await;
  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id=$1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id=$1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws.id)
    .execute(&pool)
    .await
    .unwrap();
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user.id)
    .execute(&pool)
    .await
    .unwrap();
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}

fn build_word_doc_yjs(text: &str, img_blob_key: Option<&str>, svg_blob_key: Option<&str>) -> (Vec<u8>, Vec<u8>) {
  use yrs::updates::encoder::Encode;
  use yrs::{Any, MapPrelim, OffsetKind, Options, TextPrelim};

  let doc = Doc::with_options(Options {
    offset_kind: OffsetKind::Utf16,
    ..Default::default()
  });
  let (update, sv) = {
    let root = doc.get_or_insert_map(yjs::word_doc_guard::WORD_DOC_ROOT_KEY);
    let mut tx = doc.transact_mut();
    root.insert(&mut tx, "schemaVersion", Any::from(1));
    let meta = root.insert(&mut tx, "meta", MapPrelim::default());
    if let Some(svg_key) = svg_blob_key {
      let svgs = meta.insert(&mut tx, "svgImages", MapPrelim::default());
      svgs.insert(&mut tx, "svg1", svg_key);
    }
    root.insert(&mut tx, "revisions", MapPrelim::default());
    let objects = root.insert(&mut tx, "objects", MapPrelim::default());
    if let Some(img_key) = img_blob_key {
      let obj = objects.insert(&mut tx, "obj1", MapPrelim::default());
      obj.insert(&mut tx, "type", "image");
      obj.insert(&mut tx, "blobKey", img_key);
    }
    let stories = root.insert(&mut tx, "stories", MapPrelim::default());
    let body = stories.insert(&mut tx, "body", MapPrelim::default());
    body.insert(&mut tx, "kind", "body");
    let blocks = body.insert(&mut tx, "blocks", MapPrelim::default());
    let p1 = blocks.insert(&mut tx, "p1", MapPrelim::default());
    p1.insert(&mut tx, "order", "a0");
    p1.insert(&mut tx, "kind", "para");
    p1.insert(&mut tx, "text", TextPrelim::new(text));
    (tx.encode_update_v1(), tx.state_vector().encode_v1())
  };
  yjs::word_doc_guard::validate_word_doc_bytes(&update).expect("valid minimal word doc yjs");
  (update, sv)
}

#[tokio::test]
async fn word_doc_history_capture_restore_pins_skip_unchanged_and_drain() {
  use myoxus_application::{
    auth::AuthError,
    doc::history::{HistoryCaptureError, HistoryRestoreRequest},
    document_version::{DocumentVersionCreateRequest, DocumentVersionCreateService},
    maintenance::RetentionRepository,
    text_doc::{SeededTextDocYjs, TextDocSeed},
    workspace::WorkspaceService,
  };
  use myoxus_domain::{
    audit::AuditActor,
    text_doc::{TextDocPackageFlavor, TextDocProtectedFlags},
  };
  use myoxus_infrastructure::{document_version::PgDocumentVersionRepository, maintenance::SqlxRetentionRepository};
  use sha2::{Digest, Sha256};
  use yrs::updates::encoder::Encode;

  let pool = setup_db().await;
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  ));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let doc_service = DocService::new(doc_store.clone());

  let user = auth_store
    .fulfill_user(
      &format!("word-history-{}@example.com", Uuid::new_v4()),
      Some("Word History Tester"),
      None,
    )
    .await
    .expect("create user");
  let outsider = auth_store
    .fulfill_user(
      &format!("word-history-outsider-{}@example.com", Uuid::new_v4()),
      Some("Word History Outsider"),
      None,
    )
    .await
    .expect("create outsider");
  let ws = workspace_store
    .create_workspace(user.id, myoxus_application::workspace::WorkspaceName::default_name())
    .await
    .expect("create workspace");
  WorkspaceService::new(workspace_store)
    .seed_root_doc(ws.id, user.id, yjs::create_initial_workspace_doc("Word History WS"))
    .await
    .expect("seed workspace root");

  let doc_id = Uuid::new_v4();
  let pkg1_id = Uuid::new_v4();
  let pkg1_key = format!("text-doc-packages/{}", Uuid::new_v4());
  let pkg1_bytes = 1024u64;
  let img_key = format!("word-img-{}.png", Uuid::new_v4().simple());
  let svg_key = format!("word-svg-{}.svg", Uuid::new_v4().simple());
  let (yjs_v1, sv_v1) = build_word_doc_yjs("Word V1", Some(&img_key), Some(&svg_key));

  let result = std::panic::AssertUnwindSafe(async {
    doc_service
      .page_lifecycle
      .create_text_doc(
        ws.id,
        doc_id,
        user.id,
        "Word History Doc",
        None,
        TextDocSeed {
          package_id: pkg1_id,
          object_key: pkg1_key.clone(),
          package_sha256: Sha256::digest(b"pkg1").into(),
          package_bytes: pkg1_bytes,
          source_format: "docx".into(),
          package_flavor: TextDocPackageFlavor::Docx,
          protected_flags: TextDocProtectedFlags::default(),
          seeded_yjs: SeededTextDocYjs {
            initial_yjs_update: yjs_v1.clone(),
            state_vector: sv_v1,
            story_count: 1,
            block_count: 1,
            object_count: 1,
            revision_count: 0,
            opaque_refs: Default::default(),
            ole_refs: Default::default(),
            referenced_media_keys: Default::default(),
          },
          folder_id: None,
        },
      )
      .await
      .expect("create_word_doc");

    // 1. Manual capture pins text_doc_package_id, text_doc_is_original = true, and doc_history_blob_pins.
    let h1 = doc_service.capture_history_snapshot(doc_id).await.expect("capture h1");
    let (h1_pkg, h1_orig): (Option<Uuid>, bool) = sqlx::query_as(
      "SELECT text_doc_package_id, text_doc_is_original FROM doc_histories WHERE id = $1",
    )
    .bind(h1)
    .fetch_one(&pool)
    .await
    .expect("read h1 metadata");
    assert_eq!(h1_pkg, Some(pkg1_id));
    assert!(h1_orig);

    let mut h1_pins: Vec<String> = sqlx::query_scalar(
      "SELECT blob_key FROM doc_history_blob_pins WHERE history_id = $1 AND blob_workspace_id = $2",
    )
    .bind(h1)
    .bind(ws.id)
    .fetch_all(&pool)
    .await
    .expect("read h1 blob pins");
    h1_pins.sort();
    let mut expected_pins = vec![img_key.clone(), svg_key.clone()];
    expected_pins.sort();
    assert_eq!(h1_pins, expected_pins, "objects[*].blobKey and meta.svgImages[*] must both be pinned");

    // 2. skip_unchanged via DocumentVersionCreateService compares word_doc_history_content_hash.
    let create_svc = DocumentVersionCreateService::new(
      Arc::new(doc_service.clone()),
      Arc::new(PgDocumentVersionRepository::new(pool.clone())),
    );
    let ver1 = create_svc
      .capture(
        DocumentVersionCreateRequest::manual(doc_id, ws.id, user.id, Some("v1-label".into()), None),
        true,
      )
      .await
      .expect("create ver1")
      .expect("ver1 must be created");
    let skipped = create_svc
      .capture(
        DocumentVersionCreateRequest::manual(doc_id, ws.id, user.id, Some("v1-dup".into()), None),
        true,
      )
      .await
      .expect("skip_unchanged check");
    assert!(skipped.is_none(), "skip_unchanged must skip identical WordDoc state");

    // 3. Advance package + edited = true + Yjs V2 and capture ver2 (h2).
    let pkg2_id = Uuid::new_v4();
    let pkg2_key = format!("text-doc-packages/{}", Uuid::new_v4());
    let pkg2_bytes = 2048u64;
    sqlx::query(
      "INSERT INTO document_text_doc_packages (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
       VALUES ($1, $2, $3, $4, $5, 'docx', 'docx', now())",
    )
    .bind(doc_id)
    .bind(pkg2_id)
    .bind(&pkg2_key)
    .bind(Sha256::digest(b"pkg2").as_slice())
    .bind(pkg2_bytes as i64)
    .execute(&pool)
    .await
    .expect("insert pkg2");
    let mut lock_tx = pool.begin().await.expect("begin lock tx");
    sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id = $1 FOR UPDATE")
      .bind(ws.id)
      .fetch_one(&mut *lock_tx)
      .await
      .expect("lock workspace_storage_stats");
    sqlx::query("UPDATE document_text_docs SET head_package_id = $2, edited = true WHERE doc_id = $1")
      .bind(doc_id)
      .bind(pkg2_id)
      .execute(&mut *lock_tx)
      .await
      .expect("update head_package_id to pkg2");
    sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + $2 WHERE workspace_id = $1")
      .bind(ws.id)
      .bind(pkg2_bytes as i64)
      .execute(&mut *lock_tx)
      .await
      .expect("account pkg2 bytes");
    lock_tx.commit().await.expect("commit pkg2 head update");

    let delta_v2 = {
      let ydoc = Doc::with_options(yrs::Options {
        offset_kind: yrs::OffsetKind::Utf16,
        ..Default::default()
      });
      let mut tx = ydoc.transact_mut();
      tx.apply_update(Update::decode_v1(&yjs_v1).expect("decode v1"))
        .expect("apply v1");
      let sv_before = tx.state_vector();
      let root = tx.get_map(yjs::word_doc_guard::WORD_DOC_ROOT_KEY).expect("root");
      let yrs::Out::YMap(stories) = root.get(&tx, "stories").expect("stories") else {
        panic!("missing stories");
      };
      let yrs::Out::YMap(body) = stories.get(&tx, "body").expect("body") else {
        panic!("missing body");
      };
      let yrs::Out::YMap(blocks) = body.get(&tx, "blocks").expect("blocks") else {
        panic!("missing blocks");
      };
      let yrs::Out::YMap(p1) = blocks.get(&tx, "p1").expect("p1") else {
        panic!("missing p1");
      };
      let yrs::Out::YText(text) = p1.get(&tx, "text").expect("text") else {
        panic!("missing text");
      };
      let len = text.len(&tx);
      text.insert(&mut tx, len, " V2");
      tx.encode_state_as_update_v1(&sv_before)
    };
    doc_service
      .push_update(ws.id, doc_id, delta_v2, 2, myoxus_application::doc::DocSpaceKind::Workspace)
      .await
      .expect("push v2 delta");

    let ver2 = create_svc
      .capture(
        DocumentVersionCreateRequest::manual(doc_id, ws.id, user.id, Some("v2-label".into()), None),
        true,
      )
      .await
      .expect("create ver2")
      .expect("ver2 must be created when state changed");
    let h2 = ver2.doc_history_id;
    let (h2_pkg, h2_orig): (Option<Uuid>, bool) = sqlx::query_as(
      "SELECT text_doc_package_id, text_doc_is_original FROM doc_histories WHERE id = $1",
    )
    .bind(h2)
    .fetch_one(&pool)
    .await
    .expect("read h2 metadata");
    assert_eq!(h2_pkg, Some(pkg2_id));
    assert!(!h2_orig);

    // 4. restore_word_doc_in_tx enforces DocAction::Restore BEFORE protected_flags (no ACL oracle),
    //    and rejects authorized restore of protected documents with WORD_DOC_PROTECTED_READ_ONLY.
    sqlx::query("UPDATE document_text_docs SET protected_flags = '{\"signed\": true}'::jsonb WHERE doc_id = $1")
      .bind(doc_id)
      .execute(&pool)
      .await
      .expect("mark word doc signed");
    let unauth_err = doc_service
      .history
      .restore(HistoryRestoreRequest {
        workspace_id: ws.id,
        doc_id,
        history_id: h1,
        expected_sequence: None,
        actor: AuditActor::user(outsider.id, None),
        named: None,
      })
      .await
      .err()
      .expect("unauthorized user must be denied before checking protected_flags");
    assert!(
      matches!(unauth_err, HistoryCaptureError::Document(AuthError::ActionForbidden)),
      "expected ActionForbidden before protection check, got: {unauth_err:?}"
    );
    let protected_err = doc_service
      .history
      .restore(HistoryRestoreRequest {
        workspace_id: ws.id,
        doc_id,
        history_id: h1,
        expected_sequence: None,
        actor: AuditActor::user(user.id, None),
        named: None,
      })
      .await
      .err()
      .expect("protected word doc must reject restore");
    assert!(
      matches!(
        protected_err,
        HistoryCaptureError::Document(AuthError::InvalidInput(ref code)) if code == "WORD_DOC_PROTECTED_READ_ONLY"
      ),
      "unexpected protected restore error: {protected_err:?}"
    );
    sqlx::query("UPDATE document_text_docs SET protected_flags = '{}'::jsonb WHERE doc_id = $1")
      .bind(doc_id)
      .execute(&pool)
      .await
      .expect("clear protected flags");

    // 5. Restoring h1 (text_doc_is_original = true) retries through a real REPEATABLE READ SQLSTATE 40001
    //    conflict on workspace_storage_stats, sets head_package_id = pkg1_id and edited = false,
    //    and records a recovery snapshot pinning pkg2_id.
    let mut conflict_tx = pool.begin().await.expect("begin blocker tx");
    let blocker_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
      .fetch_one(&mut *conflict_tx)
      .await
      .expect("read blocker backend pid");
    sqlx::query("SELECT workspace_id FROM workspace_storage_stats WHERE workspace_id = $1 FOR UPDATE")
      .bind(ws.id)
      .fetch_one(&mut *conflict_tx)
      .await
      .expect("lock workspace_storage_stats in blocker tx");
    let restore_service = doc_service.clone();
    let restore_ws = ws.id;
    let restore_actor = user.id;
    let restore_handle = tokio::spawn(async move {
      restore_service
        .history
        .restore(HistoryRestoreRequest {
          workspace_id: restore_ws,
          doc_id,
          history_id: h1,
          expected_sequence: None,
          actor: AuditActor::user(restore_actor, None),
          named: None,
        })
        .await
    });
    let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(5);
    loop {
      let waiting: bool = sqlx::query_scalar(
        "SELECT EXISTS(
           SELECT 1 FROM pg_stat_activity
           WHERE datname = current_database()
             AND $1 = ANY(pg_blocking_pids(pid))
         )",
      )
      .bind(blocker_pid)
      .fetch_one(&pool)
      .await
      .expect("poll pg_blocking_pids for storage wait");
      if waiting {
        break;
      }
      assert!(
        tokio::time::Instant::now() < deadline,
        "timed out waiting for restore_history to block on workspace_storage_stats"
      );
      tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size WHERE workspace_id = $1")
      .bind(ws.id)
      .execute(&mut *conflict_tx)
      .await
      .expect("update workspace_storage_stats to trigger 40001");
    conflict_tx.commit().await.expect("commit blocker tx");
    let restore1 = restore_handle
      .await
      .expect("join restore task")
      .expect("restore h1 after 40001 retry");
    let (head_r1, edited_r1): (Uuid, bool) = sqlx::query_as(
      "SELECT head_package_id, edited FROM document_text_docs WHERE doc_id = $1",
    )
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read after restore h1");
    assert_eq!(head_r1, pkg1_id);
    assert!(!edited_r1, "restoring original history must set edited = false");
    let (rec_pkg, rec_orig): (Option<Uuid>, bool) = sqlx::query_as(
      "SELECT text_doc_package_id, text_doc_is_original FROM doc_histories WHERE id = $1",
    )
    .bind(restore1.recovery_history_id)
    .fetch_one(&pool)
    .await
    .expect("read recovery history");
    assert_eq!(rec_pkg, Some(pkg2_id));
    assert!(!rec_orig);
    let extracted_r1 = yjs::word_doc_guard::extract_word_doc_blocks(
      &doc_service.load_full_doc(ws.id, doc_id).await.expect("load after restore h1"),
    )
    .expect("extract after restore h1");
    assert_eq!(extracted_r1.body_plain_text, "Word V1");

    // Restoring h2 (text_doc_is_original = false) sets head_package_id = pkg2_id and edited = true.
    doc_service
      .history
      .restore(HistoryRestoreRequest {
        workspace_id: ws.id,
        doc_id,
        history_id: h2,
        expected_sequence: Some(restore1.sequence),
        actor: AuditActor::user(user.id, None),
        named: None,
      })
      .await
      .expect("restore h2");
    let (head_r2, edited_r2): (Uuid, bool) = sqlx::query_as(
      "SELECT head_package_id, edited FROM document_text_docs WHERE doc_id = $1",
    )
    .bind(doc_id)
    .fetch_one(&pool)
    .await
    .expect("read after restore h2");
    assert_eq!(head_r2, pkg2_id);
    assert!(edited_r2, "restoring edited history must set edited = true");

    // 6. delete_history_entry releases an unreferenced package and recomputes snapshot_size.
    let pkg3_id = Uuid::new_v4();
    let pkg3_bytes = 4096i64;
    sqlx::query(
      "INSERT INTO document_text_doc_packages (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
       VALUES ($1, $2, $3, $4, $5, 'docx', 'docx', now())",
    )
    .bind(doc_id)
    .bind(pkg3_id)
    .bind(format!("text-doc-packages/{}", Uuid::new_v4()))
    .bind(Sha256::digest(b"pkg3").as_slice())
    .bind(pkg3_bytes)
    .execute(&pool)
    .await
    .expect("insert pkg3");
    sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + $2 WHERE workspace_id = $1")
      .bind(ws.id)
      .bind(pkg3_bytes)
      .execute(&pool)
      .await
      .expect("add pkg3 bytes");
    let h3: i64 = sqlx::query_scalar(
      "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, origin, reference_workspace_id, text_doc_package_id, text_doc_is_original)
       VALUES ($1, $2, $3, 'manual', $2, $4, false) RETURNING id",
    )
    .bind(doc_id)
    .bind(ws.id)
    .bind(&yjs_v1)
    .bind(pkg3_id)
    .fetch_one(&pool)
    .await
    .expect("insert h3");
    sqlx::query(
      "INSERT INTO doc_history_blob_pins (doc_id, history_id, blob_workspace_id, blob_key)
       VALUES ($1, $2, $3, $4)",
    )
    .bind(doc_id)
    .bind(h3)
    .bind(ws.id)
    .bind(&img_key)
    .execute(&pool)
    .await
    .expect("insert h3 pin");

    let size_before_del: i64 =
      sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
        .bind(ws.id)
        .fetch_one(&pool)
        .await
        .expect("snapshot_size before delete_history_entry");
    assert!(doc_service.delete_history_entry(h3).await.expect("delete_history_entry(h3)"));
    let pkg3_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_text_doc_packages WHERE package_id = $1)")
        .bind(pkg3_id)
        .fetch_one(&pool)
        .await
        .expect("check pkg3 released");
    assert!(!pkg3_exists, "delete_history_entry must release unreferenced package");
    let h3_pins_left: i64 =
      sqlx::query_scalar("SELECT COUNT(*) FROM doc_history_blob_pins WHERE history_id = $1")
        .bind(h3)
        .fetch_one(&pool)
        .await
        .expect("check h3 pins");
    assert_eq!(h3_pins_left, 0);
    let size_after_del: i64 =
      sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
        .bind(ws.id)
        .fetch_one(&pool)
        .await
        .expect("snapshot_size after delete_history_entry");
    assert_eq!(size_after_del, size_before_del - pkg3_bytes);

    // 7. drain_document_histories releases aged unlabelled histories + packages + snapshot_size
    //    while preserving aged histories pinned by document_version.
    let pkg4_id = Uuid::new_v4();
    let pkg4_bytes = 512i64;
    sqlx::query(
      "INSERT INTO document_text_doc_packages (doc_id, package_id, object_key, package_sha256, package_bytes, source_format, package_flavor, created_at)
       VALUES ($1, $2, $3, $4, $5, 'docx', 'docx', now())",
    )
    .bind(doc_id)
    .bind(pkg4_id)
    .bind(format!("text-doc-packages/{}", Uuid::new_v4()))
    .bind(Sha256::digest(b"pkg4").as_slice())
    .bind(pkg4_bytes)
    .execute(&pool)
    .await
    .expect("insert pkg4");
    sqlx::query("UPDATE workspace_storage_stats SET snapshot_size = snapshot_size + $2 WHERE workspace_id = $1")
      .bind(ws.id)
      .bind(pkg4_bytes)
      .execute(&pool)
      .await
      .expect("add pkg4 bytes");
    let h4: i64 = sqlx::query_scalar(
      "INSERT INTO doc_histories (doc_id, workspace_id, snapshot, origin, reference_workspace_id, text_doc_package_id, text_doc_is_original, created_at)
       VALUES ($1, $2, $3, 'automatic', $2, $4, false, NOW() - INTERVAL '60 days') RETURNING id",
    )
    .bind(doc_id)
    .bind(ws.id)
    .bind(&yjs_v1)
    .bind(pkg4_id)
    .fetch_one(&pool)
    .await
    .expect("insert aged unlabelled h4");
    // Age ver1's history too and verify document_version protects it from drain.
    sqlx::query("UPDATE doc_histories SET created_at = NOW() - INTERVAL '60 days' WHERE id = $1")
      .bind(ver1.doc_history_id)
      .execute(&pool)
      .await
      .expect("age ver1 history");

    let size_before_drain: i64 =
      sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
        .bind(ws.id)
        .fetch_one(&pool)
        .await
        .expect("snapshot_size before drain");
    let drained = SqlxRetentionRepository::new(pool.clone())
      .clean_document_histories(30)
      .await
      .expect("drain_document_histories");
    assert!(drained >= 1);
    let h4_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM doc_histories WHERE id = $1)")
      .bind(h4)
      .fetch_one(&pool)
      .await
      .expect("check h4 deleted");
    assert!(!h4_exists, "aged unlabelled WordDoc history must be drained");
    let pkg4_exists: bool =
      sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM document_text_doc_packages WHERE package_id = $1)")
        .bind(pkg4_id)
        .fetch_one(&pool)
        .await
        .expect("check pkg4 released by drain");
    assert!(!pkg4_exists, "drain_document_histories must release unreferenced package");
    let ver1_hist_exists: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM doc_histories WHERE id = $1)")
      .bind(ver1.doc_history_id)
      .fetch_one(&pool)
      .await
      .expect("check ver1 history retained");
    assert!(ver1_hist_exists, "document_version must keep aged history pinned");
    let size_after_drain: i64 =
      sqlx::query_scalar("SELECT snapshot_size FROM workspace_storage_stats WHERE workspace_id = $1")
        .bind(ws.id)
        .fetch_one(&pool)
        .await
        .expect("snapshot_size after drain");
    assert_eq!(size_after_drain, size_before_drain - pkg4_bytes);
  })
  .catch_unwind()
  .await;

  sqlx::query("DELETE FROM document_version WHERE workspace_id = $1")
    .bind(ws.id)
    .execute(&pool)
    .await
    .expect("cleanup document_version");
  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup outbox_events");
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup admin_audit_log");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws.id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  sqlx::query("DELETE FROM users WHERE id = ANY($1)")
    .bind([user.id, outsider.id].as_slice())
    .execute(&pool)
    .await
    .expect("cleanup users");
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}

#[tokio::test]
async fn word_doc_pure_yjs_history_comparison_projects_paragraphs_and_tables() {
  use myoxus_application::{
    document_version::{
      DocumentVersionBlockDiffKind,
      diff::{DocumentComparisonBlockKind, DocumentComparisonNoticeKind, DocumentTextRunKind},
      diff_snapshots,
    },
    text_doc::{SeededTextDocYjs, TextDocSeed},
    workspace::WorkspaceService,
  };
  use myoxus_domain::text_doc::{TextDocPackageFlavor, TextDocProtectedFlags};
  use sha2::{Digest, Sha256};
  use yrs::updates::encoder::Encode;
  use yrs::{Any, MapPrelim, OffsetKind, Options, Out, TextPrelim};

  let pool = setup_db().await;
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(
    pool.clone(),
    Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  ));
  let doc_store = Arc::new(SqlxDocStore::new(pool.clone()));
  let doc_service = DocService::new(doc_store.clone());

  let user = auth_store
    .fulfill_user(
      &format!("word-diff-{}@example.com", Uuid::new_v4()),
      Some("Word Diff Tester"),
      None,
    )
    .await
    .expect("create user");
  let ws = workspace_store
    .create_workspace(user.id, myoxus_application::workspace::WorkspaceName::default_name())
    .await
    .expect("create workspace");
  WorkspaceService::new(workspace_store)
    .seed_root_doc(ws.id, user.id, yjs::create_initial_workspace_doc("Word Diff WS"))
    .await
    .expect("seed workspace root");

  let (initial_yjs, sv) = {
    let doc = Doc::with_options(Options {
      offset_kind: OffsetKind::Utf16,
      ..Default::default()
    });
    let root = doc.get_or_insert_map(yjs::word_doc_guard::WORD_DOC_ROOT_KEY);
    let mut tx = doc.transact_mut();
    root.insert(&mut tx, "schemaVersion", Any::from(1));
    root.insert(&mut tx, "meta", MapPrelim::default());
    root.insert(&mut tx, "revisions", MapPrelim::default());
    root.insert(&mut tx, "objects", MapPrelim::default());
    let stories = root.insert(&mut tx, "stories", MapPrelim::default());

    let cell_story = stories.insert(&mut tx, "cell:c1", MapPrelim::default());
    cell_story.insert(&mut tx, "kind", "cell");
    let cell_blocks = cell_story.insert(&mut tx, "blocks", MapPrelim::default());
    let cp1 = cell_blocks.insert(&mut tx, "cp1", MapPrelim::default());
    cp1.insert(&mut tx, "order", "a0");
    cp1.insert(&mut tx, "kind", "para");
    cp1.insert(&mut tx, "text", TextPrelim::new("Cell A1"));

    let body = stories.insert(&mut tx, "body", MapPrelim::default());
    body.insert(&mut tx, "kind", "body");
    let blocks = body.insert(&mut tx, "blocks", MapPrelim::default());

    let p1 = blocks.insert(&mut tx, "p1", MapPrelim::default());
    p1.insert(&mut tx, "order", "a0");
    p1.insert(&mut tx, "kind", "para");
    p1.insert(&mut tx, "text", TextPrelim::new("Original Clause"));

    let tbl = blocks.insert(&mut tx, "tbl-1", MapPrelim::default());
    tbl.insert(&mut tx, "order", "a1");
    tbl.insert(&mut tx, "kind", "table");
    let grid_cols = tbl.insert(&mut tx, "gridCols", MapPrelim::default());
    let col1 = grid_cols.insert(&mut tx, "col-1", MapPrelim::default());
    col1.insert(&mut tx, "order", "a0");
    col1.insert(&mut tx, "width", Any::from(180.0));
    let rows = tbl.insert(&mut tx, "rows", MapPrelim::default());
    let row1 = rows.insert(&mut tx, "row-1", MapPrelim::default());
    row1.insert(&mut tx, "order", "a0");
    let cells = tbl.insert(&mut tx, "cells", MapPrelim::default());
    let cell1 = cells.insert(&mut tx, "row-1:col-1", MapPrelim::default());
    cell1.insert(&mut tx, "rowId", "row-1");
    cell1.insert(&mut tx, "startColId", "col-1");
    cell1.insert(&mut tx, "endColId", "col-1");
    cell1.insert(&mut tx, "vmerge", "none");
    cell1.insert(&mut tx, "storyId", "cell:c1");

    (tx.encode_update_v1(), tx.state_vector().encode_v1())
  };
  yjs::word_doc_guard::validate_word_doc_bytes(&initial_yjs).expect("valid word doc table+para yjs");

  let doc_id = Uuid::new_v4();
  let result = std::panic::AssertUnwindSafe(async {
    doc_service
      .page_lifecycle
      .create_text_doc(
        ws.id,
        doc_id,
        user.id,
        "Word Diff Doc",
        None,
        TextDocSeed {
          package_id: Uuid::new_v4(),
          object_key: format!("text-doc-packages/{}", Uuid::new_v4()),
          package_sha256: Sha256::digest(b"diff-pkg").into(),
          package_bytes: 8,
          source_format: "docx".into(),
          package_flavor: TextDocPackageFlavor::Docx,
          protected_flags: TextDocProtectedFlags::default(),
          seeded_yjs: SeededTextDocYjs {
            initial_yjs_update: initial_yjs.clone(),
            state_vector: sv,
            story_count: 2,
            block_count: 2,
            object_count: 0,
            revision_count: 0,
            opaque_refs: Default::default(),
            ole_refs: Default::default(),
            referenced_media_keys: Default::default(),
          },
          folder_id: None,
        },
      )
      .await
      .expect("create_word_doc");

    // 1. Capture original (text_doc_is_original = true) history snapshot.
    let h_orig = doc_service
      .capture_history_snapshot(doc_id)
      .await
      .expect("capture h_orig");

    // 2. Edit paragraph p1, modify table cell, and add paragraph p2 -> capture edited history snapshot.
    let edit_delta = {
      let ydoc = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Default::default()
      });
      ydoc
        .transact_mut()
        .apply_update(Update::decode_v1(&initial_yjs).expect("decode initial"))
        .expect("apply initial");
      let sv_before = ydoc.transact().state_vector();
      let root = ydoc.get_or_insert_map(yjs::word_doc_guard::WORD_DOC_ROOT_KEY);
      let mut tx = ydoc.transact_mut();
      let Some(Out::YMap(stories)) = root.get(&tx, "stories") else {
        panic!("missing stories");
      };
      let Some(Out::YMap(body)) = stories.get(&tx, "body") else {
        panic!("missing body");
      };
      let Some(Out::YMap(blocks)) = body.get(&tx, "blocks") else {
        panic!("missing blocks");
      };
      let Some(Out::YMap(p1)) = blocks.get(&tx, "p1") else {
        panic!("missing p1");
      };
      let Some(Out::YText(p1_text)) = p1.get(&tx, "text") else {
        panic!("missing p1 text");
      };
      p1_text.remove_range(&mut tx, 0, 8);
      p1_text.insert(&mut tx, 0, "Amended");

      let Some(Out::YMap(cell_story)) = stories.get(&tx, "cell:c1") else {
        panic!("missing cell:c1");
      };
      let Some(Out::YMap(cell_blocks)) = cell_story.get(&tx, "blocks") else {
        panic!("missing cell blocks");
      };
      let Some(Out::YMap(cp1)) = cell_blocks.get(&tx, "cp1") else {
        panic!("missing cp1");
      };
      let Some(Out::YText(cp1_text)) = cp1.get(&tx, "text") else {
        panic!("missing cp1 text");
      };
      cp1_text.insert(&mut tx, 0, "Updated ");

      let p2 = blocks.insert(&mut tx, "p2", MapPrelim::default());
      p2.insert(&mut tx, "order", "a2");
      p2.insert(&mut tx, "kind", "para");
      p2.insert(&mut tx, "text", TextPrelim::new("Added Schedule"));
      drop(tx);
      ydoc.transact().encode_state_as_update_v1(&sv_before)
    };
    doc_service
      .push_update(
        ws.id,
        doc_id,
        edit_delta,
        2,
        myoxus_application::doc::DocSpaceKind::Workspace,
      )
      .await
      .expect("push edited word delta");
    let h_edit = doc_service
      .capture_history_snapshot(doc_id)
      .await
      .expect("capture h_edit");

    // 3. Push one more live edit on p2 so live state differs from h_edit too.
    let current_after_edit = doc_service.load_full_doc(ws.id, doc_id).await.expect("load edited");
    let live_delta = {
      let ydoc = Doc::with_options(Options {
        offset_kind: OffsetKind::Utf16,
        ..Default::default()
      });
      ydoc
        .transact_mut()
        .apply_update(Update::decode_v1(&current_after_edit).expect("decode edited"))
        .expect("apply edited");
      let sv_before = ydoc.transact().state_vector();
      let root = ydoc.get_or_insert_map(yjs::word_doc_guard::WORD_DOC_ROOT_KEY);
      let mut tx = ydoc.transact_mut();
      let Some(Out::YMap(stories)) = root.get(&tx, "stories") else {
        panic!("missing stories");
      };
      let Some(Out::YMap(body)) = stories.get(&tx, "body") else {
        panic!("missing body");
      };
      let Some(Out::YMap(blocks)) = body.get(&tx, "blocks") else {
        panic!("missing blocks");
      };
      let Some(Out::YMap(p2)) = blocks.get(&tx, "p2") else {
        panic!("missing p2");
      };
      let Some(Out::YText(p2_text)) = p2.get(&tx, "text") else {
        panic!("missing p2 text");
      };
      let len = p2_text.len(&tx);
      p2_text.insert(&mut tx, len, " Live");
      drop(tx);
      ydoc.transact().encode_state_as_update_v1(&sv_before)
    };
    doc_service
      .push_update(
        ws.id,
        doc_id,
        live_delta,
        3,
        myoxus_application::doc::DocSpaceKind::Workspace,
      )
      .await
      .expect("push live delta");

    // 4. Compare original capture -> live via pure-Yjs compare_current (no BlobStoragePort, field_resolver = None).
    let cmp_orig = doc_service
      .history
      .compare_current(ws.id, doc_id, h_orig, 64 * 1024 * 1024, None, Some(user.id))
      .await
      .expect("compare_current from original WordDocument history");
    assert!(!cmp_orig.diff.extraction_partial);
    assert!(
      !cmp_orig
        .diff
        .notices
        .iter()
        .any(|n| n.kind == DocumentComparisonNoticeKind::UnsupportedContent)
    );
    assert_eq!(cmp_orig.diff.from_block_count, 2);
    assert_eq!(cmp_orig.diff.to_block_count, 3);
    assert!(cmp_orig.diff.block_diffs.iter().any(|b| {
      b.block_id == "p1"
        && b.kind == DocumentVersionBlockDiffKind::Modified
        && b.to_text.as_deref() == Some("Amended Clause")
    }));
    assert!(cmp_orig.diff.block_diffs.iter().any(|b| {
      b.block_id == "tbl-1"
        && b.kind == DocumentVersionBlockDiffKind::Modified
        && b.to_flavour.as_deref() == Some("myoxus:word-table")
    }));
    assert!(cmp_orig.diff.block_diffs.iter().any(|b| {
      b.block_id == "p2"
        && b.kind == DocumentVersionBlockDiffKind::Added
        && b.to_text.as_deref() == Some("Added Schedule Live")
    }));
    assert!(cmp_orig.diff.comparison_blocks.iter().any(|b| {
      b.block_id == "p1"
        && b.flavour == "myoxus:word-paragraph"
        && b.kind == DocumentComparisonBlockKind::Modified
        && b.runs.iter().any(|r| r.kind == DocumentTextRunKind::Added)
        && b
          .runs
          .iter()
          .filter(|r| r.kind != DocumentTextRunKind::Removed)
          .map(|r| r.text.as_str())
          .collect::<String>()
          == "Amended Clause"
    }));

    // 5. Compare edited capture -> live via compare_current, and verify direct diff_snapshots(orig, edit).
    let cmp_edit = doc_service
      .history
      .compare_current(ws.id, doc_id, h_edit, 64 * 1024 * 1024, None, Some(user.id))
      .await
      .expect("compare_current from edited WordDocument history");
    assert_eq!(cmp_edit.diff.from_block_count, 3);
    assert_eq!(cmp_edit.diff.to_block_count, 3);
    assert!(cmp_edit.diff.block_diffs.iter().any(|b| {
      b.block_id == "p2"
        && b.kind == DocumentVersionBlockDiffKind::Modified
        && b.from_text.as_deref() == Some("Added Schedule")
        && b.to_text.as_deref() == Some("Added Schedule Live")
    }));

    let orig_snap = doc_service
      .history_entry(h_orig)
      .await
      .expect("load h_orig")
      .expect("h_orig exists")
      .snapshot;
    let edit_snap = doc_service
      .history_entry(h_edit)
      .await
      .expect("load h_edit")
      .expect("h_edit exists")
      .snapshot;
    let direct = diff_snapshots(&orig_snap, &edit_snap).expect("direct diff_snapshots");
    assert_eq!(direct.from_block_count, 2);
    assert_eq!(direct.to_block_count, 3);
    assert!(
      direct
        .block_diffs
        .iter()
        .any(|b| b.block_id == "tbl-1" && b.kind == DocumentVersionBlockDiffKind::Modified)
    );
  })
  .catch_unwind()
  .await;

  sqlx::query("DELETE FROM outbox_events WHERE aggregate_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup outbox_events");
  sqlx::query("DELETE FROM admin_audit_log WHERE target_id = $1")
    .bind(doc_id.to_string())
    .execute(&pool)
    .await
    .expect("cleanup admin_audit_log");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(ws.id)
    .execute(&pool)
    .await
    .expect("cleanup workspace");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(user.id)
    .execute(&pool)
    .await
    .expect("cleanup user");
  if let Err(panic) = result {
    std::panic::resume_unwind(panic);
  }
}
