// SPDX-License-Identifier: AGPL-3.0-or-later
//! Redirect resolution and linked-folder publication persistence tests.

use super::*;

#[test]
fn redirect_resolution_is_permission_checked_chain_bounded_and_cycle_safe() {
  helpers::block_on_large_stack(
    "redirect_resolution_is_permission_checked_chain_bounded_and_cycle_safe",
    || async {
      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_redirect_actor").await;
      let (outsider_id, _session) = helpers::seed_user(&pool, &auth, "xws_redirect_outsider").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let middle_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let source = resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Document,
        "original-key",
      );
      let middle = resource(
        middle_workspace_id,
        WorkspaceContentResourceKind::Document,
        "intermediate-key",
      );
      let target = resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Document,
        "current-key",
      );

      let target_doc_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
         VALUES ($1, $2, $3, 'Private redirect target', $4, $4)",
      )
      .bind(target_doc_id)
      .bind(target_workspace_id)
      .bind(target.resource_id())
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed redirect target");

      let first = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        middle_workspace_id,
        &"a".repeat(64),
      );
      let second = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        middle_workspace_id,
        target_workspace_id,
        &"b".repeat(64),
      );
      for record in [&first, &second] {
        repository
          .create_or_get(record.clone())
          .await
          .expect("persist redirect operation");
      }
      repository
        .insert_redirect(WorkspaceContentRedirect {
          operation_id: first.id,
          source: source.clone(),
          target: middle.clone(),
        })
        .await
        .expect("persist first redirect");
      repository
        .insert_redirect(WorkspaceContentRedirect {
          operation_id: second.id,
          source: middle.clone(),
          target: target.clone(),
        })
        .await
        .expect("persist second redirect");

      let doc = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      let service = WorkspaceContentRedirectService::new(
        Arc::new(PgWorkspaceContentRedirectRepository::new(pool.clone(), doc.clone())),
        Arc::new(PermissionService::new(auth.clone())),
        doc,
      );
      assert_eq!(
        service
          .resolve(actor_id, source.clone())
          .await
          .expect("authorized actor resolves current target"),
        target.clone()
      );
      assert_eq!(
        service
          .resolve(actor_id, target.clone())
          .await
          .expect("authorized actor resolves a canonical Organizer target"),
        target
      );
      assert!(
        matches!(
          service.resolve(outsider_id, source.clone()).await,
          Err(AuthError::NotFound(_))
        ),
        "an outsider must not learn whether the redirect or its target exists"
      );
      assert!(
        matches!(
          service.resolve(outsider_id, target.clone()).await,
          Err(AuthError::NotFound(_))
        ),
        "a canonical Organizer target must enforce the same neutral read check"
      );

      let copied_back_doc_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
         VALUES ($1, $2, $3, 'Copy returned to source', $4, $4)",
      )
      .bind(copied_back_doc_id)
      .bind(source_workspace_id)
      .bind(source.resource_id())
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("recreate the live source key after Move");
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status)
         VALUES ($1, $2, 'Reader', 'Accepted')",
      )
      .bind(target_workspace_id)
      .bind(outsider_id)
      .execute(&pool)
      .await
      .expect("allow reading only the historical redirect destination");
      assert_eq!(
        service.resolve(outsider_id, target.clone()).await.unwrap(),
        target,
        "the stale redirect destination is readable for the negative ACL case"
      );
      assert_eq!(
        service.resolve(actor_id, source.clone()).await.unwrap(),
        source,
        "the copy owns its live address, not the historical Move redirect"
      );
      assert!(
        matches!(
          service.resolve(outsider_id, source.clone()).await,
          Err(AuthError::NotFound(_))
        ),
        "a denied live resource must not fall through to an old redirect"
      );
      sqlx::query("DELETE FROM docs WHERE id = ANY($1)")
        .bind([copied_back_doc_id, target_doc_id])
        .execute(&pool)
        .await
        .expect("remove live endpoints before testing a redirect-only cycle");

      let cycle = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        target_workspace_id,
        source_workspace_id,
        &"c".repeat(64),
      );
      repository
        .create_or_get(cycle.clone())
        .await
        .expect("persist cycle fixture operation");
      repository
        .insert_redirect(WorkspaceContentRedirect {
          operation_id: cycle.id,
          source: target,
          target: source.clone(),
        })
        .await
        .expect("persist cycle fixture redirect");
      assert!(
        matches!(service.resolve(actor_id, source).await, Err(AuthError::NotFound(_))),
        "redirect cycles must fail with the same neutral contract"
      );

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind([first.id, second.id, cycle.id])
        .execute(&pool)
        .await
        .expect("delete redirect operations");
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, middle_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id, outsider_id]).await;
    },
  );
}

#[test]
fn linked_folder_projects_live_children_with_source_permissions() {
  use futures_util::FutureExt;
  use myoxus_application::workspace_content_operation::control::WorkspaceContentControlService;
  use myoxus_application::workspace_content_operation::worker::{
    WorkspaceContentWorkerEnvelope, WorkspaceContentWorkerPort, WorkspaceContentWorkerService,
  };
  use serde_json::json;

  helpers::block_on_large_stack("linked_folder_live_children", || async {
    let (_, pool, auth, state) = helpers::setup_app_with_state().await;
    let (owner, session) = helpers::seed_user(&pool, &auth, "folder-link-owner").await;
    let (viewer, viewer_session) = helpers::seed_user(&pool, &auth, "folder-link-viewer").await;
    let source = helpers::create_workspace(&pool, owner).await;
    let target = helpers::create_workspace(&pool, owner).await;
    let outcome = std::panic::AssertUnwindSafe(async {
      let docs = state.doc().clone();
      let permissions = state.permission_service();
      let repo = Arc::new(PgWorkspaceContentOperationRepository::new(
        pool.clone(),
        helpers::database_starter_catalog(),
      ));
      let control = WorkspaceContentControlService::new(
        repo.clone(),
        repo.clone(),
        repo.clone(),
        repo.clone(),
        Arc::new(PgWorkspaceContentGraphSource::new(pool.clone(), docs.clone())),
        Arc::new(WorkspaceContentAuthorizer::new(
          permissions.clone(),
          PgWorkspaceContentAuthorizationSource::new(pool.clone()),
        )),
        Arc::new(WorkspaceContentClusterCoordinator::new(
          repo.clone(),
          Arc::new(RecordingQueue {
            fail: false,
            wakes: Mutex::default(),
          }),
          None,
          None,
        )),
        repo.clone(),
        state.storage().clone(),
        state.audit_recorder().clone(),
      );
      let app =
        myoxus_api::build_router_for_integration_tests(state.with_workspace_content_control_service(Arc::new(control)));
      let worker = WorkspaceContentWorkerService::new(repo.clone(), Uuid::new_v4()).with_semantic_executor(
        WorkspaceContentOperationKind::Link,
        Arc::new(WorkspaceContentLinkExecutor::new(
          repo.clone(),
          repo.clone(),
          WorkspaceContentLinkService::new(docs.clone(), permissions),
          repo,
          Uuid::new_v4(),
        )),
      );
      let organizer = OrganizerService::new(docs);
      for (ws, id, parent) in [
        (source, "NetBox", None),
        (target, "Links", None),
        (source, "Plugins", Some("NetBox")),
      ] {
        organizer
          .create_folder(
            ws,
            CreateOrganizerFolder {
              id: id.into(),
              name: id.into(),
              parent_id: parent.map(String::from),
              index: None,
            },
          )
          .await
          .unwrap();
      }
      let doc = helpers::create_doc(&pool, source, owner).await;
      sqlx::query("UPDATE docs SET title='Host finden', external_id='host' WHERE id=$1")
        .bind(doc)
        .execute(&pool)
        .await
        .unwrap();
      let preview = helpers::gql(&app, session, json!({
            "query":"mutation($input:WorkspaceContentPreflightInput!){workspaceContentPreflight(input:$input){operation{id} revision resourceCount blockers}}",
            "variables":{"input":{"kind":"Link","idempotencyId":Uuid::new_v4(),"sourceWorkspaceId":source,"targetWorkspaceId":target,
              "resources":[{"id":"NetBox","kind":"Folder"}],"linkEntryId":"netbox-link","linkParentId":"Links","linkIndex":"a0"}}
          })).await;
      assert!(preview.get("errors").is_none(), "{preview}");
      let preview = &preview["data"]["workspaceContentPreflight"];
      assert_eq!(preview["resourceCount"], 1);
      assert_eq!(preview["blockers"], json!([]));
      let operation_id: Uuid = serde_json::from_value(preview["operation"]["id"].clone()).unwrap();
      organizer
        .create_link(
          source,
          CreateOrganizerLink {
            id: "doc-entry".into(),
            parent_id: "Plugins".into(),
            link_type: OrganizerLinkType::Doc,
            target_id: "host".into(),
            target_workspace_id: None,
            index: None,
          },
        )
        .await
        .unwrap();
      let executed = helpers::gql(
        &app,
        session,
        json!({
          "query":"mutation($input:WorkspaceContentExecuteInput!){executeWorkspaceContentOperation(input:$input){status}}",
          "variables":{"input":{"operationId":operation_id,"revision":preview["revision"],"confirmations":[]}}
        }),
      )
      .await;
      assert!(executed.get("errors").is_none(), "{executed}");
      let published = worker
        .execute(WorkspaceContentWorkerEnvelope { operation_id })
        .await
        .unwrap()
        .record;
      assert_eq!(
        published.status,
        WorkspaceContentOperationStatus::Succeeded,
        "{:?}",
        published.error
      );
      let destination = organizer.snapshot(target).await.unwrap();
      let placement = &destination.roots[0].children[0];
      assert_eq!(placement.row.row_type, "folder_link");
      assert_eq!(placement.row.target_workspace_id, Some(source));
      assert!(placement.children.is_empty());

      let read = |workspace, id| {
        json!({
          "query":"query($ws:UUID!, $id:String!){workspaceLinkedFolder(workspaceId:$ws,folderId:$id,includeChildren:true){name children{id name rowType workspaceId}}}",
          "variables":{"ws":workspace,"id":id}
        })
      };
      let root = helpers::gql(&app, session, read(source, "NetBox")).await;
      assert_eq!(root["data"]["workspaceLinkedFolder"]["children"][0]["name"], "Plugins");
      let nested = helpers::gql(&app, session, read(source, "Plugins")).await;
      assert_eq!(
        nested["data"]["workspaceLinkedFolder"]["children"],
        json!([{"id":"host","rowType":"doc","name":"Host finden","workspaceId":source}])
      );

      organizer
        .update_folder(
          source,
          "NetBox",
          myoxus_application::organizer::UpdateOrganizerFolder {
            name: Some("NetBox live".into()),
            parent_id: None,
            index: None,
          },
        )
        .await
        .unwrap();
      organizer
        .create_folder(
          source,
          CreateOrganizerFolder {
            id: "new".into(),
            name: "New after publication".into(),
            parent_id: Some("NetBox".into()),
            index: None,
          },
        )
        .await
        .unwrap();
      let changed = helpers::gql(&app, session, read(source, "NetBox")).await;
      assert_eq!(changed["data"]["workspaceLinkedFolder"]["name"], "NetBox live");
      assert!(
        changed["data"]["workspaceLinkedFolder"]["children"]
          .as_array()
          .unwrap()
          .iter()
          .any(|entry| entry["name"] == "New after publication")
      );
      helpers::add_workspace_member(&pool, target, viewer).await;
      let hidden = helpers::gql(&app, viewer_session, read(source, "NetBox")).await;
      let missing = helpers::gql(&app, session, read(source, "missing")).await;
      assert_eq!(hidden, missing);
      assert_eq!(hidden["data"]["workspaceLinkedFolder"], serde_json::Value::Null);
      sqlx::query(
        "INSERT INTO workspace_memberships(workspace_id,user_id,role,status) VALUES ($1,$2,'External','Accepted')",
      )
      .bind(source)
      .bind(viewer)
      .execute(&pool)
      .await
      .unwrap();
      let filtered = helpers::gql(&app, viewer_session, read(source, "Plugins")).await;
      assert_eq!(
        filtered["data"]["workspaceLinkedFolder"],
        json!({"name":"Plugins","children":[]})
      );
      organizer.delete_link(target, "netbox-link").await.unwrap();
      assert!(organizer.snapshot(target).await.unwrap().roots[0].children.is_empty());
      assert_eq!(helpers::gql(&app, session, read(source, "Plugins")).await, nested);
    }).catch_unwind().await;
    sqlx::query("DELETE FROM workspace_content_operations WHERE source_workspace_id=$1")
      .bind(source)
      .execute(&pool)
      .await
      .unwrap();
    helpers::cleanup_workspaces(&pool, &[source, target]).await;
    helpers::cleanup_users(&pool, &[owner, viewer]).await;
    if let Err(error) = outcome {
      std::panic::resume_unwind(error);
    }
  });
}

#[test]
fn link_publication_is_atomic_and_replayable() {
  helpers::block_on_large_stack("link_publication_is_atomic_and_replayable", || async {
    let (_app, pool, auth) = helpers::setup_app().await;
    let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_link_intent_actor").await;
    let (link_member_id, _session) = helpers::seed_user(&pool, &auth, "xws_link_current_rights_actor").await;
    let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    use futures_util::FutureExt;
    let outcome = std::panic::AssertUnwindSafe(async {
      sqlx::query(
        "INSERT INTO workspace_memberships (workspace_id, user_id, role, status)
       VALUES ($1, $3, 'Admin', 'Accepted'), ($2, $3, 'Admin', 'Accepted')",
      )
      .bind(source_workspace_id)
      .bind(target_workspace_id)
      .bind(link_member_id)
      .execute(&pool)
      .await
      .expect("seed Link current-rights memberships");
      let source_doc_id = Uuid::new_v4();
      let source_external_id = Uuid::new_v4().to_string();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, 'Link source', $4, $4)",
      )
      .bind(source_doc_id)
      .bind(source_workspace_id)
      .bind(&source_external_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed Link source document");
      sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $2, $3, 7)")
        .bind(source_doc_id)
        .bind(source_workspace_id)
        .bind(yjs::create_initial_workspace_doc("Link source"))
        .execute(&pool)
        .await
        .expect("seed Link source history for compaction");
      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let organizer_service = OrganizerService::new(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
      let parent_id = Uuid::new_v4().to_string();
      organizer_service
        .create_folder(
          target_workspace_id,
          CreateOrganizerFolder {
            id: parent_id.clone(),
            parent_id: None,
            name: "Linked content".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create Link target folder");
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, '', $4, $4)",
      )
      .bind(Uuid::new_v4())
      .bind(target_workspace_id)
      .bind(Uuid::new_v4().to_string())
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed a valid untitled target document");
      let graph_source =
        PgWorkspaceContentGraphSource::new(pool.clone(), DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
      let request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Link,
        source_workspace_id,
        target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources {
          resources: vec![resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            source_external_id.clone(),
          )],
        },
        copy_document_acl: false,
        extract_workspace_name: None, git_sync_choice: None,
        link_entry_id: Some(Uuid::new_v4().to_string()),
        link_parent_id: Some(parent_id.clone()),
        link_index: Some("a1".to_string()),
      };
      let prepared = graph_source
        .prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new())
        .await
        .expect("prepare the persistence-backed Link graph");
      let graph = WorkspaceContentGraphBuilder
        .build(prepared.input)
        .expect("the live document relation inventory remains classified");
      assert_eq!(graph.kind, WorkspaceContentOperationKind::Link);
      assert_eq!(graph.resources.len(), 1);
      let database_id = Uuid::new_v4();
      sqlx::query("INSERT INTO workspace_databases (id, workspace_id, title, created_by) VALUES ($1, $2, 'Populated Link root', $3)")
        .bind(database_id).bind(source_workspace_id).bind(actor_id)
        .execute(&pool).await.expect("seed selected Database");
      sqlx::query("INSERT INTO workspace_database_rows (id, database_id, doc_id, position, title) VALUES ($1, $2, $3, 0, 'Owned row')")
        .bind(Uuid::new_v4()).bind(database_id).bind(source_doc_id)
        .execute(&pool).await.expect("seed a real owned row document");
      let database_root = resource(source_workspace_id, WorkspaceContentResourceKind::Database, database_id.to_string());
      let database_request = WorkspaceContentOperationRequest {
        selection: WorkspaceContentOperationSelection::Resources { resources: vec![database_root.clone()] },
        ..request.clone()
      };
      let database_prepared = graph_source.prepare(Uuid::nil(), Uuid::nil(), &database_request, Vec::new()).await.expect("Link reads only its selected Database");
      assert!(database_prepared.input.references.is_empty());
      assert!(database_prepared.input.target_definitions.is_empty());
      assert!(database_prepared.input.target_resource_ids.is_empty());
      let database_graph = WorkspaceContentGraphBuilder.build(database_prepared.input).unwrap();
      assert_eq!(database_graph.resources.len(), 1, "owned row documents do not enter Link");
      assert_eq!(database_graph.mappings[0].mapping.source, database_root);
      assert_eq!(database_graph.mappings[0].mapping.target, database_root);
      for (kind, id, cause) in [
        (WorkspaceContentResourceKind::Database, Uuid::new_v4().to_string(), WorkspaceContentErrorCode::SourceDatabaseMissing),
        (WorkspaceContentResourceKind::Folder, parent_id.clone(), WorkspaceContentErrorCode::SourceRootMissing),
        (WorkspaceContentResourceKind::Blob, "unrelated-blob".into(), WorkspaceContentErrorCode::SelectedResourceUnsupported),
      ] {
        let invalid = WorkspaceContentOperationRequest {
          selection: WorkspaceContentOperationSelection::Resources { resources: vec![resource(source_workspace_id, kind, id)] },
          ..request.clone()
        };
        assert!(matches!(graph_source.prepare(Uuid::nil(), Uuid::nil(), &invalid, Vec::new()).await,
          Err(AuthError::NotFound(code) | AuthError::InvalidInput(code)) if code == cause.as_str()));
      }
      DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
        .with_compaction_thresholds(1, 1)
        .compaction
        .maybe_compact(source_workspace_id, source_doc_id)
        .await
        .expect("compact the unchanged source history");
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
          .bind(source_doc_id)
          .fetch_one(&pool)
          .await
          .expect("read remaining source updates"),
        0,
        "fixture must really compact the update tail",
      );
      let compacted = graph_source
        .prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new())
        .await
        .expect("rebuild compacted preflight");
      assert_eq!(
        WorkspaceContentGraphBuilder
          .build(compacted.input)
          .expect("compacted graph")
          .revision,
        graph.revision,
        "storage compaction must not invalidate an unchanged Link/Copy content graph",
      );
      let mut record = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"f".repeat(64),
      );
      record.kind = WorkspaceContentOperationKind::Link;
      repository
        .create_or_get(record.clone())
        .await
        .expect("create Link operation");
      let target = resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Document,
        source_external_id,
      );
      repository
        .store_manifest(
          record.id,
          &record.manifest_hash,
          &[WorkspaceContentIdMapping::new(target.clone(), target.clone()).expect("valid Link identity mapping")],
          &[],
        )
        .await
        .expect("persist the identity-preserving Link manifest");
      let intent = WorkspaceContentLinkIntent {
        operation_id: record.id,
        entry_id: Uuid::new_v4().to_string(),
        parent_id,
        index: "a1".to_string(),
        organizer_revision: organizer_service
          .snapshot(target_workspace_id)
          .await
          .expect("snapshot Link organizer")
          .content_revision(),
        target: target.clone(),
      };
      repository.store_request(record.id, &WorkspaceContentOperationRequest {
        selection: WorkspaceContentOperationSelection::Resources { resources: vec![target.clone()] },
        link_entry_id: Some(intent.entry_id.clone()),
        link_parent_id: Some(intent.parent_id.clone()),
        link_index: Some(intent.index.clone()),
        ..request.clone()
      }, None).await.expect("persist the exact admitted root");
      assert!(matches!(repository.store_link_intent(WorkspaceContentLinkIntent {
        target: resource(target_workspace_id, WorkspaceContentResourceKind::Document, "wrong-source"),
        ..intent.clone()
      }).await, Err(AuthError::InvalidInput(code)) if code == WorkspaceContentErrorCode::MappingPlanInvalid.as_str()));
      assert_eq!(repository.get_link_intent(record.id).await.unwrap(), None);
      assert!(repository.store_link_intent(intent.clone()).await.unwrap());
      assert!(!repository.store_link_intent(intent.clone()).await.unwrap());
      assert_eq!(
        repository.get_link_intent(record.id).await.unwrap(),
        Some(intent.clone())
      );
      assert!(
        is_invalid_input(
          repository
            .store_link_intent(WorkspaceContentLinkIntent {
              entry_id: Uuid::new_v4().to_string(),
              ..intent.clone()
            })
            .await
        ),
        "an operation cannot be rebound to another organizer placement"
      );

      {
        use myoxus_application::organizer::OrganizerDocumentPort;
        use yrs::updates::decoder::Decode;
        use yrs::{Doc, Map, ReadTxn, StateVector, Transact, Update};
        let port = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
        let payload = port.load_organizer_document(target_workspace_id).await.unwrap();
        let state = Doc::new();
        state
          .transact_mut()
          .apply_update(Update::decode_v1(&payload).unwrap())
          .unwrap();
        let vector = state.transact().state_vector();
        state
          .get_or_insert_map("myoxus$mcp_folder_index")
          .insert(&mut state.transact_mut(), "$$DELETED", true);
        let update = state.transact().encode_state_as_update_v1(&vector);
        assert!(!update.is_empty());
        port
          .persist_organizer_update(target_workspace_id, update)
          .await
          .unwrap();
        let current = organizer_service.snapshot(target_workspace_id).await.unwrap();
        assert_eq!(
          current.content_revision(),
          intent.organizer_revision,
          "client bookkeeping must not invalidate a confirmed Link placement"
        );
        assert_ne!(StateVector::default(), state.transact().state_vector());
      }

      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Draft,
          WorkspaceContentOperationStatus::Previewed,
          None,
          None,
        )
        .await
        .unwrap();
      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Previewed,
          WorkspaceContentOperationStatus::Queued,
          None,
          None,
        )
        .await
        .unwrap();
      let running = repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Queued,
          WorkspaceContentOperationStatus::Running,
          None,
          Some("link-worker"),
        )
        .await
        .expect("claim Link operation");
      let projection = organizer_service
        .project_operation_link(
          target_workspace_id,
          CreateOrganizerLink {
            id: intent.entry_id.clone(),
            parent_id: intent.parent_id.clone(),
            link_type: OrganizerLinkType::Doc,
            target_id: intent.target.resource_id().to_string(),
            target_workspace_id: Some(intent.target.workspace_id()),
            index: Some(intent.index.clone()),
          },
        )
        .await
        .expect("project Link organizer update");
      assert_eq!(projection.revision, intent.organizer_revision);
      let batch = WorkspaceContentLinkPublicationBatch {
        operation: running,
        intent: intent.clone(),
        organizer: projection,
      };
      let mut old = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"b".repeat(64));
      old.kind = WorkspaceContentOperationKind::Link;
      repository.create_or_get(old.clone()).await.expect("seed an older wrong-root Link");
      let old_intent = WorkspaceContentLinkIntent {
        operation_id: old.id,
        entry_id: Uuid::new_v4().to_string(),
        ..intent.clone()
      };
      repository.store_request(old.id, &WorkspaceContentOperationRequest {
        link_entry_id: Some(old_intent.entry_id.clone()),
        ..database_request.clone()
      }, None).await.expect("the selected root was a populated Database");
      repository.store_link_intent(old_intent.clone()).await.expect("older producer picked its row Document");
      let old = running_link(&repository, old).await;
      let old_projection = organizer_service.project_operation_link(target_workspace_id, CreateOrganizerLink {
        id: old_intent.entry_id.clone(), parent_id: old_intent.parent_id.clone(),
        link_type: OrganizerLinkType::Doc, target_id: old_intent.target.resource_id().into(),
        target_workspace_id: Some(old_intent.target.workspace_id()), index: Some(old_intent.index.clone()),
      }).await.expect("prepare an unpublished older projection");
      assert!(matches!(repository.publish_link(WorkspaceContentLinkPublicationBatch {
        operation: old.clone(), intent: old_intent, organizer: old_projection,
      }, "link-old-root").await, Err(AuthError::InvalidInput(code)) if code == WorkspaceContentErrorCode::RequestInvalid.as_str()));
      assert_eq!(organizer_service.snapshot(target_workspace_id).await.unwrap().content_revision(), intent.organizer_revision,
        "wrong-root admission cannot partially publish placement");
      sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1").bind(old.id)
        .execute(&pool).await.expect("clean older Link fixture");
      let succeeded = repository
        .publish_link(batch.clone(), "link-worker")
        .await
        .expect("atomically publish and complete Link");
      assert_eq!(succeeded.status, WorkspaceContentOperationStatus::Succeeded);
      let replay_repository = PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      assert_eq!(
        replay_repository
          .publish_link(batch, "link-worker-replay")
          .await
          .expect("a fresh repository instance replays Link idempotently")
          .id,
        succeeded.id
      );
      let snapshot = organizer_service
        .snapshot(target_workspace_id)
        .await
        .expect("load published organizer");
      assert_eq!(snapshot.roots[0].children.len(), 1);
      assert_eq!(snapshot.roots[0].children[0].row.id, intent.entry_id);
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM workspace_content_publications WHERE kind='link' AND operation_id = $1",
        )
        .bind(record.id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM outbox_events
           WHERE aggregate_type = 'workspace_content_operation'
             AND aggregate_id = $1 AND event_type = 'workspace_content_published'",
        )
        .bind(record.id.to_string())
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );

      async fn running_link(
        repository: &PgWorkspaceContentOperationRepository,
        mut record: WorkspaceContentOperationRecord,
      ) -> WorkspaceContentOperationRecord {
        for (from, to) in [
          (
            WorkspaceContentOperationStatus::Draft,
            WorkspaceContentOperationStatus::Previewed,
          ),
          (
            WorkspaceContentOperationStatus::Previewed,
            WorkspaceContentOperationStatus::Queued,
          ),
          (
            WorkspaceContentOperationStatus::Queued,
            WorkspaceContentOperationStatus::Running,
          ),
        ] {
          record = repository
            .transition(record.id, from, to, None, Some("link-revalidation-test"))
            .await
            .expect("advance stale Link");
        }
        record
      }

      let link_service = WorkspaceContentLinkService::new(
        DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))),
        Arc::new(PermissionService::new(auth.clone())),
      );
      let executor = WorkspaceContentLinkExecutor::new(
        repository.clone(),
        repository.clone(),
        link_service,
        repository.clone(),
        Uuid::new_v4(),
      );
      // A coherent old admitted Collection intent must be readable but never executable.
      let mut legacy = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"c".repeat(64),
      );
      legacy.kind = WorkspaceContentOperationKind::Link;
      repository.create_or_get(legacy.clone()).await.unwrap();
      let legacy_target = resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Collection,
        "legacy-collection",
      );
      repository
        .store_manifest(
          legacy.id,
          &legacy.manifest_hash,
          &[WorkspaceContentIdMapping::new(legacy_target.clone(), legacy_target.clone()).unwrap()],
          &[],
        )
        .await
        .unwrap();
      let before_legacy = organizer_service.snapshot(target_workspace_id).await.unwrap();
      let legacy_intent = WorkspaceContentLinkIntent {
        operation_id: legacy.id,
        entry_id: Uuid::new_v4().to_string(),
        parent_id: intent.parent_id.clone(),
        index: "a2".into(),
        organizer_revision: before_legacy.content_revision(),
        target: legacy_target,
      };
      repository.store_link_intent(legacy_intent.clone()).await.unwrap();
      let legacy = running_link(&repository, legacy).await;
      let legacy_projection = organizer_service
        .project_operation_link(
          target_workspace_id,
          CreateOrganizerLink {
            id: legacy_intent.entry_id.clone(),
            parent_id: legacy_intent.parent_id.clone(),
            index: Some(legacy_intent.index.clone()),
            link_type: OrganizerLinkType::Collection,
            target_id: legacy_intent.target.resource_id().into(),
            target_workspace_id: Some(source_workspace_id),
          },
        )
        .await
        .unwrap();
      assert!(matches!(repository.publish_link(WorkspaceContentLinkPublicationBatch {
        operation: legacy.clone(), intent: legacy_intent.clone(), organizer: legacy_projection,
      }, "legacy-collection-link").await,
        Err(AuthError::InvalidInput(code)) if code == WorkspaceContentErrorCode::SelectedResourceUnsupported.as_str()));
      let rejected = executor
        .execute(legacy.clone())
        .await
        .expect("historical Link fails precisely before effects");
      assert_eq!(rejected.status, WorkspaceContentOperationStatus::Failed);
      assert_eq!(
        rejected
          .error
          .as_ref()
          .map(|error| (error.code, error.phase.as_deref())),
        Some((
          WorkspaceContentErrorCode::SelectedResourceUnsupported,
          Some("link_projection")
        ))
      );
      assert_eq!(
        organizer_service.snapshot(target_workspace_id).await.unwrap(),
        before_legacy
      );
      assert_eq!(
        repository.get_link_intent(legacy.id).await.unwrap(),
        Some(legacy_intent)
      );

      let mut revoked = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        link_member_id,
        source_workspace_id,
        target_workspace_id,
        &"1".repeat(64),
      );
      revoked.kind = WorkspaceContentOperationKind::Link;
      repository
        .create_or_get(revoked.clone())
        .await
        .expect("create permission-revalidation Link");
      let revoked_intent = WorkspaceContentLinkIntent {
        operation_id: revoked.id,
        entry_id: Uuid::new_v4().to_string(),
        parent_id: intent.parent_id.clone(),
        index: "a2".to_string(),
        organizer_revision: organizer_service
          .snapshot(target_workspace_id)
          .await
          .unwrap()
          .content_revision(),
        target: target.clone(),
      };
      repository
        .store_link_intent(revoked_intent.clone())
        .await
        .expect("store permission-revalidation Link intent");
      let revoked = running_link(&repository, revoked).await;
      sqlx::query(
        "UPDATE workspace_memberships SET status = 'Revoked'
       WHERE workspace_id = $1 AND user_id = $2",
      )
      .bind(source_workspace_id)
      .bind(link_member_id)
      .execute(&pool)
      .await
      .expect("revoke Link source permission after intent");
      let revoked = executor.execute(revoked).await.expect("terminalize stale Link");
      assert_eq!(revoked.status, WorkspaceContentOperationStatus::Failed);
      assert_eq!(
        revoked.error.as_ref().map(|error| error.code),
        Some(myoxus_domain::workspace_content_operation::WorkspaceContentErrorCode::LinkTargetUnavailable)
      );

      sqlx::query(
        "UPDATE workspace_memberships SET status = 'Accepted'
       WHERE workspace_id = $1 AND user_id = $2",
      )
      .bind(source_workspace_id)
      .bind(link_member_id)
      .execute(&pool)
      .await
      .expect("restore Link source permission");
      let stale_document_id = Uuid::new_v4();
      let stale_document_key = Uuid::new_v4().to_string();
      sqlx::query("INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by) VALUES ($1, $2, $3, 'Independent revision target', $4, $4)")
        .bind(stale_document_id).bind(source_workspace_id).bind(&stale_document_key).bind(actor_id)
        .execute(&pool).await.expect("stale-revision case has no preexisting duplicate placement");
      let mut organizer_stale = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        link_member_id,
        source_workspace_id,
        target_workspace_id,
        &"2".repeat(64),
      );
      organizer_stale.kind = WorkspaceContentOperationKind::Link;
      repository
        .create_or_get(organizer_stale.clone())
        .await
        .expect("create organizer-revalidation Link");
      let organizer_stale_intent = WorkspaceContentLinkIntent {
        operation_id: organizer_stale.id,
        entry_id: Uuid::new_v4().to_string(),
        parent_id: intent.parent_id.clone(),
        index: "a3".to_string(),
        organizer_revision: organizer_service
          .snapshot(target_workspace_id)
          .await
          .unwrap()
          .content_revision(),
        target: resource(source_workspace_id, WorkspaceContentResourceKind::Document, stale_document_key),
      };
      repository
        .store_link_intent(organizer_stale_intent.clone())
        .await
        .expect("store organizer-revalidation Link intent");
      let organizer_stale = running_link(&repository, organizer_stale).await;
      organizer_service
        .create_folder(
          target_workspace_id,
          CreateOrganizerFolder {
            id: Uuid::new_v4().to_string(),
            parent_id: None,
            name: "Concurrent organizer change".to_string(),
            index: Some("a1".to_string()),
          },
        )
        .await
        .expect("change Organizer after Link intent");
      let organizer_stale = executor
        .execute(organizer_stale)
        .await
        .expect("terminalize organizer-stale Link");
      assert_eq!(organizer_stale.status, WorkspaceContentOperationStatus::Failed);
      assert_eq!(
        organizer_stale.error.as_ref().map(|error| error.code),
        Some(myoxus_domain::workspace_content_operation::WorkspaceContentErrorCode::LinkOrganizerChanged)
      );
      let snapshot = organizer_service.snapshot(target_workspace_id).await.unwrap();
      let rows = snapshot
        .roots
        .iter()
        .flat_map(|root| std::iter::once(&root.row).chain(root.children.iter().map(|child| &child.row)))
        .collect::<Vec<_>>();
      assert!(
        !rows
          .iter()
          .any(|row| { row.id == revoked_intent.entry_id || row.id == organizer_stale_intent.entry_id })
      );

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind([record.id, revoked.id, organizer_stale.id])
        .execute(&pool)
        .await
        .expect("delete Link operations");
    })
    .catch_unwind()
    .await;
    sqlx::query("DELETE FROM workspace_content_operations WHERE source_workspace_id = $1 OR target_workspace_id = $2")
      .bind(source_workspace_id)
      .bind(target_workspace_id)
      .execute(&pool)
      .await
      .expect("clean exact publication fixtures after assertions");
    helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
    helpers::cleanup_users(&pool, &[actor_id, link_member_id]).await;
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}
