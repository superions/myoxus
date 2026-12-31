// SPDX-License-Identifier: AGPL-3.0-or-later
//! Move manifest and publication persistence tests.

use super::*;

#[test]
fn move_manifest_rejects_each_authoritative_revision_family() {
  helpers::block_on_large_stack("move_manifest_rejects_each_authoritative_revision_family", || async {
    let (_app, pool, auth) = helpers::setup_app().await;
    let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_manifest_actor").await;
    let (other_user_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_manifest_other").await;
    let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    let catalog_id = Uuid::new_v4();
    use futures_util::FutureExt;
    let outcome = std::panic::AssertUnwindSafe(async {
    seed_organizer_root(&pool, source_workspace_id, actor_id).await;
    seed_organizer_root(&pool, target_workspace_id, actor_id).await;
    let repository = Arc::new(PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
    let storage_root = tempfile::tempdir().expect("temporary Move manifest storage");
    let storage = Arc::new(
      StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path")).expect("Move manifest storage"),
    );
    let publisher = PgWorkspaceContentMovePublicationRepository::new(pool.clone(), storage, crate::helpers::database_starter_catalog());
    let doc_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO docs
         (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, 'manifest-source', 'Manifest source', $3, $3)",
    )
    .bind(doc_id)
    .bind(source_workspace_id)
    .bind(actor_id)
    .execute(&pool)
    .await
    .expect("seed Move manifest document");
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3, 1)",
    )
    .bind(doc_id)
    .bind(source_workspace_id)
    .bind(vec![0_u8, 0])
    .execute(&pool)
    .await
    .expect("seed Move manifest document content");
    sqlx::query(
      "INSERT INTO doc_user_permissions (user_id, doc_id, role)
       VALUES ($1, $2, 'Owner') ON CONFLICT DO NOTHING",
    )
    .bind(actor_id)
    .bind(doc_id)
    .execute(&pool)
    .await
    .expect("seed Move manifest ACL");
    let mapping = WorkspaceContentIdMapping::new(
      resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Document,
        "manifest-source",
      ),
      resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Document,
        "manifest-target",
      ),
    )
    .expect("Move manifest document mapping");

    for drift in [
      "document-content",
      "document-metadata",
      "document-acl",
      "organizer",
      "membership",
      "ownership",
      "policy",
    ] {
      let batch = prepared_move_batch(
        &pool, &repository,
        actor_id,
        source_workspace_id,
        target_workspace_id,
        vec![mapping.clone()],
        None,
      )
      .await;
      match drift {
        "document-content" => {
          sqlx::query(
            "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
             VALUES ($1, $2, $3, 2)",
          )
          .bind(doc_id)
          .bind(source_workspace_id)
          .bind(yjs::markdown_to_yjs("Manifest source", "Content changed after preview").unwrap())
          .execute(&pool)
          .await
          .expect("change document content after Move snapshot");
        }
        "document-metadata" => {
          sqlx::query(
            "UPDATE docs
             SET title = 'Changed after snapshot',
                 metadata_revision = metadata_revision + 1,
                 updated_at = now()
             WHERE id = $1",
          )
          .bind(doc_id)
          .execute(&pool)
          .await
          .expect("change document metadata after Move snapshot");
        }
        "document-acl" => {
          sqlx::query(
            "INSERT INTO doc_user_permissions (user_id, doc_id, role)
             VALUES ($1, $2, 'Reader')",
          )
          .bind(other_user_id)
          .bind(doc_id)
          .execute(&pool)
          .await
          .expect("change document ACL after Move snapshot");
        }
        "organizer" => {
          let sequence: i64 =
            sqlx::query_scalar("SELECT COALESCE(MAX(sequence), 0) + 1 FROM doc_updates WHERE doc_id = $1")
              .bind(source_workspace_id)
              .fetch_one(&pool)
              .await
              .expect("derive organizer sequence");
          sqlx::query(
            "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
             VALUES ($1, $1, $2, $3)",
          )
          .bind(source_workspace_id)
          .bind(yjs::create_initial_workspace_doc("Organizer changed after preview"))
          .bind(sequence)
          .execute(&pool)
          .await
          .expect("change organizer after Move snapshot");
        }
        "membership" => {
          helpers::add_workspace_member(&pool, source_workspace_id, other_user_id).await;
        }
        "ownership" => {
          sqlx::query(
            "UPDATE workspaces
             SET owner_user_id = $2,
                 owner_principal_type = 'user',
                 owner_principal_id = $2,
                 updated_at = now()
             WHERE id = $1",
          )
          .bind(source_workspace_id)
          .bind(other_user_id)
          .execute(&pool)
          .await
          .expect("change workspace ownership after Move snapshot");
        }
        "policy" => {
          sqlx::query("UPDATE workspaces SET enable_sharing = NOT enable_sharing, updated_at = now() WHERE id = $1")
            .bind(target_workspace_id)
            .execute(&pool)
            .await
            .expect("change target policy after Move snapshot");
        }
        _ => unreachable!(),
      }

      let outcome = publisher.publish_move(batch.clone(), "move-manifest-drift-test").await;
      let expected_failure = match drift {
        "document-content" => Some(WorkspaceContentErrorCode::MoveContentRevisionChanged),
        "organizer" => Some(WorkspaceContentErrorCode::MoveWorkspaceRootChanged),
        "membership" => Some(WorkspaceContentErrorCode::MoveRecipientSnapshotChanged),
        _ => None,
      };
      let blocks_publication = expected_failure.is_some();
      if let Some(expected_failure) = expected_failure {
        let error = outcome.expect_err("changed content or notification recipients must reject drift");
        assert_eq!(
          error.failure.code,
          expected_failure,
          "{drift} drift must retain its precise publication condition"
        );
      } else {
        assert_eq!(
          outcome
            .expect("live metadata, ACL, owner and policy changes must not revoke admitted Move")
            .status,
          WorkspaceContentOperationStatus::Succeeded
        );
        if drift == "document-metadata" {
          assert_eq!(
            sqlx::query_scalar::<_, String>("SELECT title FROM docs WHERE id = $1")
              .bind(doc_id)
              .fetch_one(&pool)
              .await
              .expect("read live metadata"),
            "Changed after snapshot"
          );
        }
        if drift == "document-acl" {
          assert_eq!(
            sqlx::query_scalar::<_, String>(
              "SELECT role::text FROM doc_user_permissions WHERE doc_id = $1 AND user_id = $2"
            )
            .bind(doc_id)
            .bind(other_user_id)
            .fetch_one(&pool)
            .await
            .expect("read live grant"),
            "Reader"
          );
        }
      }
      assert_eq!(
        sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM docs WHERE id = $1")
          .bind(doc_id)
          .fetch_one(&pool)
          .await
          .expect("read document owner"),
        if blocks_publication {
          source_workspace_id
        } else {
          target_workspace_id
        },
      );
      if !blocks_publication {
        sqlx::query("UPDATE docs SET workspace_id = $2, external_id = 'manifest-source' WHERE id = $1")
          .bind(doc_id)
          .bind(source_workspace_id)
          .execute(&pool)
          .await
          .expect("restore document fixture ownership");
        sqlx::query("UPDATE doc_updates SET workspace_id = $2 WHERE doc_id = $1")
          .bind(doc_id)
          .bind(source_workspace_id)
          .execute(&pool)
          .await
          .expect("restore update fixture ownership");
      }

      match drift {
        "document-content" => {
          sqlx::query("DELETE FROM doc_updates WHERE doc_id = $1 AND sequence = 2")
            .bind(doc_id)
            .execute(&pool)
            .await
            .expect("restore document content fixture");
        }
        "document-metadata" => {
          sqlx::query(
            "UPDATE docs
             SET title = 'Manifest source',
                 metadata_revision = metadata_revision + 1,
                 updated_at = now()
             WHERE id = $1",
          )
          .bind(doc_id)
          .execute(&pool)
          .await
          .expect("restore document metadata fixture");
        }
        "document-acl" => {
          sqlx::query("DELETE FROM doc_user_permissions WHERE user_id = $1 AND doc_id = $2")
            .bind(other_user_id)
            .bind(doc_id)
            .execute(&pool)
            .await
            .expect("restore document ACL fixture");
        }
        "organizer" => {
          sqlx::query("DELETE FROM doc_updates WHERE doc_id = $1 AND payload = $2")
            .bind(source_workspace_id)
            .bind(yjs::create_initial_workspace_doc("Organizer changed after preview"))
            .execute(&pool)
            .await
            .expect("restore organizer fixture");
        }
        "membership" => {
          sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2")
            .bind(source_workspace_id)
            .bind(other_user_id)
            .execute(&pool)
            .await
            .expect("restore membership fixture");
        }
        "ownership" => {
          sqlx::query(
            "UPDATE workspaces
             SET owner_user_id = $2,
                 owner_principal_type = 'user',
                 owner_principal_id = $2,
                 updated_at = now()
             WHERE id = $1",
          )
          .bind(source_workspace_id)
          .bind(actor_id)
          .execute(&pool)
          .await
          .expect("restore ownership fixture");
        }
        "policy" => {
          sqlx::query("UPDATE workspaces SET enable_sharing = NOT enable_sharing, updated_at = now() WHERE id = $1")
            .bind(target_workspace_id)
            .execute(&pool)
            .await
            .expect("restore target policy fixture");
        }
        _ => unreachable!(),
      }
      sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
        .bind(batch.operation.id)
        .execute(&pool)
        .await
        .expect("delete stale Move operation");
    }

    let database_id = Uuid::new_v4();
    let field_id = Uuid::new_v4();
    sqlx::query(
      "INSERT INTO workspace_databases (id, workspace_id, title, created_by, updated_by)
       VALUES ($1, $2, 'Move manifest Database', $3, $3)",
    )
    .bind(database_id)
    .bind(source_workspace_id)
    .bind(actor_id)
    .execute(&pool)
    .await
    .expect("seed Move manifest Database");
    sqlx::query(
      "INSERT INTO workspace_database_fields
         (id, database_id, name, field_type, config_json, position, required)
       VALUES ($1, $2, 'Title', 'title', '{\"kind\":\"title\"}', 0, true)",
    )
    .bind(field_id)
    .bind(database_id)
    .execute(&pool)
    .await
    .expect("seed Move manifest Database field");
    let database_mapping = WorkspaceContentIdMapping::new(
      resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Database,
        database_id.to_string(),
      ),
      resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Database,
        database_id.to_string(),
      ),
    )
    .expect("Move manifest Database mapping");
    let stale_database_batch = prepared_move_batch(
      &pool, &repository,
      actor_id,
      source_workspace_id,
      target_workspace_id,
      vec![database_mapping.clone()],
      None,
    )
    .await;
    let mut concurrent_write = pool.begin().await.expect("begin concurrent Database write");
    sqlx::query(
      "UPDATE workspace_database_fields
       SET name = 'Changed field', edit_revision = edit_revision + 1, updated_at = now()
       WHERE id = $1",
    )
    .bind(field_id)
    .execute(&mut *concurrent_write)
    .await
    .expect("start Database child write after Move snapshot");
    let publication = publisher.publish_move(stale_database_batch.clone(), "move-database-drift-test");
    let commit_write = async move {
      concurrent_write
        .commit()
        .await
        .expect("commit Database child write while Move publication waits");
    };
    let (publication, ()) = tokio::join!(publication, commit_write);
    let publication_error = publication.expect_err("Database child drift must reject Move");
    assert_eq!(
      publication_error.failure.code,
      WorkspaceContentErrorCode::MoveDatabaseContentChanged,
      "Database child drift returned an unstable error: {publication_error}"
    );
    assert_eq!(
      sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM workspace_databases WHERE id = $1")
        .bind(database_id)
        .fetch_one(&pool)
        .await
        .expect("read unchanged Database owner"),
      source_workspace_id
    );
    sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
      .bind(stale_database_batch.operation.id)
      .execute(&pool)
      .await
      .expect("delete stale Database Move");

    let linked_row = Uuid::new_v4();
    let absent_field = Uuid::new_v4();
    let live_field = Uuid::new_v4();
    let template_id = Uuid::new_v4();
    let absent_doc = Uuid::new_v4();
    sqlx::query("INSERT INTO workspace_database_rows(id,database_id,title,position,created_by,updated_by) VALUES($1,$2,'Retained linked row',0,$3,$3)")
      .bind(linked_row).bind(database_id).bind(actor_id).execute(&pool).await.unwrap();
    for (position, field, target) in [(1, absent_field, absent_doc), (2, live_field, doc_id)] {
      sqlx::query("INSERT INTO workspace_database_fields(id,database_id,name,field_type,config_json,position) VALUES($1,$2,$3,'document_link','{}',$4)")
        .bind(field).bind(database_id).bind(format!("Link {position}")).bind(position).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO workspace_database_cell_values(database_id,row_id,field_id,value_json) VALUES($1,$2,$3,$4)")
        .bind(database_id).bind(linked_row).bind(field).bind(serde_json::json!({"docId":target})).execute(&pool).await.unwrap();
    }
    sqlx::query("INSERT INTO template_catalog_entries(id,slug,title,source) VALUES($1,$2,'Reference template','bundle')")
      .bind(catalog_id).bind(format!("xws-ref-{catalog_id}")).execute(&pool).await.unwrap();
    sqlx::query("INSERT INTO workspace_database_row_templates(id,workspace_id,database_id,template_id,name,initial_cell_values_json) VALUES($1,$2,$3,$4,'Retained template',$5)")
      .bind(template_id).bind(source_workspace_id).bind(database_id).bind(catalog_id)
      .bind(serde_json::json!({absent_field.to_string(): {"docId":absent_doc},live_field.to_string(): {"docId":doc_id}}))
      .execute(&pool).await.unwrap();

    let successful_database_batch = prepared_move_batch(
      &pool, &repository,
      actor_id,
      source_workspace_id,
      target_workspace_id,
      vec![database_mapping],
      None,
    )
    .await;
    publisher
      .publish_move(successful_database_batch.clone(), "move-database-publication-test")
      .await
      .expect("publish Database Move after fresh snapshot");
    let cells: serde_json::Value = sqlx::query_scalar("SELECT jsonb_object_agg(field_id,value_json) FROM workspace_database_cell_values WHERE database_id=$1 AND row_id=$2")
      .bind(database_id).bind(linked_row).fetch_one(&pool).await.unwrap();
    assert!(cells[absent_field.to_string()].is_null(), "only a proved missing SQL document link is cleared");
    assert_eq!(cells[live_field.to_string()]["docId"], doc_id.to_string(), "a lateral live SQL identity is preserved independently of reader permissions");
    let defaults: serde_json::Value = sqlx::query_scalar("SELECT initial_cell_values_json FROM workspace_database_row_templates WHERE id=$1")
      .bind(template_id).fetch_one(&pool).await.unwrap();
    assert!(defaults.get(absent_field.to_string()).is_none());
    assert_eq!(defaults[live_field.to_string()]["docId"],doc_id.to_string());
    let database_repository = PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
    let write_error = database_repository
      .update_field(
        field_id,
        Some("Old authorization must not write".to_string()),
        None,
        None,
        DatabaseEditPrecondition::new(None, false).in_workspace(source_workspace_id),
      )
      .await
      .expect_err("a write authorized before Move must not mutate the moved Database");
    assert!(matches!(
      write_error,
      myoxus_domain::repositories::RepositoryError::Conflict(_)
    ));
    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT name FROM workspace_database_fields WHERE id = $1")
        .bind(field_id)
        .fetch_one(&pool)
        .await
        .expect("read field after rejected old-workspace write"),
      "Changed field"
    );

    sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
      .bind(successful_database_batch.operation.id)
      .execute(&pool)
      .await
      .expect("delete successful Database Move");
    }).catch_unwind().await;
    helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
    sqlx::query("DELETE FROM template_catalog_entries WHERE id=$1")
      .bind(catalog_id)
      .execute(&pool)
      .await
      .expect("remove owned reference catalog fixture");
    helpers::cleanup_users(&pool, &[actor_id, other_user_id]).await;
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}

#[test]
fn move_publication_preserves_all_canonical_document_permissions() {
  helpers::block_on_large_stack(
    "move_publication_preserves_all_canonical_document_permissions",
    || async {
      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_permission_actor").await;
      let (commenter_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_permission_commenter").await;
      let (drift_user_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_permission_drift").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      seed_organizer_root(&pool, source_workspace_id, actor_id).await;
      seed_organizer_root(&pool, target_workspace_id, actor_id).await;
      let repository =
        PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let storage_root = tempfile::tempdir().expect("temporary Move permission storage");
      let storage = Arc::new(
        StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path"))
          .expect("Move permission storage"),
      );
      let publisher = PgWorkspaceContentMovePublicationRepository::new(
        pool.clone(),
        storage,
        crate::helpers::database_starter_catalog(),
      );
      let doc_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs
           (id, workspace_id, external_id, title, created_by, updated_by)
         VALUES ($1, $2, 'permission-source', 'Permission source', $3, $3)",
      )
      .bind(doc_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed Move permission document");
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
         VALUES ($1, $2, $3, 1)",
      )
      .bind(doc_id)
      .bind(source_workspace_id)
      .bind(vec![0_u8, 0])
      .execute(&pool)
      .await
      .expect("seed Move permission document content");
      sqlx::query(
        "INSERT INTO doc_user_permissions (user_id, doc_id, role)
         VALUES ($1, $3, 'Owner'), ($2, $3, 'Commenter')",
      )
      .bind(actor_id)
      .bind(commenter_id)
      .bind(doc_id)
      .execute(&pool)
      .await
      .expect("seed canonical Move permissions");

      let mapping = WorkspaceContentIdMapping::new(
        resource(
          source_workspace_id,
          WorkspaceContentResourceKind::Document,
          "permission-source",
        ),
        resource(
          target_workspace_id,
          WorkspaceContentResourceKind::Document,
          "permission-target",
        ),
      )
      .expect("Move permission mapping");
      let stale_batch = prepared_move_batch(
        &pool,
        &repository,
        actor_id,
        source_workspace_id,
        target_workspace_id,
        vec![mapping.clone()],
        None,
      )
      .await;
      let stale_operation_id = stale_batch.operation.id;
      sqlx::query(
        "INSERT INTO doc_user_permissions (user_id, doc_id, role)
         VALUES ($1, $2, 'Reader')",
      )
      .bind(drift_user_id)
      .bind(doc_id)
      .execute(&pool)
      .await
      .expect("introduce canonical permission drift after Move snapshot");
      publisher
        .publish_move(stale_batch, "move-permission-live")
        .await
        .expect("permission edits remain live data rather than aborting an admitted Move");
      let before: Vec<(Uuid, String)> = vec![
        (actor_id, "Owner".to_string()),
        (commenter_id, "Commenter".to_string()),
        (drift_user_id, "Reader".to_string()),
      ]
      .into_iter()
      .collect::<std::collections::BTreeMap<_, _>>()
      .into_iter()
      .collect();

      let moved_workspace: Uuid = sqlx::query_scalar("SELECT workspace_id FROM docs WHERE id = $1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .expect("read moved document workspace");
      assert_eq!(moved_workspace, target_workspace_id);
      let after: Vec<(Uuid, String)> =
        sqlx::query_as("SELECT user_id, role FROM doc_user_permissions WHERE doc_id = $1 ORDER BY user_id, role")
          .bind(doc_id)
          .fetch_all(&pool)
          .await
          .expect("read canonical permissions after Move");
      assert_eq!(
        after, before,
        "Move must preserve every canonical document permission and exact role"
      );

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind([stale_operation_id])
        .execute(&pool)
        .await
        .expect("delete Move permission operation");
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id, commenter_id, drift_user_id]).await;
    },
  );
}

#[test]
fn move_publication_retains_catalogs_and_restores_receipt_bound_tag_lineage() {
  helpers::block_on_large_stack("move_tag_assignment", || async {
    let (_app, pool, auth) = helpers::setup_app().await;
    let (actor, _) = helpers::seed_user(&pool, &auth, "move_tag_assignment").await;
    let source = helpers::create_workspace(&pool, actor).await;
    let target = helpers::create_workspace(&pool, actor).await;
    let mut operations = Vec::new();
    use futures_util::FutureExt;
    let outcome = std::panic::AssertUnwindSafe(async {
      seed_organizer_root(&pool, source, actor).await;
      seed_organizer_root(&pool, target, actor).await;
      let moved = Uuid::new_v4();
      let retained = Uuid::new_v4();
      let independent = Uuid::new_v4();
      let historical = Uuid::new_v4();
      let active = Uuid::new_v4();
      let sole = Uuid::new_v4();
      let reused = Uuid::new_v4();
      let copied = Uuid::new_v4();
      for (id, workspace, key) in [(moved, source, "tagged-move"), (retained, source, "retained"), (independent, target, "independent")] {
        sqlx::query("INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by) VALUES ($1,$2,$3,'Tagged',$4,$4)")
          .bind(id).bind(workspace).bind(key).bind(actor).execute(&pool).await.expect("seed document");
      }
      for (id, workspace, name, slug, color, archived) in [
        (historical, source, "Shared", "shared-old", "tag.blue", true),
        (active, source, "Shared", "shared", "tag.green", false),
        (sole, source, "Sole usage", "sole", "tag.blue", false),
        (reused, target, "Shared", "shared", "tag.red", false),
      ] {
        sqlx::query("INSERT INTO workspace_tags (id,workspace_id,name,slug,color_role,description,archived_at) VALUES ($1,$2,$3,$4,$5,'Canonical metadata',CASE WHEN $6 THEN now() ELSE NULL END)")
          .bind(id).bind(workspace).bind(name).bind(slug).bind(color).bind(archived).execute(&pool).await.expect("seed canonical tag");
      }
      sqlx::query("INSERT INTO workspace_tag_identities (workspace_id,external_id,tag_id) VALUES ($1,'historical-label',$2)")
        .bind(source).bind(historical).execute(&pool).await.expect("seed retained legacy alias");
      for (workspace, doc, ids) in [(source,moved,vec![historical,active,sole]),(source,retained,vec![active]),(target,independent,vec![reused])] {
        for (position, tag) in ids.into_iter().enumerate() {
          sqlx::query("INSERT INTO workspace_tag_document_assignments (workspace_id,doc_id,tag_id,position,created_by) VALUES ($1,$2,$3,$4,$5)")
            .bind(workspace).bind(doc).bind(tag).bind(position as i32).bind(actor).execute(&pool).await.expect("seed assignment");
        }
      }
      let source_catalog: serde_json::Value = sqlx::query_scalar("SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM workspace_tags t WHERE workspace_id=$1")
        .bind(source).fetch_one(&pool).await.unwrap();
      let reused_metadata: serde_json::Value = sqlx::query_scalar("SELECT to_jsonb(t) FROM workspace_tags t WHERE id=$1")
        .bind(reused).fetch_one(&pool).await.unwrap();
      let mapping = |from, to, kind, id: String, target_id: String| WorkspaceContentIdMapping::new(resource(from,kind,id),resource(to,kind,target_id)).unwrap();
      let repository = PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      let storage_root = tempfile::tempdir().expect("temporary storage");
      let storage = Arc::new(StorageAdapter::new_fs(storage_root.path().to_str().unwrap()).unwrap());
      let native = yjs::append_imported_attachments(
        &yjs::markdown_to_yjs("Tagged", "Ordinary body survives").unwrap(),
        &[yjs::ImportedAttachment {source_id:"shared-source-blob".into(),name:"Shared".into(),mime:"application/octet-stream".into(),size:5}],
      ).unwrap();
      let historical_native = yjs::append_imported_attachments(&native,
        &[yjs::ImportedAttachment {source_id:"history-only-blob".into(),name:"Retained history only".into(),mime:"application/octet-stream".into(),size:7}],
      ).unwrap();
      sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,1)")
        .bind(moved).bind(source).bind(&native).execute(&pool).await.unwrap();
      let history_id: i64 = sqlx::query_scalar("INSERT INTO doc_histories(doc_id,workspace_id,reference_workspace_id,snapshot) VALUES($1,$2,$2,$3) RETURNING id")
        .bind(moved).bind(source).bind(&historical_native).fetch_one(&pool).await.unwrap();
      for (key, bytes) in [("shared-source-blob", Bytes::from_static(b"asset")), ("history-only-blob",Bytes::from_static(b"history"))] {
        sqlx::query("INSERT INTO blobs(workspace_id,key,size,mime,status) VALUES($1,$2,$3,'application/octet-stream','completed')")
          .bind(source).bind(key).bind(bytes.len() as i64).execute(&pool).await.unwrap();
        storage.write_blob(BlobWriteRequest{key:format!("{source}/{key}"),content_type:Some("application/octet-stream".into()),body:bytes}).await.unwrap();
      }
      sqlx::query("INSERT INTO workspace_storage_stats(workspace_id,blob_size) VALUES($1,12) ON CONFLICT(workspace_id) DO UPDATE SET blob_size=12")
        .bind(source).execute(&pool).await.unwrap();
      use myoxus_domain::repositories::DocumentVersionRepository;
      let versions = myoxus_infrastructure::document_version::PgDocumentVersionRepository::new(pool.clone());
      let named = myoxus_domain::entities::DocumentVersion::new_for_create(myoxus_domain::entities::DocumentVersionCreateInput {
        id:Uuid::new_v4(),doc_id:moved,workspace_id:source,doc_history_id:history_id,label:"Retained".into(),description:None,
        event:myoxus_domain::entities::DocumentVersionEvent::Manual,kind:myoxus_domain::entities::DocumentVersionKind::Checkpoint,
        created_by:actor,created_at:Utc::now(),is_pinned:false,is_protected:false,policy_id:None,
        policy_snapshot:serde_json::json!({}),content_hash:Some(hex::encode(Sha256::digest(&historical_native))),metadata:serde_json::json!({}),
      });
      versions.create(&named).await.unwrap();
      let batch = prepared_move_batch(&pool, &repository,actor,source,target,vec![
        mapping(source,target,WorkspaceContentResourceKind::Blob,"shared-source-blob".into(),"allocated-by-fixture".into()),
        mapping(source,target,WorkspaceContentResourceKind::Blob,"history-only-blob".into(),"allocated-by-fixture".into()),
        mapping(source,target,WorkspaceContentResourceKind::Document,"tagged-move".into(),"tagged-move".into()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,historical.to_string(),reused.to_string()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,active.to_string(),reused.to_string()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,sole.to_string(),copied.to_string()),
      ],None).await;
      let origin = batch.operation.id;
      operations.push(origin);
      let target_shared = batch.mappings.iter().find(|m|m.source.resource_id()=="shared-source-blob").unwrap().target.resource_id().to_string();
      let target_history = batch.mappings.iter().find(|m|m.source.resource_id()=="history-only-blob").unwrap().target.resource_id().to_string();
      let publisher = PgWorkspaceContentMovePublicationRepository::new(pool.clone(),storage.clone(), crate::helpers::database_starter_catalog());
      let result = publisher.publish_move(batch.clone(),"move-tag-assignment").await.expect("publish with shared and sole-usage tags");
      assert_eq!(result.status,WorkspaceContentOperationStatus::Succeeded);
      // Retaining the pre-commit caller record models a lost success ACK.
      assert_eq!(publisher.publish_move(batch,"move-tag-assignment").await.expect("receipt replay after lost ACK").id,origin);
      let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      use myoxus_application::database::{DatabaseServices, DatabaseLimits, DatabaseServiceDependencies};
      use myoxus_domain::database::DatabaseRowContentDocumentState;
      let databases = DatabaseServices::new(Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog())),
        doc_service.clone(), Arc::new(PermissionService::new(auth.clone())),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(), DatabaseServiceDependencies::disabled());
      let incoming = databases.editing.resolve_document_link(actor,source,moved).await.unwrap().unwrap();
      assert_eq!(incoming.state,DatabaseRowContentDocumentState::Available);
      assert_eq!(incoming.document_id,moved);
      assert_eq!(incoming.workspace_id,Some(target),"a retained incoming link follows the committed SQL identity");
      assert_eq!(databases.editing.resolve_content_document(actor,source,Some(moved)).await.unwrap().unwrap().state,
        DatabaseRowContentDocumentState::Redacted,"Row content ownership does not acquire lateral-link semantics");
      let denied = databases.editing.resolve_document_link(Uuid::new_v4(),source,moved).await.unwrap().unwrap();
      assert_eq!(denied.state,DatabaseRowContentDocumentState::Redacted);
      assert!(denied.external_id.is_none() && denied.workspace_id.is_none() && denied.title.is_none());
      assert_eq!(databases.editing.resolve_document_link(actor,source,independent).await.unwrap().unwrap().state,
        DatabaseRowContentDocumentState::Redacted,"an unrelated foreign SQL identity has no origin proof");
      let history = doc_service.history_entry(history_id).await.unwrap().unwrap();
      let asset_keys = |bytes:&[u8]| yjs::extract_portable_asset_references(bytes).unwrap().into_iter().map(|a|a.source_key).collect::<BTreeSet<_>>();
      assert_eq!(asset_keys(&history.snapshot),BTreeSet::from([target_shared.clone(),target_history.clone()]));
      assert_eq!(asset_keys(&versions.snapshot_for_version(named.id).await.unwrap().unwrap().1),asset_keys(&history.snapshot));
      assert_eq!(versions.get(named.id).await.unwrap().unwrap().content_hash,named.content_hash);
      assert_eq!(asset_keys(&versions.latest_snapshot_for_doc(moved).await.unwrap().unwrap()),asset_keys(&history.snapshot));
      assert_eq!(sqlx::query_scalar::<_,Vec<u8>>("SELECT snapshot FROM doc_histories WHERE id=$1").bind(history_id).fetch_one(&pool).await.unwrap(),historical_native);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT blob_size FROM workspace_storage_stats WHERE workspace_id=$1").bind(source).fetch_one(&pool).await.unwrap(),12);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT blob_size FROM workspace_storage_stats WHERE workspace_id=$1").bind(target).fetch_one(&pool).await.unwrap(),12);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_content_operation_redirects WHERE operation_id=$1 AND source_kind='blob'").bind(origin).fetch_one(&pool).await.unwrap(),0);
      for (scope,key,expected) in [(source,"shared-source-blob",b"asset".as_slice()),(target,target_shared.as_str(),b"asset".as_slice()),(source,"history-only-blob",b"history".as_slice()),(target,target_history.as_str(),b"history".as_slice())] {
        assert_eq!(storage.read_blob(&format!("{scope}/{key}")).await.unwrap().data.as_ref(),expected);
      }
      doc_service.rollback_to_history(moved,history_id).await.unwrap();
      assert_eq!(asset_keys(&doc_service.load_full_doc(target,moved).await.unwrap()),asset_keys(&history.snapshot));
      let classification: Vec<Uuid> = sqlx::query_scalar("SELECT tag_id FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2 ORDER BY position")
        .bind(target).bind(moved).fetch_all(&pool).await.unwrap();
      assert_eq!(classification,vec![reused,copied],"ordered many-to-one mapping deduplicates assignments");
      assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM workspace_tags t WHERE workspace_id=$1")
        .bind(source).fetch_one(&pool).await.unwrap(),source_catalog,"all source metadata survives, including the zero-use tag");
      assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT to_jsonb(t) FROM workspace_tags t WHERE id=$1")
        .bind(reused).fetch_one(&pool).await.unwrap(),reused_metadata,"target metadata wins without an update");
      assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT tag_id FROM workspace_tag_identities WHERE workspace_id=$1 AND external_id='historical-label'")
        .bind(source).fetch_one(&pool).await.unwrap(),historical);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_tags WHERE workspace_id=$1")
        .bind(target).fetch_one(&pool).await.unwrap(),2,"replay creates no extra catalog entries");
      let undo = prepared_move_batch(&pool, &repository,actor,target,source,vec![
        mapping(target,source,WorkspaceContentResourceKind::Blob,target_shared.clone(),"allocated-by-fixture".into()),
        mapping(target,source,WorkspaceContentResourceKind::Blob,target_history.clone(),"allocated-by-fixture".into()),
        mapping(target,source,WorkspaceContentResourceKind::Document,"tagged-move".into(),"tagged-move".into()),
        mapping(target,source,WorkspaceContentResourceKind::Tag,reused.to_string(),active.to_string()),
        mapping(target,source,WorkspaceContentResourceKind::Tag,copied.to_string(),sole.to_string()),
      ],Some(origin)).await;
      operations.push(undo.operation.id);
      let return_assets=undo.mappings.iter().filter(|m|m.source.kind()==WorkspaceContentResourceKind::Blob).map(|m|m.target.resource_id().to_string()).collect::<BTreeSet<_>>();
      publisher.publish_move(undo,"undo-tag-assignment").await.expect("restore exact receipt-bound source IDs");
      let returned_history=doc_service.history_entry(history_id).await.unwrap().unwrap();
      assert_eq!(asset_keys(&returned_history.snapshot),return_assets);
      assert_eq!(asset_keys(&doc_service.load_full_doc(source,moved).await.unwrap()),return_assets);
      doc_service.rollback_to_history(moved,history_id).await.unwrap();
      assert_eq!(asset_keys(&doc_service.load_full_doc(source,moved).await.unwrap()),return_assets,"successive restored projections remain mergeable");
      assert_eq!(sqlx::query_scalar::<_,Vec<u8>>("SELECT snapshot FROM doc_histories WHERE id=$1").bind(history_id).fetch_one(&pool).await.unwrap(),historical_native);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM blobs WHERE workspace_id=$1").bind(target).fetch_one(&pool).await.unwrap(),2,"Undo retains the departed target catalog");
      assert_eq!(storage.read_blob(&format!("{source}/shared-source-blob")).await.unwrap().data,Bytes::from_static(b"asset"));
      // An old history without a captured origin cannot adopt a same-key live asset.
      let unproved_id: i64 = sqlx::query_scalar("INSERT INTO doc_histories(doc_id,workspace_id,snapshot) VALUES($1,$2,$3) RETURNING id")
        .bind(moved).bind(source).bind(&historical_native).fetch_one(&pool).await.unwrap();
      let unproved = doc_service.history_entry(unproved_id).await.unwrap().unwrap();
      assert!(asset_keys(&unproved.snapshot).is_empty(), "unproved historical asset addresses stay unavailable");
      let body = |bytes: &[u8]| yjs::extract_blocks_from_yjs(bytes).unwrap().blocks.into_iter()
        .map(|b| (b.id, b.flavour, b.text, b.children_ids)).collect::<Vec<_>>();
      assert_eq!(body(&unproved.snapshot), body(&historical_native), "body and native identities remain readable");
      assert_eq!(sqlx::query_scalar::<_,Vec<u8>>("SELECT snapshot FROM doc_histories WHERE id=$1")
        .bind(unproved_id).fetch_one(&pool).await.unwrap(),historical_native);
      let mut cleanup = pool.begin().await.unwrap();
      assert!(!myoxus_infrastructure::blob::SqlxBlobStore::lock_unreferenced_import_object_cleanup_in_tx(
        &mut cleanup, &format!("{source}/shared-source-blob"), None).await.unwrap(), "legacy cleanup cannot adopt canonical source bytes");
      cleanup.rollback().await.unwrap();
      assert_eq!(storage.read_blob(&format!("{source}/shared-source-blob")).await.unwrap().data,Bytes::from_static(b"asset"));
      let returned: Vec<Uuid> = sqlx::query_scalar("SELECT tag_id FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2 ORDER BY position")
        .bind(source).bind(moved).fetch_all(&pool).await.unwrap();
      assert_eq!(returned,vec![historical,active,sole],"Undo is position lineage, not a global inverse");
      for (workspace,doc,expected) in [(source,retained,active),(target,independent,reused)] {
        assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT tag_id FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2")
          .bind(workspace).bind(doc).fetch_one(&pool).await.unwrap(),expected,"independent usages survive the counter-operation");
      }
      assert_eq!(sqlx::query_scalar::<_,serde_json::Value>("SELECT jsonb_agg(to_jsonb(t) ORDER BY id) FROM workspace_tags t WHERE workspace_id=$1")
        .bind(source).fetch_one(&pool).await.unwrap(),source_catalog);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_tags WHERE workspace_id=$1")
        .bind(target).fetch_one(&pool).await.unwrap(),2,"Undo never removes destination catalog entries");
      let returned_link = databases.editing.resolve_document_link(actor,target,moved).await.unwrap().unwrap();
      assert_eq!(returned_link.workspace_id,Some(source),"an old destination-qualified incoming link follows Undo");
      assert_eq!(returned_link.state,DatabaseRowContentDocumentState::Available);
      let mut next_mappings = return_assets.iter().map(|key|
        mapping(source,target,WorkspaceContentResourceKind::Blob,key.clone(),"allocated-by-fixture".into())
      ).collect::<Vec<_>>();
      next_mappings.extend([
        mapping(source,target,WorkspaceContentResourceKind::Document,"tagged-move".into(),"tagged-again".into()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,historical.to_string(),reused.to_string()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,active.to_string(),reused.to_string()),
        mapping(source,target,WorkspaceContentResourceKind::Tag,sole.to_string(),copied.to_string()),
      ]);
      let next = prepared_move_batch(&pool, &repository,actor,source,target,next_mappings,None).await;
      let next_id = next.operation.id;
      operations.push(next_id);
      publisher.publish_move(next,"move-after-undo").await.expect("depart the same live source address again");
      let departed_link = databases.editing.resolve_document_link(actor,source,moved).await.unwrap().unwrap();
      assert_eq!(departed_link.workspace_id,Some(target));
      assert_eq!(departed_link.external_id.as_deref(),Some("tagged-again"),"incoming links follow the next committed route without changing SQL identity");
      let hop: (Uuid,Uuid,String) = sqlx::query_as("SELECT operation_id,target_workspace_id,target_id FROM workspace_content_operation_redirects WHERE source_workspace_id=$1 AND source_kind='document' AND source_id='tagged-move'")
        .bind(source).fetch_one(&pool).await.unwrap();
      assert_eq!(hop,(next_id,target,"tagged-again".into()),"a new departure replaces the old hop, preventing an Undo redirect cycle");
      assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT id FROM docs WHERE workspace_id=$1 AND external_id='tagged-again'")
        .bind(target).fetch_one(&pool).await.unwrap(),moved,"the canonical redirected target retains its SQL identity");
      assert_eq!(sqlx::query_scalar::<_,Vec<u8>>("SELECT snapshot FROM doc_histories WHERE id=$1")
        .bind(history_id).fetch_one(&pool).await.unwrap(),historical_native,"a repeated departure preserves immutable history");
    }).catch_unwind().await;
    // Counter requests reference their origin with an immediate FK.
    for operation_id in operations.iter().rev() {
      sqlx::query("DELETE FROM workspace_content_operations WHERE id=$1")
        .bind(operation_id)
        .execute(&pool)
        .await
        .expect("clean counters before origins even after assertion failure");
    }
    helpers::cleanup_workspaces(&pool, &[source, target]).await;
    helpers::cleanup_users(&pool, &[actor]).await;
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id=ANY($1)")
        .bind([source, target])
        .fetch_one(&pool)
        .await
        .expect("verify exact fixture cleanup"),
      0,
    );
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}

#[test]
fn move_publication_preserves_identity_history_acl_and_rolls_back_conflicts() {
  helpers::block_on_large_stack(
    "move_publication_preserves_identity_history_acl_and_rolls_back_conflicts",
    || async {
      use futures_util::FutureExt;
      use std::panic::AssertUnwindSafe;

      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_publication_actor").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      seed_organizer_root(&pool, source_workspace_id, actor_id).await;
      seed_organizer_root(&pool, target_workspace_id, actor_id).await;
      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let storage_root = tempfile::tempdir().expect("temporary move storage");
      let storage = Arc::new(
        StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path"))
          .expect("move publication storage"),
      );
      let publisher = Arc::new(PgWorkspaceContentMovePublicationRepository::new(
        pool.clone(),
        storage.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let (external_id, _external_session) = helpers::seed_user(&pool, &auth, "xws_move_external").await;
      let (pending_id, _pending_session) = helpers::seed_user(&pool, &auth, "xws_move_pending").await;
      let mut fixture_operations = Vec::new();
      let mut fixture_users = vec![actor_id, external_id, pending_id];
      let result = AssertUnwindSafe(async {
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
         VALUES ($1, $2, 'External', 'Accepted', now()),
                ($1, $3, 'Reader', 'Pending', NULL)",
      )
      .bind(source_workspace_id)
      .bind(external_id)
      .bind(pending_id)
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query("UPDATE workspaces SET enable_sharing = true, public = true WHERE id = $1")
        .bind(target_workspace_id)
        .execute(&pool)
        .await
        .unwrap();

      async fn running_move(
        repository: &PgWorkspaceContentOperationRepository,
        mut record: WorkspaceContentOperationRecord,
        mappings: &[WorkspaceContentIdMapping],
        fixture_operations: &mut Vec<Uuid>,
      ) -> WorkspaceContentOperationRecord {
        record.kind = WorkspaceContentOperationKind::Move;
        let mut mappings = mappings.to_vec();
        if mappings.iter().any(|m| m.source.kind() == WorkspaceContentResourceKind::Document && m.source.resource_id() == "source-key") {
          let target = Uuid::new_v5(&record.id, format!("{}:{}:blob:attachment.bin:1", record.source_workspace_id, record.target_workspace_id.unwrap()).as_bytes()).to_string();
          mappings.push(WorkspaceContentIdMapping::new(resource(record.source_workspace_id, WorkspaceContentResourceKind::Blob, "attachment.bin"), resource(record.target_workspace_id.unwrap(), WorkspaceContentResourceKind::Blob, target)).unwrap());
        }
        fixture_operations.push(record.id);
        repository.create_or_get(record.clone()).await.expect("create Move");
        repository
          .store_request(
            record.id,
            &WorkspaceContentOperationRequest {
              kind: WorkspaceContentOperationKind::Move,
              source_workspace_id: record.source_workspace_id,
              target_workspace_id: record.target_workspace_id.expect("Move target workspace"),
              selection: WorkspaceContentOperationSelection::Resources {
                resources: mappings.iter().filter(|m| m.source.kind() == WorkspaceContentResourceKind::Document).map(|mapping| mapping.source.clone()).collect(),
              },
              copy_document_acl: false,
              extract_workspace_name: None, git_sync_choice: None,
              link_entry_id: None,
              link_parent_id: None,
              link_index: None,
            },
            None,
          )
          .await
          .expect("store Move execution request");
        repository
          .store_manifest(record.id, &record.manifest_hash, &mappings, &[])
          .await
          .expect("store Move manifest");
        record = repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Draft,
            WorkspaceContentOperationStatus::Previewed,
            None,
            None,
          )
          .await
          .expect("preview Move");
        repository
          .store_execution_memberships(record.id, &[])
          .await
          .expect("store empty Move membership plan");
        record = repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Previewed,
            WorkspaceContentOperationStatus::Queued,
            None,
            None,
          )
          .await
          .expect("queue Move");
        repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Queued,
            WorkspaceContentOperationStatus::Running,
            None,
            Some("move-publication-test"),
          )
          .await
          .expect("claim Move")
      }

      let doc_id = Uuid::new_v4();
      let comment_id = Uuid::new_v4();
      let attachment_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs
           (id, workspace_id, external_id, title, public_mode, created_by, updated_by)
         VALUES ($1, $2, 'source-key', 'Identity preserved', 'page', $3, $3)",
      )
      .bind(doc_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
         VALUES ($1, $2, $3, 1)",
      )
      .bind(doc_id)
      .bind(source_workspace_id)
      .bind(vec![0_u8, 0])
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO doc_histories (doc_id, workspace_id, snapshot)
         VALUES ($1, $2, $3)",
      )
      .bind(doc_id)
      .bind(source_workspace_id)
      .bind(vec![1_u8, 2])
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO comments (id, workspace_id, doc_id, author_id, body)
         VALUES ($1, $2, $3, $4, '{\"text\":\"keep\"}'::jsonb)",
      )
      .bind(comment_id)
      .bind(source_workspace_id)
      .bind(doc_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query(
        "INSERT INTO comment_attachments
           (id, workspace_id, doc_id, comment_id, storage_key, size_bytes, created_by)
         VALUES ($1, $2, $3, $4, 'attachment.bin', 2, $5)",
      )
      .bind(attachment_id)
      .bind(source_workspace_id)
      .bind(doc_id)
      .bind(comment_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query("INSERT INTO blobs(workspace_id,key,size,mime,status) VALUES($1,'attachment.bin',2,'application/octet-stream','completed')")
        .bind(source_workspace_id).execute(&pool).await.unwrap();
      storage.write_blob(BlobWriteRequest { key: format!("{source_workspace_id}/attachment.bin"), content_type: Some("application/octet-stream".into()), body: Bytes::from_static(b"ab") }).await.unwrap();
      sqlx::query(
        "INSERT INTO doc_user_permissions (user_id, doc_id, role)
         VALUES ($1, $2, 'Owner') ON CONFLICT DO NOTHING",
      )
      .bind(actor_id)
      .bind(doc_id)
      .execute(&pool)
      .await
      .unwrap();

      let sealed_pending=seed_pending_document_change(&pool,source_workspace_id,doc_id,actor_id).await;
      sqlx::query("UPDATE document_change_batches SET sealed_at=now() WHERE id=$1").bind(sealed_pending).execute(&pool).await.unwrap();
      let active_pending=seed_pending_document_change(&pool,source_workspace_id,doc_id,external_id).await;
      let mapping = WorkspaceContentIdMapping::new(
        resource(
          source_workspace_id,
          WorkspaceContentResourceKind::Document,
          "source-key",
        ),
        resource(
          target_workspace_id,
          WorkspaceContentResourceKind::Document,
          "source-key",
        ),
      )
      .unwrap();
      let running = running_move(
        &repository,
        operation(
          Uuid::new_v4(),
          Uuid::new_v4(),
          actor_id,
          source_workspace_id,
          target_workspace_id,
          &"f".repeat(64),
        ),
        std::slice::from_ref(&mapping),
        &mut fixture_operations,
      )
      .await;
      let recipient_snapshot = repository
        .recipient_snapshot(source_workspace_id, actor_id)
        .await
        .expect("snapshot accepted Move recipients");
      assert_eq!(recipient_snapshot.recipient_ids.len(), 2);
      assert!(recipient_snapshot.recipient_ids.contains(&actor_id));
      assert!(recipient_snapshot.recipient_ids.contains(&external_id));
      assert!(!recipient_snapshot.recipient_ids.contains(&pending_id));
      let recipient_intents = vec![
        recipient_intent(
          &running,
          &recipient_snapshot,
          actor_id,
          1,
          vec![WorkspaceContentResourceKind::Document],
        ),
        recipient_intent(&running, &recipient_snapshot, external_id, 0, Vec::new()),
      ];
      let batch = WorkspaceContentMovePublicationBatch {
        operation: running.clone(),
        mappings: repository.list_mappings(running.id).await.unwrap(),
        revision_manifest: repository
          .prepare_move_revision_manifest(&running, &repository.list_mappings(running.id).await.unwrap())
          .await
          .expect("prepare Move revision manifest"),
        organizer: None,
        recipient_intents: recipient_intents.clone(),
        extract_source_folder_id: None,
        staging_entries: Vec::new(),
      };
      sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(source_workspace_id)
        .bind(external_id)
        .execute(&pool)
        .await
        .expect("ordinary membership writes remain independent from a staged content operation");
      let stale_publication = publisher
        .publish_move(batch.clone(), "move-publication-stale-recipient-snapshot")
        .await
        .expect_err("publication must reject a changed recipient snapshot");
      assert_eq!(stale_publication.failure.code, WorkspaceContentErrorCode::MoveRecipientSnapshotChanged,
        "snapshot drift must fail at the publication boundary");
      assert_eq!(
        sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM docs WHERE id = $1")
          .bind(doc_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        source_workspace_id,
        "stale publication must not partially move canonical content"
      );
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
         VALUES ($1, $2, 'External', 'Accepted', now())",
      )
      .bind(source_workspace_id)
      .bind(external_id)
      .execute(&pool)
      .await
      .expect("restore the confirmed recipient snapshot");
      let successful_running = running_move(
        &repository,
        operation(
          Uuid::new_v4(),
          Uuid::new_v4(),
          actor_id,
          source_workspace_id,
          target_workspace_id,
          &"8".repeat(64),
        ),
        std::slice::from_ref(&mapping),
        &mut fixture_operations,
      )
      .await;
      let successful_recipient_snapshot = repository
        .recipient_snapshot(source_workspace_id, actor_id)
        .await
        .expect("snapshot successful Move recipients");
      let successful_intents = vec![
        recipient_intent(
          &successful_running,
          &successful_recipient_snapshot,
          actor_id,
          1,
          vec![WorkspaceContentResourceKind::Document],
        ),
        recipient_intent(
          &successful_running,
          &successful_recipient_snapshot,
          external_id,
          0,
          Vec::new(),
        ),
      ];
      let successful_batch = WorkspaceContentMovePublicationBatch {
        operation: successful_running.clone(),
        mappings: repository.list_mappings(successful_running.id).await.unwrap(),
        revision_manifest: repository
          .prepare_move_revision_manifest(&successful_running, &repository.list_mappings(successful_running.id).await.unwrap())
          .await
          .expect("prepare successful Move revision manifest"),
        organizer: None,
        recipient_intents: successful_intents,
        extract_source_folder_id: None,
        staging_entries: Vec::new(),
      };
      sqlx::query("INSERT INTO workspace_doc_view_daily (workspace_id, doc_id, date, total_views) VALUES ($1, $2::text, CURRENT_DATE, 4)")
        .bind(source_workspace_id).bind(doc_id).execute(&pool).await.expect("Move ignores post-snapshot views");
      // Publication uses the current target policy, even after its revision was captured.
      sqlx::query("UPDATE workspaces SET enable_sharing = false, public = false WHERE id = $1")
        .bind(target_workspace_id)
        .execute(&pool)
        .await
        .expect("reduce target sharing after preview");
      let move_service = WorkspaceContentMovePublicationService::new(
        repository.clone(),
        repository.clone(),
        Arc::new(PermissionService::new(auth.clone())),
        repository.clone(),
        repository.clone(),
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        publisher.clone(),
        "move-publication-test".to_string(),
      );
      // Revoke the actor's target write authority after durable admission.
      // The operation still moves live metadata/grants rather than restoring
      // its earlier manifest's ACL or generic metadata freshness.
      sqlx::query("UPDATE workspaces SET owner_user_id = $2, owner_principal_id = $2 WHERE id = $1")
        .bind(target_workspace_id)
        .bind(pending_id)
        .execute(&pool)
        .await
        .unwrap();
      sqlx::query("UPDATE workspace_memberships SET role = 'Reader' WHERE workspace_id = $1 AND user_id = $2")
        .bind(target_workspace_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .unwrap();
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at)
        VALUES ($1, $2, 'Owner', 'Accepted', now()) ON CONFLICT (workspace_id, user_id)
        DO UPDATE SET role = 'Owner', status = 'Accepted'",
      )
      .bind(target_workspace_id)
      .bind(pending_id)
      .execute(&pool)
      .await
      .unwrap();
      sqlx::query("UPDATE doc_user_permissions SET role = 'Reader' WHERE doc_id = $1 AND user_id = $2")
        .bind(doc_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .unwrap();
      sqlx::query("UPDATE docs SET default_role = 'None', updated_at = now() WHERE id = $1")
        .bind(doc_id)
        .execute(&pool)
        .await
        .unwrap();
      assert!(
        !PermissionService::new(auth.clone())
          .can(
            &myoxus_application::permission::WorkspaceResource {
              user_id: actor_id,
              workspace_id: target_workspace_id,
            },
            myoxus_domain::permission::WorkspaceAction::CreateDoc
          )
          .await
      );
      let published = move_service
        .execute(successful_running.clone())
        .await
        .expect("publish Move");
      assert_eq!(published.status, WorkspaceContentOperationStatus::Succeeded);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_change_batches WHERE doc_id=$1")
        .bind(doc_id).fetch_one(&pool).await.unwrap(),0,"Move suppresses active and sealed source windows");
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_change_batch_actors WHERE batch_id=ANY($1)")
        .bind([sealed_pending,active_pending]).fetch_one(&pool).await.unwrap(),0,"Move cascades transient actor facts");
      let replay_publisher = PgWorkspaceContentMovePublicationRepository::new(pool.clone(), storage, crate::helpers::database_starter_catalog());
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT total_views FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
        .bind(source_workspace_id).bind(doc_id).fetch_one(&pool).await.unwrap(), 4);
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
        .bind(target_workspace_id).bind(doc_id).fetch_one(&pool).await.unwrap(), 0, "Move starts fresh destination statistics");
      assert_eq!(
        replay_publisher
          .publish_move(successful_batch.clone(), "move-publication-replay")
          .await
          .expect("a fresh publication instance replays Move idempotently")
          .id,
        published.id
      );
      let recipients = sqlx::query(
        "SELECT recipient_id, resource_count, visible_resource_kinds
         FROM workspace_content_operation_recipient_outbox
         WHERE operation_id = $1 ORDER BY recipient_id",
      )
      .bind(published.id)
      .fetch_all(&pool)
      .await
      .unwrap();
      assert_eq!(recipients.len(), 2);
      let external = recipients
        .iter()
        .find(|row| row.get::<Uuid, _>("recipient_id") == external_id)
        .expect("external source member receives generic intent");
      assert_eq!(external.get::<i32, _>("resource_count"), 0);
      assert!(external.get::<Vec<String>, _>("visible_resource_kinds").is_empty());
      assert!(
        !recipients
          .iter()
          .any(|row| row.get::<Uuid, _>("recipient_id") == pending_id),
        "pending membership must not enter the publication snapshot"
      );
      let (later_id, _later_session) = helpers::seed_user(&pool, &auth, "xws_move_later_member").await;
      fixture_users.push(later_id);
      helpers::add_workspace_member(&pool, source_workspace_id, later_id).await;
      publisher
        .publish_move(successful_batch, "move-publication-after-membership-change")
        .await
        .expect("replay remains bound to the finalize recipient snapshot");
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM workspace_content_operation_recipient_outbox WHERE operation_id = $1",
        )
        .bind(published.id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        2,
        "members added after publication must not receive a retroactive intent"
      );
      let moved = sqlx::query("SELECT workspace_id, external_id, public_mode FROM docs WHERE id = $1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .unwrap();
      assert_eq!(moved.get::<Uuid, _>("workspace_id"), target_workspace_id);
      assert_eq!(moved.get::<String, _>("external_id"), "source-key");
      assert_eq!(
        moved.get::<Option<String>, _>("public_mode"),
        None,
        "a private target workspace must suspend the moved document selection atomically"
      );
      let target_root = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
        .load_full_doc(target_workspace_id, target_workspace_id)
        .await
        .expect("load target root after Move");
      assert!(
        yjs::extract_workspace_root_metadata(&target_root)
          .expect("decode target root after Move")
          .pages
          .iter()
          .any(|page| page.id == "source-key" && page.title.as_deref() == Some("Identity preserved")),
        "Move must publish the stable document identity into the target root page directory"
      );
      let update_count_before: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
        .bind(doc_id)
        .fetch_one(&pool)
        .await
        .expect("count updates before rejected old-workspace write");
      assert!(matches!(
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
          .push_update(source_workspace_id, doc_id, vec![8_u8, 8], 0, DocSpaceKind::Workspace,)
          .await,
        Err(AuthError::NotFound(_))
      ));
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
          .bind(doc_id)
          .fetch_one(&pool)
          .await
          .expect("count updates after rejected old-workspace write"),
        update_count_before,
        "a write authorized before Move must not append after ownership changed"
      );
      let stale_external_payload =
        yjs::markdown_to_yjs("Stale source", "Must not rematerialize").expect("create valid stale external update");
      let move_evidence = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      assert!(
        move_evidence
          .is_page_moved(source_workspace_id, &DocumentKey::parse("source-key").unwrap())
          .await
          .unwrap()
      );
      assert!(
        !move_evidence
          .is_page_moved(target_workspace_id, &DocumentKey::parse("source-key").unwrap())
          .await
          .unwrap()
      );
      assert!(
        !move_evidence
          .is_page_moved(source_workspace_id, &DocumentKey::parse("never-created").unwrap())
          .await
          .unwrap()
      );
      // Old deployed documents can have no registration receipt. Move's
      // publication still retires their source address transactionally.
      sqlx::query("DELETE FROM page_registration_evidence WHERE workspace_id = $1 AND external_id = 'source-key'")
        .bind(source_workspace_id)
        .execute(&pool)
        .await
        .expect("exercise legacy Move without a registration receipt");
      let permit = Arc::new(tokio::sync::Semaphore::new(1))
        .acquire_owned()
        .await
        .expect("acquire decoder permit");
      let (stale_external_payload, decoded) = yjs::decode_update_v1_guarded(stale_external_payload, permit)
        .await
        .expect("decode valid stale external update");
      assert!(matches!(
        SqlxDocStore::new(pool.clone())
          .push_update(DocUpdateWrite {
            sync_operation_id: Some(Uuid::new_v4()),
            connection_context: None,
            workspace_id: source_workspace_id,
            target: DocWriteTarget::External(DocumentKey::parse("source-key").expect("valid document key")),
            validated_external_update: Some(ValidatedExternalYjsUpdate::new(decoded, 1024 * 1024)),
            payload: stale_external_payload,
            space_kind: DocSpaceKind::Workspace,
            actor_user_id: Some(actor_id),
            client_format: None,
            client_capabilities: None,
            initial_provenance: None,
            word_doc_write_mode: WordDocWriteMode::BodyMutate,
            expected_revision: None,
          })
          .await,
        Err(AuthError::NotFound(_))
      ));
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM docs WHERE workspace_id = $1 AND external_id = 'source-key'",
        )
        .bind(source_workspace_id)
        .fetch_one(&pool)
        .await
        .expect("count stale source documents"),
        0,
        "a browser flush through the source workspace must not rematerialize a moved external key"
      );
      let source_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      // A historical redirect can outlive a legitimate return to the source workspace.
      let returned_id = Uuid::new_v4();
      sqlx::query("INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by) VALUES ($1, $2, 'returned-key', 'Returned page', $3, $3)")
        .bind(returned_id).bind(source_workspace_id).bind(actor_id)
        .execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO workspace_content_operation_redirects (operation_id, source_workspace_id, source_kind, source_id, target_workspace_id, target_kind, target_id) VALUES ($1, $2, 'document', 'returned-key', $3, 'document', 'returned-key')")
        .bind(published.id).bind(source_workspace_id).bind(target_workspace_id)
        .execute(&pool).await.unwrap();
      assert!(
        !source_service
          .is_page_moved(source_workspace_id, &DocumentKey::parse("returned-key").unwrap())
          .await
          .unwrap(),
        "a live returned document must shadow its historical redirect"
      );
      let source_root = source_service
        .load_full_doc(source_workspace_id, source_workspace_id)
        .await
        .unwrap();
      let late_entry = yjs::add_pages_to_root_doc(
        &[source_root],
        &[
          ("source-key".to_string(), "Identity preserved".to_string()),
          ("returned-key".to_string(), "Returned page".to_string()),
        ],
      )
      .unwrap();
      let permit = Arc::new(tokio::sync::Semaphore::new(1)).acquire_owned().await.unwrap();
      let (payload, decoded) = yjs::decode_update_v1_guarded(late_entry, permit).await.unwrap();
      SqlxDocStore::new(pool.clone())
        .push_update(DocUpdateWrite {
          sync_operation_id: Some(Uuid::new_v4()),
          connection_context: None,
          workspace_id: source_workspace_id,
          target: DocWriteTarget::External(DocumentKey::parse(source_workspace_id.to_string()).unwrap()),
          validated_external_update: Some(ValidatedExternalYjsUpdate::new(decoded, 1024 * 1024)),
          payload,
          space_kind: DocSpaceKind::Workspace,
          actor_user_id: Some(actor_id),
          client_format: None,
          client_capabilities: None,
          initial_provenance: None,
          word_doc_write_mode: WordDocWriteMode::BodyMutate,
          expected_revision: None,
        })
        .await
        .expect("late root delivery must reconcile against the existing Move redirect");
      assert!(
        !yjs::extract_workspace_root_metadata(
          &source_service
            .load_full_doc(source_workspace_id, source_workspace_id)
            .await
            .unwrap(),
        )
        .unwrap()
        .pages
        .iter()
        .any(|page| page.id == "source-key")
      );
      assert_eq!(
        source_service
          .load_full_doc(target_workspace_id, target_workspace_id)
          .await
          .unwrap(),
        target_root,
        "rejecting a late source entry must not alter the target root"
      );
      assert!(
        yjs::extract_workspace_root_metadata(
          &source_service
            .load_full_doc(source_workspace_id, source_workspace_id)
            .await
            .unwrap(),
        )
        .unwrap()
        .pages
        .iter()
        .any(|page| page.id == "returned-key"),
        "a historical Move redirect must not retire a currently owned page"
      );
      sqlx::query(
        "DELETE FROM workspace_content_operation_redirects WHERE operation_id = $1 AND source_id = 'returned-key'",
      )
      .bind(published.id)
      .execute(&pool)
      .await
      .unwrap();
      for table in ["doc_updates", "doc_histories", "comments", "comment_attachments"] {
        let count = sqlx::query_scalar::<_, i64>(sqlx::AssertSqlSafe(format!(
          "SELECT count(*) FROM {table} WHERE doc_id = $1 AND workspace_id = $2"
        )))
        .bind(doc_id)
        .bind(target_workspace_id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(count, 1, "{table} must follow the preserved document identity");
      }
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM doc_user_permissions WHERE doc_id = $1 AND user_id = $2",)
          .bind(doc_id)
          .bind(actor_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        1
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM workspace_content_operation_redirects
           WHERE operation_id = $1 AND source_id = 'source-key' AND target_id = 'source-key'
             AND source_workspace_id <> target_workspace_id",
        )
        .bind(published.id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );

      let (window_actor, _) = helpers::seed_user(&pool,&auth,"move-window-owner").await;
      fixture_users.push(window_actor);
      for workspace in [source_workspace_id,target_workspace_id] {
        sqlx::query("INSERT INTO workspace_memberships(workspace_id,user_id,role,status,joined_at) VALUES($1,$2,'Owner','Accepted',now())")
          .bind(workspace).bind(window_actor).execute(&pool).await.unwrap();
      }
      let window_doc=source_service.create_page_lifecycle(source_workspace_id,window_actor,Some("Window source".into()),None).await.unwrap().document;
      source_service.rename_page(source_workspace_id,window_doc.id,window_actor,"Source edit".into(),None).await.unwrap();
      // A title command opens a metadata window. Persist content through the
      // normal writer too, so Move/Undo exercise actual pending capture intent.
      let pending_delta=yjs::update_document_title(
        &source_service.load_full_doc(source_workspace_id,window_doc.id).await.unwrap(),
        "Pending title before Move").expect("edit the existing page without adding a second page block");
      source_service.push_update(source_workspace_id,window_doc.id,
        pending_delta,0,DocSpaceKind::Workspace)
        .await.expect("persist pending content before Move admission");
      sqlx::query("INSERT INTO document_workspace_settings(updated_at,versioning_updated_at,workspace_id,edit_capture_enabled,edit_capture_interval_ms) VALUES(NULL,now(),$1,false,1800000),(NULL,now(),$2,true,900000) ON CONFLICT (workspace_id) DO UPDATE SET edit_capture_enabled=EXCLUDED.edit_capture_enabled, edit_capture_interval_ms=EXCLUDED.edit_capture_interval_ms, versioning_updated_at=EXCLUDED.versioning_updated_at")
        .bind(target_workspace_id).bind(source_workspace_id).execute(&pool).await.unwrap();
      let mut move_origin=None;
      for (from,to,title) in [(source_workspace_id,target_workspace_id,"Target edit"),(target_workspace_id,source_workspace_id,"Returned edit")] {
        let mapping=WorkspaceContentIdMapping::new(resource(from,WorkspaceContentResourceKind::Document,&window_doc.external_id),resource(to,WorkspaceContentResourceKind::Document,&window_doc.external_id)).unwrap();
        let pending:Uuid=sqlx::query_scalar("SELECT id FROM document_change_batches WHERE doc_id=$1").bind(window_doc.id).fetch_one(&pool).await.unwrap();
        let moving=prepared_move_batch(&pool, &repository,window_actor,from,to,vec![mapping],move_origin).await;
        assert!(!moving.revision_manifest.documents[0].ownership_row_counts.contains_key("document_edit_capture_state"),
          "mutable intent must not add a requirement to already admitted manifests");
        // Mutable scheduling changes after admission must neither invalidate
        // that manifest nor be lost during Move/receipt-bound Undo.
        sqlx::query("UPDATE document_edit_capture_state SET retry_count=3,next_retry_at=now(),last_capture_at=now()-interval '1 hour' WHERE doc_id=$1")
          .bind(window_doc.id).execute(&pool).await.unwrap();
        fixture_operations.push(moving.operation.id);
        move_origin=Some(moving.operation.id);
        if to==target_workspace_id {
          let before:serde_json::Value=sqlx::query_scalar("SELECT to_jsonb(s) FROM document_edit_capture_state s WHERE doc_id=$1")
            .bind(window_doc.id).fetch_one(&pool).await.unwrap();
          let hook=format!("hist_rollback_{}",Uuid::new_v4().simple());
          // Root publication follows the document/intent transition. Fail there
          // to prove the rebind cannot escape the owning SQL transaction.
          sqlx::query(sqlx::AssertSqlSafe(format!("CREATE FUNCTION {hook}() RETURNS trigger LANGUAGE plpgsql AS $$ BEGIN RAISE EXCEPTION 'history rollback fixture'; END $$")))
            .execute(&pool).await.unwrap();
          sqlx::query(sqlx::AssertSqlSafe(format!("CREATE TRIGGER {hook} BEFORE INSERT ON doc_updates FOR EACH ROW WHEN (NEW.doc_id='{to}'::uuid) EXECUTE FUNCTION {hook}()")))
            .execute(&pool).await.unwrap();
          let failed=publisher.publish_move(moving.clone(),"move-capture-late-rollback").await;
          sqlx::query(sqlx::AssertSqlSafe(format!("DROP TRIGGER {hook} ON doc_updates"))).execute(&pool).await.expect("remove exact rollback trigger");
          sqlx::query(sqlx::AssertSqlSafe(format!("DROP FUNCTION {hook}()"))).execute(&pool).await.expect("remove exact rollback function");
          assert!(failed.is_err(),"late root publication must fail");
          let after:serde_json::Value=sqlx::query_scalar("SELECT to_jsonb(s) FROM document_edit_capture_state s WHERE doc_id=$1")
            .bind(window_doc.id).fetch_one(&pool).await.unwrap();
          assert_eq!(after,before,"late failure rolls back owner, schedule, acknowledgements and retry changes");
          assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT workspace_id FROM docs WHERE id=$1")
            .bind(window_doc.id).fetch_one(&pool).await.unwrap(),from);
        }
        publisher.publish_move(moving,"move-window-return").await.expect("canonical window document move");
        let intent=sqlx::query("SELECT * FROM document_edit_capture_state WHERE doc_id=$1").bind(window_doc.id).fetch_one(&pool).await.unwrap();
        assert_eq!(intent.get::<Uuid,_>("workspace_id"),to);
        assert_eq!(intent.get::<Option<bool>,_>("configured_enabled"),Some(to==source_workspace_id));
        assert_eq!(intent.get::<Option<i64>,_>("configured_interval_ms"),Some(if to==source_workspace_id {900000} else {1800000}));
        assert_eq!(intent.get::<i32,_>("retry_count"),0);
        assert!(intent.get::<Option<i64>,_>("last_captured_revision").is_none());
        assert!(intent.get::<Option<chrono::DateTime<Utc>>,_>("last_capture_at").is_some());
        assert_eq!(intent.get::<Option<chrono::DateTime<Utc>>,_>("due_at").is_some(),to==source_workspace_id);
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_edit_capture_state WHERE doc_id=$1")
          .bind(window_doc.id).fetch_one(&pool).await.unwrap(),1);
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_change_batches WHERE doc_id=$1")
          .bind(window_doc.id).fetch_one(&pool).await.unwrap(),0,"moving back cannot revive a pending source window");
        source_service.rename_page(to,window_doc.id,window_actor,title.into(),None).await.unwrap();
        let next:(Uuid,Uuid)=sqlx::query_as("SELECT id,workspace_id FROM document_change_batches WHERE doc_id=$1")
          .bind(window_doc.id).fetch_one(&pool).await.unwrap();
        assert_ne!(next.0,pending,"later edits open a fresh canonical window");
        assert_eq!(next.1,to);
      }

      let rollback_doc_id = Uuid::new_v4();
      let conflict_doc_id = Uuid::new_v4();
      for (id, workspace_id, external_id) in [
        (rollback_doc_id, source_workspace_id, "rollback-source"),
        (conflict_doc_id, target_workspace_id, "occupied-target"),
      ] {
        sqlx::query(
          "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
           VALUES ($1, $2, $3, 'Conflict fixture', $4, $4)",
        )
        .bind(id)
        .bind(workspace_id)
        .bind(external_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .unwrap();
      }
      sqlx::query("INSERT INTO document_edit_capture_state(workspace_id,doc_id,dirty_revision) VALUES($1,$2,1)")
        .bind(source_workspace_id).bind(rollback_doc_id).execute(&pool).await.unwrap();
      let rollback_mapping = WorkspaceContentIdMapping::new(
        resource(
          source_workspace_id,
          WorkspaceContentResourceKind::Document,
          "rollback-source",
        ),
        resource(
          target_workspace_id,
          WorkspaceContentResourceKind::Document,
          "occupied-target",
        ),
      )
      .unwrap();
      let rollback_running = running_move(
        &repository,
        operation(
          Uuid::new_v4(),
          Uuid::new_v4(),
          actor_id,
          source_workspace_id,
          target_workspace_id,
          &"9".repeat(64),
        ),
        std::slice::from_ref(&rollback_mapping),
        &mut fixture_operations,
      )
      .await;
      assert!(matches!(
        move_service.execute(rollback_running.clone()).await,
        Err(error) if error.failure.code == WorkspaceContentErrorCode::TargetDocumentKeyConflict
      ));
      assert_eq!(
        sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM docs WHERE id = $1")
          .bind(rollback_doc_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        source_workspace_id,
        "target conflict must leave the source owner unchanged"
      );
      assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT workspace_id FROM document_edit_capture_state WHERE doc_id=$1")
        .bind(rollback_doc_id).fetch_one(&pool).await.unwrap(),source_workspace_id,"rollback preserves the capture intent owner");

      }).catch_unwind().await;

      // Undo requests retain their origin receipt with ON DELETE RESTRICT.
      // Remove all fixture requests before deleting either side of that chain.
      sqlx::query("DELETE FROM workspace_content_operation_requests WHERE operation_id = ANY($1)")
        .bind(&fixture_operations)
        .execute(&pool)
        .await
        .expect("remove fixture Undo request edges");
      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind(&fixture_operations)
        .execute(&pool)
        .await
        .unwrap();
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &fixture_users).await;
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = ANY($1)")
          .bind([source_workspace_id, target_workspace_id])
          .fetch_one(&pool)
          .await
          .expect("verify fixture cleanup"),
        0
      );
      if let Err(panic) = result {
        std::panic::resume_unwind(panic);
      }
    },
  );
}

#[test]
fn ordinary_move_rejects_documents_with_active_git_sync_bindings_at_preflight_and_publication() {
  helpers::block_on_large_stack(
    "ordinary_move_rejects_documents_with_active_git_sync_bindings_at_preflight_and_publication",
    || async {
      use futures_util::FutureExt;
      use myoxus_domain::workspace_content_operation::WorkspaceContentBlocker;
      use myoxus_infrastructure::git_sync::SqlxGitSyncStore;

      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_move_git_guard").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let mut fixture_operations = Vec::new();
      let result = std::panic::AssertUnwindSafe(async {
        seed_organizer_root(&pool, source_workspace_id, actor_id).await;
        seed_organizer_root(&pool, target_workspace_id, actor_id).await;

        let doc_id = Uuid::new_v4();
        sqlx::query(
          "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
           VALUES ($1, $2, 'bound-doc', 'Bound doc', $3, $3)",
        )
        .bind(doc_id)
        .bind(source_workspace_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("seed bound document");
        sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 1)")
          .bind(doc_id)
          .bind(source_workspace_id)
          .bind(vec![0_u8, 0])
          .execute(&pool)
          .await
          .expect("seed bound doc update");
        sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Owner')")
          .bind(actor_id)
          .bind(doc_id)
          .execute(&pool)
          .await
          .expect("seed doc ACL");

        let profile_id = Uuid::new_v4();
        let binding_id = Uuid::new_v4();
        let sync_id = Uuid::new_v4();
        sqlx::query(
          "INSERT INTO git_sync_profiles
             (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
           VALUES ($1, $2, $3, $4, 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', true)",
        )
        .bind(profile_id)
        .bind(source_workspace_id)
        .bind(actor_id)
        .bind(format!("https://git.example.test/myoxus/{profile_id}.git"))
        .execute(&pool)
        .await
        .expect("seed source Git-Sync profile");
        sqlx::query(
          "INSERT INTO git_sync_document_bindings
             (id, profile_id, workspace_id, doc_id, sync_id, repo_path, content_hash, last_commit_oid,
              baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at, tombstone)
           VALUES ($1, $2, $3, $4, $5, 'content/bound-doc.md', 'hash-1', $6, 'hash-1', $6, now(), now(), false)",
        )
        .bind(binding_id)
        .bind(profile_id)
        .bind(source_workspace_id)
        .bind(doc_id)
        .bind(sync_id)
        .bind("a".repeat(40))
        .execute(&pool)
        .await
        .expect("seed active Git-Sync document binding");

        // 1. Preflight MUST flag GitSyncHandoffUnavailable for an ordinary Move.
        let doc_service = DocService::new(Arc::new(
          myoxus_infrastructure::doc::SqlxDocStore::new(pool.clone()),
        ));
        let graph_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service);
        let request = WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::Move,
          source_workspace_id,
          target_workspace_id,
          selection: WorkspaceContentOperationSelection::Resources {
            resources: vec![resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              "bound-doc",
            )],
          },
          copy_document_acl: false,
          extract_workspace_name: None,
          git_sync_choice: None,
          link_entry_id: None,
          link_parent_id: None,
          link_index: None,
        };
        let prepared = graph_source
          .prepare_with_origin(actor_id, Uuid::new_v4(), &request, Vec::new(), None)
          .await
          .expect("prepare ordinary Move graph");
        assert!(
          prepared
            .authorization_options
            .git_sync_blockers
            .contains(&WorkspaceContentBlocker::GitSyncHandoffUnavailable),
          "ordinary Move touching an active Git-Sync binding must report GitSyncHandoffUnavailable blocker, got: {:?}",
          prepared.authorization_options.git_sync_blockers
        );

        // 2. Publication guard MUST ALSO reject ordinary Move inside the SERIALIZABLE
        // transaction, leaving docs and git_sync_document_bindings completely untouched.
        let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
          pool.clone(),
          crate::helpers::database_starter_catalog(),
        ));
        let storage_root = tempfile::tempdir().expect("temporary Move storage");
        let storage = Arc::new(
          StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path")).expect("Move storage"),
        );
        let publisher = PgWorkspaceContentMovePublicationRepository::new(
          pool.clone(),
          storage,
          crate::helpers::database_starter_catalog(),
        );
        let mapping = WorkspaceContentIdMapping::new(
          resource(source_workspace_id, WorkspaceContentResourceKind::Document, "bound-doc"),
          resource(target_workspace_id, WorkspaceContentResourceKind::Document, "bound-doc"),
        )
        .unwrap();
        let batch = prepared_move_batch(
          &pool,
          &repository,
          actor_id,
          source_workspace_id,
          target_workspace_id,
          vec![mapping],
          None,
        )
        .await;
        fixture_operations.push(batch.operation.id);
        let pub_err = publisher
          .publish_move(batch, "ordinary-move-active-git-binding")
          .await
          .unwrap_err();
        assert_eq!(
          pub_err.failure.code,
          WorkspaceContentErrorCode::GitSyncHandoffUnavailable,
          "publication must reject ordinary Move with GitSyncHandoffUnavailable, got: {pub_err}"
        );

        // Ownership and source Git-Sync preflight remain 100% intact.
        let doc_ws: Uuid = sqlx::query_scalar("SELECT workspace_id FROM docs WHERE id = $1")
          .bind(doc_id)
          .fetch_one(&pool)
          .await
          .unwrap();
        assert_eq!(doc_ws, source_workspace_id);
        let binding_ws: Uuid = sqlx::query_scalar("SELECT workspace_id FROM git_sync_document_bindings WHERE id = $1")
          .bind(binding_id)
          .fetch_one(&pool)
          .await
          .unwrap();
        assert_eq!(binding_ws, source_workspace_id);
        let git_store = SqlxGitSyncStore::new(pool.clone());
        let profile = git_store.get_profile(profile_id).await.unwrap();
        git_store
          .assert_bound_documents_in_workspace(&profile)
          .await
          .expect("source Git-Sync profile remains consistent after rejected Move");
      })
      .catch_unwind()
      .await;

      sqlx::query("DELETE FROM workspace_content_operation_requests WHERE operation_id = ANY($1)")
        .bind(&fixture_operations)
        .execute(&pool)
        .await
        .expect("remove fixture Move requests");
      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind(&fixture_operations)
        .execute(&pool)
        .await
        .expect("remove fixture Move operations");
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id]).await;
      if let Err(panic) = result {
        std::panic::resume_unwind(panic);
      }
    },
  );
}
