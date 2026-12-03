// SPDX-License-Identifier: AGPL-3.0-or-later
//! Post-move and fenced workspace deletion persistence tests.

use super::*;

/// Deleting a former owner must not destroy a surviving document's lineage;
/// deleting its current owner must remove the document and its history.
#[sqlx::test(migrations = false)]
async fn workspace_deletion_after_move_preserves_only_surviving_document_history(pool: sqlx::PgPool) {
  let options = pool.connect_options();
  pool.close().await;
  helpers::block_on_large_stack("workspace-deletion-after-move", move || async move {
    let pool = sqlx::postgres::PgPoolOptions::new()
      .max_connections(4)
      .connect_with((*options).clone())
      .await
      .expect("owned deletion database");
    myoxus_infrastructure::migrations::run(&pool)
      .await
      .expect("migrate deletion database");
    let (app, pool, auth) = helpers::setup_app_with_pool(pool).await;
    let (admin, session) = helpers::seed_admin(&pool, &auth).await;
    for delete_account in [false, true] {
      let actor = if delete_account {
        helpers::seed_user(&pool, &auth, "move-deleted-owner").await.0
      } else {
        admin
      };
      let source = helpers::create_workspace(&pool, actor).await;
      let target = helpers::create_workspace(&pool, admin).await;
      seed_organizer_root(&pool, source, actor).await;
      seed_organizer_root(&pool, target, admin).await;
      let doc = Uuid::new_v4();
      let body = yjs::markdown_to_yjs("Moved document", "History of the surviving document").expect("native snapshot");
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by,updated_by) VALUES($1,$2,'delete-source','Moved document',$3,$3)")
        .bind(doc).bind(source).bind(actor).execute(&pool).await.expect("source document");
      sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,1)")
        .bind(doc)
        .bind(source)
        .bind(&body)
        .execute(&pool)
        .await
        .expect("source body");
      sqlx::query("INSERT INTO doc_user_permissions(user_id,doc_id,role) VALUES($1,$2,'Owner')")
        .bind(actor)
        .bind(doc)
        .execute(&pool)
        .await
        .expect("source permission");
      let docs = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      let history = docs.capture_history_snapshot(doc).await.expect("capture real history");
      let original: Vec<u8> = sqlx::query_scalar("SELECT snapshot FROM doc_histories WHERE id=$1")
        .bind(history)
        .fetch_one(&pool)
        .await
        .expect("immutable history bytes");
      let repository =
        PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let mapping = WorkspaceContentIdMapping::new(
        resource(source, WorkspaceContentResourceKind::Document, "delete-source"),
        resource(target, WorkspaceContentResourceKind::Document, "delete-target"),
      )
      .expect("Move mapping");
      let batch = prepared_move_batch(&pool, &repository, actor, source, target, vec![mapping], None).await;
      let mut replay = batch.operation.clone();
      replay.status = WorkspaceContentOperationStatus::Draft;
      replay.diagnostic_instance_id = None;
      let storage_root = tempfile::tempdir().expect("owned Move storage");
      let publisher = PgWorkspaceContentMovePublicationRepository::new(
        pool.clone(),
        Arc::new(StorageAdapter::new_fs(storage_root.path().to_str().expect("storage path")).expect("Move storage")),
        crate::helpers::database_starter_catalog(),
      );
      publisher
        .publish_move(batch, "workspace-deletion-test")
        .await
        .expect("actual Move publication");
      let before = docs
        .history_entry(history)
        .await
        .expect("project moved history")
        .expect("moved history");
      let head = docs.history.revision(target, doc).await.expect("persisted head");
      let mutation = if delete_account {
        serde_json::json!({"query":"mutation($id:String!){admin{deleteUser(id:$id){success}}}","variables":{"id":actor}})
      } else {
        serde_json::json!({"query":"mutation($id:ID!){admin{deleteWorkspace(id:$id)}}","variables":{"id":source}})
      };
      let response = helpers::gql(&app, session, mutation).await;
      assert!(
        response.get("errors").is_none(),
        "public former-owner deletion: {response}"
      );
      if delete_account {
        assert_eq!(response["data"]["admin"]["deleteUser"]["success"], true);
      }
      assert!(
        !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM workspaces WHERE id=$1)")
          .bind(source)
          .fetch_one(&pool)
          .await
          .expect("source deletion readback")
      );
      let after = docs
        .history_entry(history)
        .await
        .expect("history after former-owner deletion")
        .expect("surviving history");
      assert_eq!(after.workspace_id, target);
      assert_eq!(
        after.snapshot, before.snapshot,
        "former-owner deletion cannot change projected history"
      );
      assert_eq!(
        sqlx::query_scalar::<_, Vec<u8>>("SELECT snapshot FROM doc_histories WHERE id=$1")
          .bind(history)
          .fetch_one(&pool)
          .await
          .expect("retained original history"),
        original
      );
      assert_eq!(docs.history.revision(target, doc).await.expect("unchanged head"), head);
      let metadata = helpers::gql(&app, session, serde_json::json!({
        "query":"query($w:String!,$d:String!,$h:ID!){workspace(id:$w){history(guid:$d,snapshotId:$h){snapshotId origin}}}",
        "variables":{"w":target,"d":"delete-target","h":history.to_string()}
      })).await;
      assert!(
        metadata.get("errors").is_none(),
        "surviving history metadata: {metadata}"
      );
      assert_eq!(
        metadata["data"]["workspace"]["history"]["snapshotId"],
        history.to_string()
      );
      let preview = app
        .clone()
        .oneshot(
          axum::http::Request::builder()
            .uri(format!(
              "/api/workspaces/{target}/docs/delete-target/histories/by-id/{history}"
            ))
            .header("Cookie", format!("affine_session={session}"))
            .body(axum::body::Body::empty())
            .expect("history preview request"),
        )
        .await
        .expect("history preview");
      assert_eq!(preview.status(), axum::http::StatusCode::OK);
      let replayed = repository
        .create_or_get(replay)
        .await
        .expect("terminal replay after parent deletion");
      assert!(!replayed.created);
      assert_eq!(replayed.record.status, WorkspaceContentOperationStatus::Succeeded);
      let response = helpers::gql(
        &app,
        session,
        serde_json::json!({
          "query":"mutation($id:ID!){admin{deleteWorkspace(id:$id)}}","variables":{"id":target}
        }),
      )
      .await;
      assert!(
        response.get("errors").is_none(),
        "public current-owner deletion: {response}"
      );
      assert!(
        docs
          .history_entry(history)
          .await
          .expect("deleted history readback")
          .is_none()
      );
      assert!(
        !sqlx::query_scalar::<_, bool>(
          "SELECT EXISTS(SELECT 1 FROM docs WHERE id=$1) OR EXISTS(SELECT 1 FROM doc_histories WHERE doc_id=$1)"
        )
        .bind(doc)
        .fetch_one(&pool)
        .await
        .expect("deleted content readback")
      );
    }
    // SQLx drops the complete owned database; StorageAdapter uses the scoped tempdir.
  });
}

#[sqlx::test(migrations = false)]
async fn workspace_deletion_fences_admission_retry_and_unfinished_cleanup(pool: sqlx::PgPool) {
  use myoxus_application::admin::AdminStore;
  use myoxus_infrastructure::admin::SqlxAdminStore;
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("migrate owned fencing database");
  let (actor, _) = helpers::seed_admin_db(&pool).await;
  let source = helpers::create_workspace(&pool, actor).await;
  let target = helpers::create_workspace(&pool, actor).await;
  let repository = PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
  let admin = SqlxAdminStore::new(pool.clone());
  let draft = operation(Uuid::new_v4(), Uuid::new_v4(), actor, source, target, &"a".repeat(64));
  repository.create_or_get(draft.clone()).await.expect("admit transfer");
  assert!(
    matches!(admin.delete_workspace(source).await, Err(AuthError::InvalidInput(_))),
    "admitted work protects its source"
  );
  repository
    .transition(
      draft.id,
      WorkspaceContentOperationStatus::Draft,
      WorkspaceContentOperationStatus::Cancelled,
      None,
      None,
    )
    .await
    .expect("cancel empty transfer");
  sqlx::query("INSERT INTO workspace_content_operation_compensations(operation_id,sequence,kind,target_workspace_id,target_kind,target_id) VALUES($1,0,'delete_operation_blob',$2,'blob','private-unpublished')")
    .bind(draft.id).bind(target).execute(&pool).await.expect("pending private cleanup fixture");
  assert!(
    matches!(admin.delete_workspace(source).await, Err(AuthError::InvalidInput(_))),
    "cancelled work must finish private cleanup before either parent is deleted"
  );
  sqlx::query("UPDATE workspace_content_operation_compensations SET completed_at=now() WHERE operation_id=$1")
    .bind(draft.id)
    .execute(&pool)
    .await
    .expect("finish owned cleanup intent");
  admin
    .delete_workspace(source)
    .await
    .expect("completed cancellation permits delete");
  let source = helpers::create_workspace(&pool, actor).await;
  let mut failed = operation(Uuid::new_v4(), Uuid::new_v4(), actor, source, target, &"b".repeat(64));
  failed.preview_revision = Some("retry-bound".into());
  repository
    .create_or_get(failed.clone())
    .await
    .expect("admit failed fixture");
  repository
    .transition(
      failed.id,
      WorkspaceContentOperationStatus::Draft,
      WorkspaceContentOperationStatus::Failed,
      Some(
        RedactedWorkspaceContentError::new(
          WorkspaceContentErrorCode::WorkerExecutionFailed,
          "owned terminal failure",
        )
        .expect("failure"),
      ),
      None,
    )
    .await
    .expect("terminal failure with no private effects");
  admin
    .delete_workspace(source)
    .await
    .expect("clean terminal failure permits delete");
  assert!(
    matches!(repository.retry_failed(failed.id,actor,"retry-bound").await,Err(AuthError::NotFound(code)) if code==WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str())
  );
  assert!(
    matches!(repository.transition(failed.id,WorkspaceContentOperationStatus::Failed,WorkspaceContentOperationStatus::Queued,None,None).await,Err(AuthError::NotFound(code)) if code==WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str())
  );
  let replay = repository
    .create_or_get(failed.clone())
    .await
    .expect("read completed failure receipt");
  assert!(!replay.created);
  assert_eq!(replay.record.status, WorkspaceContentOperationStatus::Failed);

  // Hold the real parent deletion open. Admission must wait, then observe its
  // committed absence rather than leave a new operation against a deleted owner.
  let source = helpers::create_workspace(&pool, actor).await;
  let mut deleting = pool.begin().await.expect("owned deletion transaction");
  let blocker: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
    .fetch_one(&mut *deleting)
    .await
    .expect("delete blocker pid");
  sqlx::query("DELETE FROM workspaces WHERE id=$1")
    .bind(source)
    .execute(&mut *deleting)
    .await
    .expect("pending deletion");
  let diagnostic_pool = sqlx::postgres::PgPoolOptions::new()
    .max_connections(2)
    .connect_with(
      (*pool.connect_options())
        .clone()
        .application_name("history-delete-admission"),
    )
    .await
    .expect("scoped admission pool");
  let contender =
    PgWorkspaceContentOperationRepository::new(diagnostic_pool.clone(), crate::helpers::database_starter_catalog());
  let record = operation(Uuid::new_v4(), Uuid::new_v4(), actor, source, target, &"c".repeat(64));
  let op_id = record.id;
  let pending = tokio::spawn(async move { contender.create_or_get(record).await });
  tokio::time::timeout(std::time::Duration::from_secs(10),async {
    loop {
      let waiting: bool=sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM pg_stat_activity WHERE application_name='history-delete-admission' AND $1=ANY(pg_blocking_pids(pid)))")
        .bind(blocker).fetch_one(&pool).await.expect("observe admission parent lock");
      if waiting { break; }
      tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    }
  }).await.expect("admission must wait on the deleting parent");
  deleting.commit().await.expect("commit parent deletion");
  assert!(
    matches!(pending.await.expect("admission task"),Err(AuthError::NotFound(code)) if code==WorkspaceContentErrorCode::SourceWorkspaceMissing.as_str())
  );
  assert!(
    !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM workspace_content_operations WHERE id=$1)")
      .bind(op_id)
      .fetch_one(&pool)
      .await
      .expect("no orphan admission")
  );
  diagnostic_pool.close().await;
  // SQLx removes this isolated database, including retained content-free receipts.
}
