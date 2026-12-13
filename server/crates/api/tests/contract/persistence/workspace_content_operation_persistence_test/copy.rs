// SPDX-License-Identifier: AGPL-3.0-or-later
//! Copy publication persistence tests.

use super::*;

#[test]
fn copy_publication_is_atomic_private_and_idempotent() {
  helpers::block_on_large_stack("copy_publication_is_atomic_private_and_idempotent", || async {
    let (app, pool, auth) = helpers::setup_app().await;
    let (actor_id, session) = helpers::seed_user(&pool, &auth, "xws_copy_publication_actor").await;
    let (source_reader_id, _source_reader_session) =
      helpers::seed_user(&pool, &auth, "xws_copy_publication_source_reader").await;
    let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
    use futures_util::FutureExt;
    let outcome = std::panic::AssertUnwindSafe(async {
      seed_organizer_root(&pool, target_workspace_id, actor_id).await;
      seed_organizer_root(&pool, source_workspace_id, actor_id).await;
      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let storage_root = tempfile::tempdir().expect("temporary publication storage");
      let storage = Arc::new(
        StorageAdapter::new_fs(
          storage_root
            .path()
            .to_str()
            .expect("temporary storage path is valid UTF-8"),
        )
        .expect("publication storage"),
      );
      let publisher = Arc::new(PgWorkspaceContentCopyPublicationRepository::new(pool.clone(), storage.clone(), crate::helpers::database_starter_catalog()));

      async fn running_copy(
        repository: &PgWorkspaceContentOperationRepository,
        mut record: WorkspaceContentOperationRecord,
        mappings: Vec<WorkspaceContentIdMapping>,
        stage_placeholders: bool,
      ) -> (WorkspaceContentOperationRecord, Vec<WorkspaceContentStagingEntry>) {
        repository
          .create_or_get(record.clone())
          .await
          .expect("create Copy operation");
        store_operation_request(repository, &record, &mappings, None).await;
        let entries = mappings
          .iter().filter(|_| stage_placeholders).map(|mapping| mapping.target.clone()).collect::<BTreeSet<_>>()
          .into_iter()
          .enumerate()
          .map(|(index, target)| {
            WorkspaceContentStagingEntry::new(
              record.id,
              index as i32,
              target,
              format!("workspace-content/{}/objects/{index}", record.id),
              format!("{:064x}", index + 1),
              1,
            )
            .expect("valid staging entry")
          })
          .collect::<Vec<_>>();
        repository
          .store_manifest(record.id, &record.manifest_hash, &mappings, &entries)
          .await
          .expect("store Copy manifest");
        record = repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Draft,
            WorkspaceContentOperationStatus::Previewed,
            None,
            None,
          )
          .await
          .expect("preview Copy");
        repository
          .store_execution_memberships(record.id, &[])
          .await
          .expect("store empty Copy membership plan");
        record = repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Previewed,
            WorkspaceContentOperationStatus::Queued,
            None,
            None,
          )
          .await
          .expect("queue Copy");
        record = repository
          .transition(
            record.id,
            WorkspaceContentOperationStatus::Queued,
            WorkspaceContentOperationStatus::Running,
            None,
            Some("copy-publication-test"),
          )
          .await
          .expect("claim Copy publication");
        (record, entries)
      }

      fn document_object(
        workspace_id: Uuid,
        actor_id: Uuid,
        external_id: &str,
        internal_doc_id: Uuid,
        title: &str,
      ) -> WorkspaceContentPublicationObject {
        let now = Utc::now();
        WorkspaceContentPublicationObject::Document {
          resource: resource(workspace_id, WorkspaceContentResourceKind::Document, external_id),
          internal_doc_id,
          title: title.to_string(),
          yjs_update: vec![0, 0],
          metadata: serde_json::json!({
            "doc_id": internal_doc_id,
            "workspace_id": workspace_id,
            "projection_version": "xws-copy-v1",
            "metadata_revision": 0,
            "metadata_updated_at": null,
            "metadata_updated_by": null,
            "system": {
              "created_at": now,
              "updated_at": now,
              "created_by": actor_id,
              "updated_by": actor_id,
              "metadata_updated_at": null,
              "metadata_updated_by": null
            },
            "fields": [],
            "audience": [],
            "template": null,
            "journal": {"journal_date": null},
            "presentation": null,
            "integration": null,
            "policy": {"locks": []}
          }),
          tag_ids: Vec::new(),
        }
      }

      use myoxus_application::database::{DatabaseServices, DatabaseLimits, DatabaseServiceDependencies, InitialDatabaseViewKind};
      use myoxus_application::workspace_content_operation::organizer_stage::WorkspaceContentOrganizerStageExecutor;
      use myoxus_application::workspace_content_operation::publication::WorkspaceContentOrganizerRevisionService;
      use myoxus_application::workspace_content_operation::reconcile::{WorkspaceContentReconcileExecutor, WorkspaceContentReconcileSourceService};
      let doc = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      let permissions = Arc::new(PermissionService::new(auth.clone()));
      let organizer = OrganizerService::new(doc.clone());
      let folder_id = Uuid::new_v4().to_string();
      let child_id = Uuid::new_v4().to_string();
      for (id, parent_id, name) in [
        (folder_id.clone(), None, "Empty folder"),
        (child_id.clone(), Some(folder_id.clone()), "Empty nested folder"),
      ] {
        organizer.create_folder(source_workspace_id, CreateOrganizerFolder {
          id, parent_id, name: name.into(), index: None,
        }).await.expect("create real empty source structure");
      }
      let databases = Arc::new(DatabaseServices::new(
        Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog())), doc.clone(), permissions.clone(),
        DatabaseLimits::default(), Arc::new(myoxus_infrastructure::workspace::SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog())), crate::helpers::database_starter_catalog(), DatabaseServiceDependencies::disabled(),
      ));
      let empty_database = databases.definition.create_database(actor_id, source_workspace_id,
        "Zero rows".into(), None, InitialDatabaseViewKind::Table).await.expect("create real zero-row Database");
      let database_before = databases.import_export.export_workspace_content_snapshot(actor_id, empty_database.database.id)
        .await.expect("read original Database definition");
      let root_presentation = overview_columns("status");
      configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
        folder_ids: Some(Some(vec![folder_id.clone()])),
        register_presentation: Some(Some(root_presentation)),
        ..Default::default()
      }).await;
      let mut source_configured = configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
        scope: OverviewSettingsScope::Folder(folder_id.clone()),
        register_presentation: Some(Some(overview_columns("version"))),
        ..Default::default()
      }).await;
      let target_configured = configure_overview(&pool, target_workspace_id, WorkspaceOverviewSettingsPatch {
        folder_ids: Some(Some(vec![])), register_presentation: Some(Some(overview_columns("updatedAt"))), ..Default::default()
      }).await;
      let workspace_store = SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog());
      let source_before = organizer.snapshot(source_workspace_id).await.unwrap();
      let reconcile_source = Arc::new(WorkspaceContentReconcileSourceService::new(
        Some(databases.definition.clone()),
        Some(databases.import_export.clone()),
        None,
      ));
      let reconcile = WorkspaceContentReconcileExecutor::new(repository.clone(), repository.clone(), reconcile_source.clone(), storage.clone());
      let service = WorkspaceContentCopyPublicationService::new(repository.clone(), repository.clone(), reconcile_source,
        storage.clone(), publisher.clone()).with_databases(databases.import_export.clone()).with_organizer(
        Arc::new(WorkspaceContentOrganizerStageExecutor::new(repository.clone(), repository.clone(), doc.clone(), permissions, storage.clone(), Arc::new(PgWorkspaceContentRedirectRepository::new(pool.clone(), doc.clone())))),
        Arc::new(WorkspaceContentOrganizerRevisionService::new(doc.clone())),
      );
      let graph_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc);
      use myoxus_domain::database::DatabaseEditingRepository;
      // Explicit Copy may duplicate the default's content, but its container role
      // stays bound to the original workspace and is never copied as authority.
      let native_repository = Arc::new(PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog()));
      let initializer = myoxus_application::workspace::tasks::WorkspaceTasksInitializer::new(
        crate::helpers::database_starter_catalog(), native_repository.clone(), databases.projection.clone());
      let source_default = initializer.ensure(source_workspace_id, None).await.expect("source canonical default");
      let target_default = initializer.ensure(target_workspace_id, None).await.expect("target canonical default");
      let default_parent = databases.editing.create_row(actor_id, source_default.database.id, Some("Default copy parent".into()), Vec::new())
        .await.expect("native default parent").row.id;
      let default_parent_field = source_default.field_roles.iter().find(|role|role.role_key == "task.parent").expect("native Parent role").field_id;
      let default_child = databases.editing.create_row(actor_id, source_default.database.id, Some("Default copy child".into()),
        vec![(default_parent_field, myoxus_domain::database::DatabaseCellValueData::Relation(vec![default_parent]))])
        .await.expect("native default child").row.id;
      let source_rows_before=serde_json::to_value((native_repository.get_row(default_parent).await.unwrap(),native_repository.get_row(default_child).await.unwrap())).unwrap();
      let source_counters_before:Vec<(Uuid,i64)>=sqlx::query_as("SELECT field_id,next_value FROM database_unique_id_sequences WHERE database_id=$1 ORDER BY field_id")
        .bind(source_default.database.id).fetch_all(&pool).await.unwrap();
      let default_snapshot = databases.import_export.export_workspace_content_snapshot(actor_id, source_default.database.id)
        .await.expect("default source snapshot");
      let root = resource(source_workspace_id, WorkspaceContentResourceKind::Database, source_default.database.id.to_string());
      let request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Copy, source_workspace_id, target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources { resources: vec![root.clone()] },
        copy_document_acl: false, extract_workspace_name: None, git_sync_choice: None, link_entry_id: None, link_parent_id: None, link_index: None,
      };
      let draft = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"d".repeat(64));
      let prepared = graph_source.prepare(draft.actor_id, draft.id, &request, Vec::new()).await.expect("explicit default Copy preview");
      let graph = WorkspaceContentGraphBuilder.build(prepared.input).expect("default Copy graph");
      assert!(graph.blockers.is_empty(), "{:?}", graph.blockers);
      let mappings = graph.mappings.iter().map(|planned|planned.mapping.clone()).collect::<Vec<_>>();
      let copied_id: Uuid = mappings.iter().find(|mapping|mapping.source == root).expect("default Copy mapping")
        .target.resource_id().parse().unwrap();
      let (running, _) = running_copy(&repository, draft, mappings, false).await;
      reconcile.reconcile(&running).await.expect("stage protected default as ordinary Project");
      service.publish(&running, "copy-publication-test").await.expect("native managed Copy publication");
      let copied = native_repository.get_database(copied_id).await.expect("copied native aggregate").expect("copied Project");
      assert_eq!(copied.database.system_role, None);
      assert_eq!(copied.database.profile_kind, myoxus_domain::database::DatabaseProfileKind::Project);
      assert_eq!(copied.database.managed_installation.as_ref().expect("copied source binding").readiness,
        myoxus_domain::database::DatabaseManagedSchemaReadiness::Ready);
      let source_schema = source_default.database.managed_installation.as_ref().expect("source installation");
      let copied_schema = copied.database.managed_installation.as_ref().expect("copied installation");
      assert_eq!(copied_schema.template_id, source_schema.template_id);
      assert_eq!(copied_schema.template_version, source_schema.template_version);
      assert_eq!(copied_schema.template_digest, source_schema.template_digest);
      assert_eq!(copied_schema.variant, source_schema.variant);
      assert_eq!(copied_schema.field_bindings.keys().collect::<Vec<_>>(), source_schema.field_bindings.keys().collect::<Vec<_>>());
      assert_eq!(copied_schema.view_bindings.keys().collect::<Vec<_>>(), source_schema.view_bindings.keys().collect::<Vec<_>>());
      assert_eq!(copied.field_roles.len(), source_default.field_roles.len());
      let copied_parent: Uuid = sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Default copy parent'")
        .bind(copied_id).fetch_one(&pool).await.unwrap();
      let copied_child: Uuid = sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Default copy child'")
        .bind(copied_id).fetch_one(&pool).await.unwrap();
      assert_ne!(copied_parent, default_parent);
      assert_ne!(copied_child, default_child);
      let parent_projection = databases.views.task_parent(actor_id, copied_id, copied_child).await.expect("copied native Parent graph");
      assert!(parent_projection.available);
      assert!(parent_projection.diagnostics.is_empty());
      assert_eq!(parent_projection.parent_row_ids, vec![copied_parent]);
      // Copy allocates target-native display IDs once, without importing source counters.
      let copied_display_id=copied_schema.field_bindings.get("public_id").expect("declared native display ID key");
      let copied_display_field=copied.fields.iter().find(|field|field.id==*copied_display_id).expect("native display ID binding");
      let myoxus_domain::database::DatabaseFieldConfig::UniqueId(display_config)=&copied_display_field.config else {panic!("UniqueId config")};
      let mut copied_sequences=Vec::new();
      for row_id in [copied_parent,copied_child] {
        let row=native_repository.get_row(row_id).await.unwrap().unwrap();
        let cell=row.cells.iter().find(|cell|cell.field_id==copied_display_field.id).expect("actual copied display ID Cell");
        let myoxus_domain::database::DatabaseCellValueData::UniqueId(value)=&cell.value else {panic!("native UniqueId value")};
        assert_eq!(value.prefix,display_config.prefix);
        assert!(!value.display.is_empty());
        assert_eq!(cell.updated_by,Some(actor_id));
        copied_sequences.push(value.sequence);
      }
      copied_sequences.sort();
      assert_eq!(copied_sequences,vec![display_config.start_number,display_config.start_number+1]);
      let next_copied_task=databases.editing.create_row(actor_id,copied_id,Some("After copied native IDs".into()),Vec::new()).await.unwrap();
      let next_copied_task=native_repository.get_row(next_copied_task.row.id).await.unwrap().unwrap();
      let next_display=next_copied_task.cells.iter().find(|cell|cell.field_id==copied_display_field.id).expect("continued display ID Cell");
      let myoxus_domain::database::DatabaseCellValueData::UniqueId(next_value)=&next_display.value else {panic!("native UniqueId value")};
      assert_eq!(next_value.sequence,display_config.start_number+2);
      let retained = databases.import_export.export_workspace_content_snapshot(actor_id, source_default.database.id)
        .await.expect("unchanged source snapshot");
      assert_eq!(serde_json::to_value(retained).unwrap(), serde_json::to_value(default_snapshot).unwrap());
      assert_eq!(serde_json::to_value((native_repository.get_row(default_parent).await.unwrap(),native_repository.get_row(default_child).await.unwrap())).unwrap(),source_rows_before);
      assert_eq!(sqlx::query_as::<_,(Uuid,i64)>("SELECT field_id,next_value FROM database_unique_id_sequences WHERE database_id=$1 ORDER BY field_id")
        .bind(source_default.database.id).fetch_all(&pool).await.unwrap(),source_counters_before);
      for (workspace, expected_default) in [(source_workspace_id, source_default.database.id), (target_workspace_id, target_default.database.id)] {
        let defaults: Vec<Uuid> = sqlx::query_scalar("SELECT id FROM workspace_databases WHERE workspace_id=$1 AND system_role='workspace_tasks'")
          .bind(workspace).fetch_all(&pool).await.unwrap();
        assert_eq!(defaults, vec![expected_default], "Copy never publishes a second default");
      }
      // A native captured Task and its source exercise the actual SQL publication owner.
      let task_source=Uuid::new_v4();
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by,updated_by) VALUES($1,$2,'captured-source-key','Source document',$3,$3)")
        .bind(task_source).bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
      let project=databases.definition.create_project(actor_id,myoxus_application::database::CreateDatabaseProject {
        workspace_id:source_workspace_id,title:"Copied Task Project".into(),description:None,
        priority_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        complexity_preset:myoxus_application::database::DatabaseProjectOptionPreset::ThreeStep,
        structure_preset:myoxus_domain::database::DatabaseProjectStructurePreset::TasksOnly,default_currency:"EUR".into(),
      }).await.unwrap();
      let parent_field=project.field_roles.iter().find(|role|role.role_key=="task.parent").unwrap().field_id;
      let blocked_field=project.field_roles.iter().find(|role|role.role_key=="task.blockedBy").unwrap().field_id;
      let task_parent=databases.editing.create_row(actor_id,project.database.id,Some("Portable Task parent".into()),Vec::new())
        .await.unwrap().row.id;
      let anchor=serde_json::json!({"type":"text","from":{"blockId":"source-text","index":0,"length":8},"to":null,"captureMode":"page","noteId":"note"}).to_string();
      let captured=databases.editing.create_task_from_source(actor_id,myoxus_application::database::DatabaseTaskCaptureInput {
        workspace_id:source_workspace_id,database_id:project.database.id,request_id:Uuid::new_v4(),source_document_id:task_source,
        source_external_id:"captured-source-key".into(),block_id:Some("source-text".into()),selection_anchor:Some(anchor.clone()),title:"Portable Task".into(),cells:vec![(parent_field,myoxus_domain::database::DatabaseCellValueData::Relation(vec![task_parent])),(blocked_field,myoxus_domain::database::DatabaseCellValueData::Relation(vec![task_parent]))],
      }).await.unwrap();
      let task_row=captured.receipt.row_id;
      let native_blocks=vec![
        ("page","myoxus:page",serde_json::json!({}),vec!["note"]),
        ("note","myoxus:note",serde_json::json!({}),vec!["source-text","task-ref","doc-ref"]),
        ("source-text","myoxus:paragraph",serde_json::json!({"text":"Portable Source excerpt","type":"text"}),vec![]),
        ("task-ref","myoxus:database",serde_json::json!({"serverWorkspaceId":source_workspace_id,"serverDatabaseId":project.database.id,"serverRowId":task_row}),vec![]),
        ("doc-ref","myoxus:embed-linked-doc",serde_json::json!({"pageId":"captured-source-key","workspaceId":source_workspace_id}),vec![]),
      ].into_iter().map(|(id,flavour,props,children)|yjs::PortableSnapshotBlock {id:id.into(),flavour:flavour.into(),version:None,props:props.as_object().unwrap().clone(),children:children.into_iter().map(str::to_string).collect()}).collect::<Vec<_>>();
      let native=yjs::snapshot_blocks_to_yjs(&native_blocks).unwrap();
      sqlx::query("INSERT INTO doc_updates(doc_id,workspace_id,payload,sequence) VALUES($1,$2,$3,1)")
        .bind(task_source).bind(source_workspace_id).bind(&native).execute(&pool).await.unwrap();
      let receipts_before:i64=sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$1").bind(actor_id).fetch_one(&pool).await.unwrap();
      let mut copied_source_keys=Vec::new();
      let target_tasks_before:Vec<(Uuid,Uuid)>=sqlx::query_as("SELECT row.id,row.database_id FROM workspace_database_rows row JOIN workspace_databases db ON db.id=row.database_id WHERE db.workspace_id=$1 AND row.row_kind='task' ORDER BY row.id")
        .bind(target_workspace_id).fetch_all(&pool).await.unwrap();
      for include_database in [false,true] {
        let source_resource=resource(source_workspace_id,WorkspaceContentResourceKind::Document,"captured-source-key");
        let mut selected=vec![source_resource.clone()];
        if include_database {selected.push(resource(source_workspace_id,WorkspaceContentResourceKind::Database,project.database.id.to_string()));}
        let request=WorkspaceContentOperationRequest {kind:WorkspaceContentOperationKind::Copy,source_workspace_id,target_workspace_id,
          selection:WorkspaceContentOperationSelection::Resources {resources:selected},copy_document_acl:false,extract_workspace_name:None, git_sync_choice: None,link_entry_id:None,link_parent_id:None,link_index:None};
        let draft=operation(Uuid::new_v4(),Uuid::new_v4(),actor_id,source_workspace_id,target_workspace_id,&"c".repeat(64));
        let prepared=graph_source.prepare(draft.actor_id, draft.id, &request,Vec::new()).await.unwrap();
        let graph=WorkspaceContentGraphBuilder.build(prepared.input).unwrap();assert!(graph.blockers.is_empty(),"{:?}",graph.blockers);
        let mappings=graph.mappings.iter().map(|planned|planned.mapping.clone()).collect::<Vec<_>>();
        let (running,_)=running_copy(&repository,draft,mappings.clone(),false).await;
        let mapped=mappings.iter().find(|mapping|mapping.source==source_resource).unwrap();
        copied_source_keys.push(mapped.target.resource_id().to_string());
        let internal=Uuid::new_v5(&running.id,format!("document:{}:{}",target_workspace_id,mapped.target.resource_id()).as_bytes());
        let WorkspaceContentPublicationObject::Document {metadata,..}=document_object(target_workspace_id,actor_id,mapped.target.resource_id(),internal,"Source document") else {unreachable!()};
        let plan=myoxus_application::workspace_content_operation::copy::prepare_native_reference_plan_with_resolver(&source_resource,&native,&mappings,false,|address|async move {Ok(Some(address))}).await.unwrap();
        let staged_native=myoxus_application::workspace_content_operation::copy::apply_native_reference_plan(&native,&plan,myoxus_application::workspace_content_operation::copy::copy_rewrite_client_id(running.id,&mapped.target)).unwrap().full_state;
        let body=serde_json::to_vec(&serde_json::json!({"schemaVersion":3,"referencePlan":plan,"sourceHash":hex::encode(Sha256::digest(&native)),"sourceDocId":task_source,"targetDocId":internal,"title":"Source document","yjsUpdateBase64":STANDARD.encode(staged_native),"metadata":metadata,"tagIds":[]})).unwrap();
        let hash=hex::encode(Sha256::digest(&body));let key=format!("workspace-content/{}/objects/{hash}",running.id);
        storage.write_blob(BlobWriteRequest {key:key.clone(),content_type:Some("application/json".into()),body:Bytes::from(body.clone())}).await.unwrap();
        let entry=WorkspaceContentStagingEntry::new(running.id,0,mapped.target.clone(),key,hash,body.len() as i64).unwrap();
        repository.store_manifest(running.id,&running.manifest_hash,&mappings,&[entry]).await.unwrap();
        reconcile.reconcile(&running).await.unwrap();
        service.publish(&running,"copy-publication-test").await.unwrap();
        let persisted:Vec<Vec<u8>>=sqlx::query_scalar("SELECT payload FROM doc_updates WHERE doc_id=$1 ORDER BY sequence").bind(internal).fetch_all(&pool).await.unwrap();
        let persisted=yjs::merge_updates(persisted).unwrap();
        let values=yjs::collect_yjs_resource_values(&persisted).unwrap();
        assert!(values.contains(mapped.target.resource_id()),"mixed normal Document reference remains remapped");
        if include_database {
          let target=mappings.iter().find(|mapping|mapping.source.kind()==WorkspaceContentResourceKind::Database).unwrap();
          let target_database:Uuid=target.target.resource_id().parse().unwrap();
          let copied_row:Uuid=sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND row_kind='task' AND title='Portable Task'").bind(target_database).fetch_one(&pool).await.unwrap();
          assert!(!values.contains(&source_workspace_id.to_string()),"complete tuple and ordinary reference both use destination scope");
          let copied_parent:Uuid=sqlx::query_scalar("SELECT id FROM workspace_database_rows WHERE database_id=$1 AND title='Portable Task parent'")
            .bind(target_database).fetch_one(&pool).await.unwrap();
          assert_ne!(copied_parent,task_parent);
          let parent_projection=databases.views.task_parent(actor_id,target_database,copied_row).await.unwrap();
          assert!(parent_projection.available);assert!(parent_projection.diagnostics.is_empty());
          assert_eq!(parent_projection.parent_row_ids,vec![copied_parent],"actual Copy remaps Parent to the copied native Task");
          let blocker_projection=databases.views.task_blocking(actor_id,target_database,copied_row,false,Some(10),None).await.unwrap();
          assert!(blocker_projection.available);assert!(blocker_projection.diagnostics.is_empty());
          assert_eq!(blocker_projection.retained_row_ids,vec![copied_parent],"actual Copy remaps BlockedBy through the same native operation mapping");
          assert_eq!(blocker_projection.rows[0].state,myoxus_domain::database::DatabaseTaskBlockingState::Active);
          assert_ne!(copied_row,task_row);assert!(values.contains(&copied_row.to_string()));assert!(values.contains(&target_database.to_string()));
          let (source,projection)=databases.editing.task_source(actor_id,target_workspace_id,copied_row).await.unwrap().unwrap();
          assert_eq!(source.source_workspace_id,target_workspace_id);assert_eq!(source.document_id,internal);assert_eq!(source.external_id,mapped.target.resource_id());
          assert_eq!(source.block_id.as_deref(),Some("source-text"));assert_eq!(source.selection_anchor.as_deref(),Some(anchor.as_str()));assert!(projection.is_some());
          let indexed=helpers::gql(&app,session,serde_json::json!({
            "query":"query($w:String!,$source:ID!){workspace(id:$w){documentGraph(input:{direction:Both,first:20}){databaseReferences{rowId referenceKind targetDocId}} documentLinks(input:{docId:$source,direction:Incoming,first:20}){databaseReferences{rowId referenceKind targetDocId}}}}",
            "variables":{"w":target_workspace_id,"source":mapped.target.resource_id()},
          })).await;
          assert!(indexed["errors"].is_null(),"native graph/backlink query: {indexed}");
          for field in ["documentGraph","documentLinks"] {
            let refs=indexed["data"]["workspace"][field]["databaseReferences"].as_array().expect("source graph references");
            let refs=refs.iter().filter(|reference|reference["rowId"]==copied_row.to_string()&&reference["referenceKind"]=="TaskSource").collect::<Vec<_>>();
            assert_eq!(refs.len(),1,"Copy publishes exactly one native {field} source reference before any index job");
            assert_eq!(refs[0]["targetDocId"],mapped.target.resource_id());
          }

          let tasks=databases.views.list_workspace_task_references(actor_id,target_workspace_id,vec![myoxus_domain::database::DatabaseTaskReferenceTarget {workspace_id:target_workspace_id.to_string(),database_id:target_database.to_string(),row_id:copied_row.to_string()}]).await.unwrap();
          assert_eq!(tasks[0].task.as_ref().unwrap().title,"Portable Task");
        } else {
          let tasks_after:Vec<(Uuid,Uuid)>=sqlx::query_as("SELECT row.id,row.database_id FROM workspace_database_rows row JOIN workspace_databases db ON db.id=row.database_id WHERE db.workspace_id=$1 AND row.row_kind='task' ORDER BY row.id")
            .bind(target_workspace_id).fetch_all(&pool).await.unwrap();
          assert_eq!(tasks_after,target_tasks_before,"a Doc-only reference copy preserves every existing Task and never synthesizes one");
          assert!(values.contains(&source_workspace_id.to_string()));assert!(values.contains(&project.database.id.to_string()));assert!(values.contains(&task_row.to_string()),"Doc-only cross-workspace copy retains explicit unavailable origin tuple");
        }
      }
      // Remove only the Parent edge, then trash the prerequisite. Only blocker
      // loss remains: an unmapped native Copy must not publish a satisfied Task.
      databases
        .editing
        .clear_cell_value(actor_id, project.database.id, task_row, parent_field)
        .await
        .unwrap();
      databases
        .editing
        .delete_row(actor_id, project.database.id, task_parent)
        .await
        .unwrap();
      let source_task_before = sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT to_jsonb(cell) FROM workspace_database_cell_values cell WHERE row_id=$1 AND field_id=$2",
      )
      .bind(task_row)
      .bind(blocked_field)
      .fetch_one(&pool)
      .await
      .unwrap();
      let loss_snapshot = databases
        .import_export
        .export_workspace_content_snapshot(actor_id, project.database.id)
        .await
        .unwrap();
      assert!(
        loss_snapshot["diagnostics"]
          .as_array()
          .unwrap()
          .iter()
          .any(|diagnostic| diagnostic["code"] == "MIX_DATABASE_JSON_BLOCKER_TARGET_OMITTED")
      );
      assert!(
        loss_snapshot["diagnostics"]
          .as_array()
          .unwrap()
          .iter()
          .all(|diagnostic| diagnostic["code"] != "MIX_DATABASE_JSON_PARENT_TARGET_OMITTED")
      );
      let source_resource = resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Database,
        project.database.id.to_string(),
      );
      let request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Copy,
        source_workspace_id,
        target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources {
          resources: vec![source_resource],
        },
        copy_document_acl: false,
        extract_workspace_name: None, git_sync_choice: None,
        link_entry_id: None,
        link_parent_id: None,
        link_index: None,
      };
      let draft = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"c".repeat(64),
      );
      let prepared = graph_source.prepare(draft.actor_id, draft.id, &request, Vec::new()).await.unwrap();
      let graph = WorkspaceContentGraphBuilder.build(prepared.input).unwrap();
      assert!(graph.blockers.is_empty(), "{:?}", graph.blockers);
      let mappings = graph
        .mappings
        .into_iter()
        .map(|planned| planned.mapping)
        .collect::<Vec<_>>();
      let (running, entries) = running_copy(&repository, draft, mappings, false).await;
      assert!(entries.is_empty());
      let target_before: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM workspace_databases WHERE workspace_id=$1 ORDER BY id")
          .bind(target_workspace_id)
          .fetch_all(&pool)
          .await
          .unwrap();
      // Native reconciliation rejects lossy definitions before staging or publication.
      let failure = reconcile.reconcile(&running).await.unwrap_err();
      assert!(matches!(
        failure,
        AuthError::InvalidInput(ref code)
          if code == WorkspaceContentErrorCode::DatabaseSnapshotInvalid.as_str()
      ));
      assert!(
        repository
          .list_staging_entries(running.id)
          .await
          .unwrap()
          .is_empty(),
        "rejected blocker reconciliation stages no partial definition"
      );
      assert_eq!(
        sqlx::query_scalar::<_, Uuid>("SELECT id FROM workspace_databases WHERE workspace_id=$1 ORDER BY id")
          .bind(target_workspace_id)
          .fetch_all(&pool)
          .await
          .unwrap(),
        target_before,
        "rejected blocker reconciliation publishes no destination Database"
      );
      assert_eq!(
        sqlx::query_scalar::<_, serde_json::Value>(
          "SELECT to_jsonb(cell) FROM workspace_database_cell_values cell WHERE row_id=$1 AND field_id=$2"
        )
        .bind(task_row)
        .bind(blocked_field)
        .fetch_one(&pool)
        .await
        .unwrap(),
        source_task_before,
        "failed Copy never repairs the source blocker Cell"
      );
      databases
        .editing
        .bulk_restore_rows(actor_id, project.database.id, &[task_parent])
        .await
        .unwrap();
      let receipts_after:i64=sqlx::query_scalar("SELECT count(*) FROM database_task_capture_receipts WHERE actor_id=$1").bind(actor_id).fetch_one(&pool).await.unwrap();
      assert_eq!(receipts_after,receipts_before,"publication never clones capture receipts");
      let move_mappings=vec![
        WorkspaceContentIdMapping::new(resource(source_workspace_id,WorkspaceContentResourceKind::Document,"captured-source-key"),resource(target_workspace_id,WorkspaceContentResourceKind::Document,"moved-source-key")).unwrap(),
        WorkspaceContentIdMapping::new(resource(source_workspace_id,WorkspaceContentResourceKind::Database,project.database.id.to_string()),resource(target_workspace_id,WorkspaceContentResourceKind::Database,project.database.id.to_string())).unwrap(),
      ];
      let moving=prepared_move_batch(&pool, &repository,actor_id,source_workspace_id,target_workspace_id,move_mappings,None).await;
      PgWorkspaceContentMovePublicationRepository::new(pool.clone(),storage.clone(), crate::helpers::database_starter_catalog()).publish_move(moving,"move-snapshot-test").await.unwrap();
      let moved_stream:Vec<Vec<u8>>=sqlx::query_scalar("SELECT payload FROM doc_updates WHERE doc_id=$1 ORDER BY sequence").bind(task_source).fetch_all(&pool).await.unwrap();
      let moved=yjs::merge_updates(moved_stream).unwrap();let moved_values=yjs::collect_yjs_resource_values(&moved).unwrap();
      assert!(moved_values.contains("moved-source-key"),"normal Doc delta survives alongside Row delta");
      assert!(moved_values.contains(&target_workspace_id.to_string()));assert!(moved_values.contains(&task_row.to_string()));
      assert!(!moved_values.contains(&source_workspace_id.to_string()),"Row tuple workspace delta was persisted");
      let (moved_source,projection)=databases.editing.task_source(actor_id,target_workspace_id,task_row).await.unwrap().unwrap();
      assert_eq!(moved_source.document_id,task_source);assert_eq!(moved_source.external_id,"moved-source-key");assert_eq!(moved_source.source_workspace_id,target_workspace_id);
      assert_eq!(moved_source.block_id.as_deref(),Some("source-text"));assert_eq!(moved_source.selection_anchor.as_deref(),Some(anchor.as_str()));assert!(projection.is_some());
      let moved_blockers = databases
        .views
        .task_blocking(actor_id, project.database.id, task_row, false, Some(10), None)
        .await
        .unwrap();
      assert!(moved_blockers.available);
      assert!(moved_blockers.diagnostics.is_empty());
      assert_eq!(moved_blockers.retained_row_ids, vec![task_parent]);
      assert_eq!(moved_blockers.rows.len(), 1);
      assert_eq!(
        moved_blockers.rows[0].state,
        myoxus_domain::database::DatabaseTaskBlockingState::Active
      );
      let moved_prerequisite = moved_blockers.rows[0].task.as_ref().unwrap();
      assert_eq!(moved_prerequisite.workspace_id, target_workspace_id);
      assert_eq!(moved_prerequisite.database_id, project.database.id);
      assert_eq!(moved_prerequisite.row_id, task_parent);

      for root in [
        resource(source_workspace_id, WorkspaceContentResourceKind::Folder, folder_id.clone()),
        resource(source_workspace_id, WorkspaceContentResourceKind::Database, empty_database.database.id.to_string()),
      ] {
        let request = WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::Copy, source_workspace_id, target_workspace_id,
          selection: WorkspaceContentOperationSelection::Resources { resources: vec![root.clone()] },
          copy_document_acl: false, extract_workspace_name: None, git_sync_choice: None,
          link_entry_id: None, link_parent_id: None, link_index: None,
        };
        let prepared = graph_source.prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new()).await.expect("preview admits actual empty content");
        let graph = WorkspaceContentGraphBuilder.build(prepared.input).expect("empty content graph");
        assert!(graph.blockers.is_empty(), "empty definitions are eligible: {:?}", graph.blockers);
        let mut authorized = WorkspaceContentAuthorizer::new(
          Arc::new(PermissionService::new(auth.clone())), PgWorkspaceContentAuthorizationSource::new(pool.clone()),
        ).preflight(actor_id, graph.clone(), prepared.authorization_options).await.expect("native folder settings acceptance");
        let mappings = graph.mappings.iter().map(|planned| planned.mapping.clone()).collect::<Vec<_>>();
        let mut draft = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"f".repeat(64));
        if root.kind() == WorkspaceContentResourceKind::Folder {
          assert!(authorized.revision.starts_with(OVERVIEW_PREVIEW_PREFIX), "SQL preparation supplies current overview facts");
          let legacy = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"e".repeat(64));
          let (legacy, _) = running_copy(&repository, legacy, mappings.clone(), false).await;
          reconcile.reconcile(&legacy).await.expect("stage deployed accepted folder plan");
          let rejected = service.publish(&legacy, "copy-overview-legacy").await.expect_err("new settings require a fresh deployed preview");
          assert!(matches!(rejected, AuthError::InvalidInput(code) if code == WorkspaceContentErrorCode::PreflightStale.as_str()));
          assert_eq!(workspace_store.get_workspace(target_workspace_id).await.unwrap().unwrap().overview_settings, target_configured.overview_settings,
            "legacy rejection rolls back every configuration write");
          let mut stale = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"d".repeat(64));
          stale.preview_revision = Some(authorized.revision.clone());
          let (stale, _) = running_copy(&repository, stale, mappings.clone(), false).await;
          reconcile.reconcile(&stale).await.expect("stage currently accepted overview");
          source_configured = configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
            scope: OverviewSettingsScope::Folder(folder_id.clone()),
            register_presentation: Some(Some(overview_columns("classification"))),
            ..Default::default()
          }).await;
          let rejected = service.publish(&stale, "copy-overview-stale").await.expect_err("a queue delay cannot absorb a later settings revision");
          assert!(matches!(rejected, AuthError::InvalidInput(code) if code == WorkspaceContentErrorCode::PreflightStale.as_str()));
          assert_eq!(workspace_store.get_workspace(target_workspace_id).await.unwrap().unwrap().overview_settings, target_configured.overview_settings);
          let fresh = graph_source.prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new()).await.unwrap();
          authorized = WorkspaceContentAuthorizer::new(
            Arc::new(PermissionService::new(auth.clone())), PgWorkspaceContentAuthorizationSource::new(pool.clone()),
          ).preflight(actor_id, graph.clone(), fresh.authorization_options).await.expect("fresh native overview acceptance");
        }
        draft.preview_revision = Some(authorized.revision);
        let (running, entries) = running_copy(&repository, draft, mappings.clone(), false).await;
        assert!(entries.is_empty(), "no invented document objects");
        reconcile.reconcile(&running).await.expect("stage actual definitions");
        let published = service.publish(&running, "copy-publication-test").await.expect("publish actual zero-document content");
        assert_eq!(published.status, WorkspaceContentOperationStatus::Succeeded);
        let target = mappings.iter().find(|mapping| mapping.source == root).unwrap().target.clone();
        if root.kind() == WorkspaceContentResourceKind::Folder {
          let target_snapshot = organizer.snapshot(target_workspace_id).await.unwrap();
          let copied_folder = target_snapshot.roots.iter().find(|node| node.row.id == target.resource_id()).unwrap();
          assert!(copied_folder.row.is_folder());
          assert_eq!(copied_folder.row.data, "Empty folder");
          assert_eq!(copied_folder.row.parent_id, None);
          let child_mapping = mappings.iter().find(|mapping| mapping.source.resource_id() == child_id).unwrap();
          let copied_child = copied_folder.children.iter().find(|node| node.row.id == child_mapping.target.resource_id()).unwrap();
          assert!(copied_child.row.is_folder());
          assert_eq!(copied_child.row.data, "Empty nested folder");
          assert_eq!(copied_child.row.parent_id.as_deref(), Some(target.resource_id()));
          assert!(copied_child.children.is_empty());
          let target_workspace = workspace_store.get_workspace(target_workspace_id).await.unwrap().unwrap();
          let copied = target_workspace.overview_settings.folders.get(target.resource_id()).expect("copied folder settings");
          assert_eq!(copied, source_configured.overview_settings.folders.get(&folder_id).unwrap());
          assert_eq!(target_workspace.overview_settings.folder_ids, target_configured.overview_settings.folder_ids);
          assert_eq!(target_workspace.overview_settings.register_presentation, target_configured.overview_settings.register_presentation,
            "Copy cannot overwrite the existing workspace defaults");
          assert_eq!(workspace_store.get_workspace(source_workspace_id).await.unwrap().unwrap().overview_settings, source_configured.overview_settings);
        } else {
          let mut copied = databases.import_export.export_workspace_content_snapshot(actor_id, Uuid::parse_str(target.resource_id()).unwrap())
            .await.expect("read actual copied Database");
          let mut expected = database_before.clone();
          assert_eq!(copied["source"]["databaseId"], target.resource_id());
          expected["source"]["databaseId"] = copied["source"]["databaseId"].clone();
          copied.as_object_mut().unwrap().remove("workspaceContentIdentityManifest");
          expected.as_object_mut().unwrap().remove("workspaceContentIdentityManifest");
          assert_eq!(copied, expected, "schema and views survive without rows");
        }
        assert_eq!(organizer.snapshot(source_workspace_id).await.unwrap(), source_before);
        assert_eq!(databases.import_export.export_workspace_content_snapshot(actor_id, empty_database.database.id).await.unwrap(), database_before);
      }
      organizer.delete_folder(source_workspace_id, &folder_id).await.unwrap();
      let missing_request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Copy, source_workspace_id, target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources { resources: vec![resource(source_workspace_id, WorkspaceContentResourceKind::Folder, folder_id)] },
        copy_document_acl: false, extract_workspace_name: None, git_sync_choice: None, link_entry_id: None, link_parent_id: None, link_index: None,
      };
      assert!(matches!(graph_source.prepare(Uuid::nil(), Uuid::nil(), &missing_request, Vec::new()).await,
        Err(AuthError::NotFound(cause)) if cause == WorkspaceContentErrorCode::SourceRootMissing.as_str()));

      let baseline_directory_updates:Vec<Vec<u8>>=sqlx::query_scalar("SELECT payload FROM doc_updates WHERE workspace_id=$1 AND doc_id=$1 ORDER BY sequence")
        .bind(target_workspace_id).fetch_all(&pool).await.unwrap();
      let baseline_directory=yjs::merge_updates(baseline_directory_updates).unwrap();
      let baseline_page_ids=yjs::extract_workspace_root_metadata(&baseline_directory).unwrap().pages.into_iter().map(|page|page.id).collect::<BTreeSet<_>>();
      let expected_native_pages=copied_source_keys.iter().cloned().chain(std::iter::once("moved-source-key".to_string())).collect::<BTreeSet<_>>();
      assert_eq!(baseline_page_ids,expected_native_pages,"baseline consists exactly of independently mapped native Copy/Move pages");
      let initial_root_broadcasts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'workspace_doc_broadcast'",
      ).bind(target_workspace_id.to_string()).fetch_one(&pool).await.expect("capture completed definition broadcasts");
      let target_external_id = "published-document";
      let target_internal_id = Uuid::new_v4();
      let source_internal_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, 'source-document', 'Source document', $3, $3)",
      )
      .bind(source_internal_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed Copy source document");
      sqlx::query("INSERT INTO workspace_doc_view_daily (workspace_id, doc_id, date, total_views) VALUES ($1, $2::text, CURRENT_DATE, 6)")
        .bind(source_workspace_id).bind(source_internal_id).execute(&pool).await.expect("source Copy statistics");
      let source_pending=seed_pending_document_change(&pool,source_workspace_id,source_internal_id,actor_id).await;
      sqlx::query(
        "INSERT INTO doc_user_permissions (user_id, doc_id, role)
       VALUES ($1, $3, 'Owner'), ($2, $3, 'Reader')",
      )
      .bind(actor_id)
      .bind(source_reader_id)
      .bind(source_internal_id)
      .execute(&pool)
      .await
      .expect("seed Copy source permissions");
      let mappings = vec![
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            "source-document",
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Document,
            target_external_id,
          ),
        )
        .unwrap(),
      ];
      let draft = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"a".repeat(64),
      );
      let (running, entries) = running_copy(&repository, draft, mappings.clone(), true).await;
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM docs WHERE id = $1")
          .bind(target_internal_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        0,
        "staging must not expose a canonical target document"
      );
      let batch = WorkspaceContentCopyPublicationBatch {
        operation: running,
        mappings,
        staging_entries: entries,
        objects: vec![document_object(
          target_workspace_id,
          actor_id,
          target_external_id,
          target_internal_id,
          "Published copy",
        )],
      };
      let mut unsupported = batch.clone();
      unsupported.mappings.push(
        WorkspaceContentIdMapping::new(
          resource(source_workspace_id, WorkspaceContentResourceKind::Collection, "legacy"),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Collection,
            "legacy-target",
          ),
        )
        .unwrap(),
      );
      assert!(matches!(publisher.publish_copy(unsupported, "copy-legacy-plan").await,
      Err(error) if error.failure.code == WorkspaceContentErrorCode::SelectedResourceUnsupported));
      assert_eq!(
        repository.get(batch.operation.id).await.unwrap().unwrap().status,
        WorkspaceContentOperationStatus::Running
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM docs WHERE id = $1")
          .bind(target_internal_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        0,
        "historical Collection ownership plans cannot write a target"
      );
      let published = publisher
        .publish_copy(batch.clone(), "copy-publication-test")
        .await
        .expect("publish Copy atomically");
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_change_batches WHERE doc_id=$1")
        .bind(target_internal_id).fetch_one(&pool).await.unwrap(),0,"copies carry no source window");
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM document_change_batch_actors WHERE batch_id=$1")
        .bind(source_pending).fetch_one(&pool).await.unwrap(),1,"Copy leaves source pending facts intact");
      assert_eq!(published.status, WorkspaceContentOperationStatus::Succeeded);
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT total_views FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
        .bind(source_workspace_id).bind(source_internal_id).fetch_one(&pool).await.unwrap(), 6);
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
        .bind(target_workspace_id).bind(target_internal_id).fetch_one(&pool).await.unwrap(), 0, "Copy starts fresh destination statistics");
      let replay_publisher = PgWorkspaceContentCopyPublicationRepository::new(pool.clone(), storage.clone(), crate::helpers::database_starter_catalog());
      assert_eq!(
        replay_publisher
          .publish_copy(batch, "copy-publication-replay")
          .await
          .expect("a fresh publication instance replays Copy idempotently")
          .id,
        published.id
      );
      let directory_updates = sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT payload FROM doc_updates WHERE workspace_id = $1 AND doc_id = $1 ORDER BY sequence",
      )
      .bind(target_workspace_id)
      .fetch_all(&pool)
      .await
      .expect("read published target directory");
      let directory = yjs::merge_updates(directory_updates).expect("merge target directory");
      let pages = yjs::extract_workspace_root_metadata(&directory)
        .expect("read browser page directory")
        .pages;
      let mut expected_page_ids=baseline_page_ids.clone();expected_page_ids.insert(target_external_id.to_string());
      let actual_page_ids=pages.iter().map(|page|page.id.clone()).collect::<BTreeSet<_>>();
      assert_eq!(actual_page_ids,expected_page_ids,"Copy+replay adds exactly the admitted target identity, no alternative duplicate IDs");
      assert_eq!(pages.len(),expected_page_ids.len(),"Copy replay cannot duplicate a directory entry under the same ID");
      let published_pages=pages.iter().filter(|page| page.id == target_external_id).collect::<Vec<_>>();
      assert_eq!(published_pages.len(),1,"Copy replay must not duplicate the exact browser directory entry");
      assert_eq!(published_pages[0].title.as_deref(),Some("Published copy"));
      for key in copied_source_keys.iter().map(String::as_str).chain(std::iter::once("moved-source-key")) {
        let source_pages=pages.iter().filter(|page|page.id==key).collect::<Vec<_>>();
        assert_eq!(source_pages.len(),1,"each independently admitted source copy/move appears once for {key}");
        assert_eq!(source_pages[0].title.as_deref(),Some("Source document"));
      }
      let root_broadcasts: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM outbox_events WHERE aggregate_id = $1 AND event_type = 'workspace_doc_broadcast'",
      )
      .bind(target_workspace_id.to_string())
      .fetch_one(&pool)
      .await
      .expect("read directory broadcasts");
      assert_eq!(
        root_broadcasts, initial_root_broadcasts + 1,
        "Copy must notify connected target clients exactly once"
      );
      let document = sqlx::query(
        "SELECT title, public_mode, default_role FROM docs
       WHERE workspace_id = $1 AND external_id = $2",
      )
      .bind(target_workspace_id)
      .bind(target_external_id)
      .fetch_one(&pool)
      .await
      .expect("published document");
      assert_eq!(document.get::<String, _>("title"), "Published copy");
      assert_eq!(document.get::<Option<String>, _>("public_mode"), None);
      assert_eq!(document.get::<String, _>("default_role"), "viewer");
      let target_permissions: Vec<(Uuid, String)> = sqlx::query_as(
        "SELECT user_id, role FROM doc_user_permissions
       WHERE doc_id = $1 ORDER BY user_id, role",
      )
      .bind(target_internal_id)
      .fetch_all(&pool)
      .await
      .expect("read copied document permissions");
      assert_eq!(
        target_permissions,
        vec![(actor_id, "Owner".to_string())],
        "Copy must materialize exactly the actor Owner role and never clone source permissions"
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM workspace_content_publications WHERE kind='copy' AND operation_id = $1",
        )
        .bind(published.id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );
      let rollback_external_id = "must-rollback";
      let rollback_internal_id = Uuid::new_v4();
      let conflict_internal_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, 'Existing target', $4, $4)",
      )
      .bind(conflict_internal_id)
      .bind(target_workspace_id)
      .bind(target_external_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect_err("the successful publication already owns the external identity");
      let rollback_mappings = vec![
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            "rollback-source",
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Document,
            rollback_external_id,
          ),
        )
        .unwrap(),
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            "conflict-source",
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Document,
            target_external_id,
          ),
        )
        .unwrap(),
      ];
      let rollback_draft = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"b".repeat(64),
      );
      let rollback_blob_key = Uuid::new_v5(&rollback_draft.id, b"rollback-private-asset").to_string();
      let mut rollback_mappings = rollback_mappings;
      rollback_mappings.push(WorkspaceContentIdMapping::new(
        resource(source_workspace_id, WorkspaceContentResourceKind::Blob, "rollback-source-asset"),
        resource(target_workspace_id, WorkspaceContentResourceKind::Blob, &rollback_blob_key),
      ).unwrap());
      let (rollback_running, rollback_entries) =
        running_copy(&repository, rollback_draft, rollback_mappings.clone(), true).await;
      let interleaved_storage = Arc::new(InterleavedPublicationStorage {
        inner: storage.clone(), paused_key: format!("{target_workspace_id}/{rollback_blob_key}"),
        written: tokio::sync::Notify::new(), resume: tokio::sync::Notify::new(),
        reject_deletes: false,
      });
      let interleaved_publisher = PgWorkspaceContentCopyPublicationRepository::new(pool.clone(), interleaved_storage.clone(), crate::helpers::database_starter_catalog());
      let concurrent_draft = operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, target_workspace_id, &"e".repeat(64));
      let concurrent_key = Uuid::new_v5(&concurrent_draft.id, b"concurrent-private-asset").to_string();
      let concurrent_mappings = vec![
        WorkspaceContentIdMapping::new(resource(source_workspace_id, WorkspaceContentResourceKind::Document, "concurrent-source"), resource(target_workspace_id, WorkspaceContentResourceKind::Document, "concurrent-target")).unwrap(),
        WorkspaceContentIdMapping::new(resource(source_workspace_id, WorkspaceContentResourceKind::Blob, "rollback-source-asset"), resource(target_workspace_id, WorkspaceContentResourceKind::Blob, &concurrent_key)).unwrap(),
      ];
      let (concurrent_running, concurrent_entries) = running_copy(&repository, concurrent_draft, concurrent_mappings.clone(), true).await;
      let concurrent_batch = WorkspaceContentCopyPublicationBatch {
        operation: concurrent_running, mappings: concurrent_mappings, staging_entries: concurrent_entries,
        objects: vec![WorkspaceContentPublicationObject::Blob {
          resource: resource(target_workspace_id, WorkspaceContentResourceKind::Blob, &concurrent_key),
          bytes: Bytes::from_static(b"operation-owned-before-failed-SQL"), content_type: "application/octet-stream".into(),
        }, document_object(target_workspace_id, actor_id, "concurrent-target", Uuid::new_v4(), "Concurrent committed copy")],
      };
      let rollback_publication = interleaved_publisher
        .publish_copy(
          WorkspaceContentCopyPublicationBatch {
            operation: rollback_running.clone(),
            mappings: rollback_mappings,
            staging_entries: rollback_entries,
            objects: vec![
              WorkspaceContentPublicationObject::Blob {
                resource: resource(target_workspace_id, WorkspaceContentResourceKind::Blob, &rollback_blob_key),
                bytes: Bytes::from_static(b"operation-owned-before-failed-SQL"),
                content_type: "application/octet-stream".into(),
              },
              document_object(
                target_workspace_id,
                actor_id,
                rollback_external_id,
                rollback_internal_id,
                "Rolled back",
              ),
              document_object(
                target_workspace_id,
                actor_id,
                target_external_id,
                Uuid::new_v4(),
                "Conflicting copy",
              ),
            ],
          },
          "copy-publication-test",
        );
      let (rollback_result, committed) = tokio::join!(rollback_publication, async {
        interleaved_storage.written.notified().await;
        let committed = interleaved_publisher.publish_copy(concurrent_batch.clone(), "copy-interleaved-publication").await;
        interleaved_storage.resume.notify_one();
        committed
      });
      let committed = committed.expect("the second publication commits while the first is paused before SQL");
      assert_eq!(committed.status, WorkspaceContentOperationStatus::Succeeded);
      assert_eq!(storage.read_blob(&format!("{target_workspace_id}/{concurrent_key}")).await.unwrap().data,
        Bytes::from_static(b"operation-owned-before-failed-SQL"), "another operation's compensation cannot delete the committed asset");
      assert_eq!(interleaved_publisher.publish_copy(concurrent_batch, "copy-lost-commit-ack-replay").await.unwrap().id, committed.id,
        "a caller retaining its pre-commit Running record recovers the committed receipt");
      let failure = rollback_result.expect_err("a target identity conflict must abort publication");
      assert_eq!(failure.failure.code, WorkspaceContentErrorCode::DatabaseUniqueConstraint);
      assert_eq!(failure.failure.phase.as_deref(), Some("publication"));
      let rollback_storage_key = format!("{target_workspace_id}/{rollback_blob_key}");
      assert!(matches!(storage.read_blob(&rollback_storage_key).await, Err(PortError::NotFound(_))),
        "proved rolled-back SQL must compensate only its private materialization");
      let owned_intent: bool = sqlx::query_scalar("SELECT EXISTS(SELECT 1 FROM workspace_content_operation_compensations WHERE operation_id=$1 AND kind='delete_operation_blob' AND target_id=$2)")
        .bind(rollback_running.id).bind(&rollback_blob_key).fetch_one(&pool).await.unwrap();
      assert!(owned_intent, "materialization must have a durable ownership intent");
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM docs WHERE id = $1")
          .bind(rollback_internal_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        0,
        "a later conflict must roll back earlier rows in the same publication"
      );
      assert_eq!(
        repository.get(rollback_running.id).await.unwrap().unwrap().status,
        WorkspaceContentOperationStatus::Running,
        "a rolled-back publication remains durably resumable"
      );

      let source_tag_id = Uuid::new_v4();
      let historical_source_tag_id = Uuid::new_v4();
      sqlx::query("INSERT INTO workspace_tags (id,workspace_id,name,slug,color_role,description,archived_at) VALUES ($1,$3,'Source tag','source-tag','tag.blue','Copied tag',NULL),($2,$3,'Source tag','source-tag-historical','tag.green',NULL,now())")
        .bind(source_tag_id).bind(historical_source_tag_id).bind(source_workspace_id).execute(&pool).await.expect("seed active and historical classifications");
      sqlx::query("INSERT INTO workspace_tag_document_assignments (workspace_id,doc_id,tag_id,position) VALUES ($1,$2,$3,0),($1,$2,$4,1)")
        .bind(source_workspace_id).bind(source_internal_id).bind(source_tag_id).bind(historical_source_tag_id).execute(&pool).await.expect("retain a document sharing both source classifications");
      let target_tag_id = Uuid::new_v4();
      let tagged_doc_id = Uuid::new_v4();
      let tagged_doc_external_id = "tagged-document";
      let blob_key = "copied-asset.bin";
      let mut rich_mappings = vec![
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            "tagged-source-document",
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Document,
            tagged_doc_external_id,
          ),
        )
        .unwrap(),
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Blob,
            "source-asset.bin",
          ),
          resource(target_workspace_id, WorkspaceContentResourceKind::Blob, blob_key),
        )
        .unwrap(),
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Tag,
            source_tag_id.to_string(),
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Tag,
            target_tag_id.to_string(),
          ),
        )
        .unwrap(),
      ];
      rich_mappings.push(WorkspaceContentIdMapping::new(
        resource(source_workspace_id, WorkspaceContentResourceKind::Tag, historical_source_tag_id.to_string()),
        resource(target_workspace_id, WorkspaceContentResourceKind::Tag, target_tag_id.to_string()),
      ).unwrap());
      let rich_draft = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"c".repeat(64),
      );
      let (rich_running, rich_entries) = running_copy(&repository, rich_draft, rich_mappings.clone(), true).await;
      let target_tag_resource = resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Tag,
        target_tag_id.to_string(),
      );
      let mut tag_envelope = WorkspaceContentReconcileEnvelope {
        tag_sources: Vec::new(),
        schema_version: TAG_SCHEMA_VERSION,
        operation_id: rich_running.id,
        source: resource(
          source_workspace_id,
          WorkspaceContentResourceKind::Tag,
          source_tag_id.to_string(),
        ),
        target: target_tag_resource.clone(),
        action: WorkspaceContentReconcileAction::Create,
        target_name: "Source tag".to_string(),
        schema_hash: hex::encode(Sha256::digest(b"{\"archived\":false,\"colorRole\":\"tag.blue\",\"description\":\"Copied tag\"}")),
        reference_mappings: Default::default(),
        nested_mappings: Default::default(),
        payload: serde_json::json!({
          "id": source_tag_id,
          "workspace_id": source_workspace_id,
          "name": "Source tag",
          "slug": "source-tag",
          "color_role": "tag.blue",
          "description": "Copied tag",
          "archived_at": null,
          "created_at": Utc::now(),
          "updated_at": Utc::now(),
          "created_by": actor_id,
          "updated_by": actor_id
        }),
      };
      let mut historical_payload = tag_envelope.payload.clone();
      historical_payload["id"] = serde_json::json!(historical_source_tag_id);
      historical_payload["color_role"] = serde_json::json!("tag.green");
      historical_payload["archived_at"] = serde_json::json!(Utc::now());
      tag_envelope.tag_sources = vec![
        WorkspaceContentDefinition { resource: tag_envelope.source.clone(), name: "Source tag".into(), schema: serde_json::json!({"archived":false,"colorRole":"tag.blue","description":"Copied tag"}), payload: tag_envelope.payload.clone() },
        WorkspaceContentDefinition { resource: resource(source_workspace_id, WorkspaceContentResourceKind::Tag, historical_source_tag_id.to_string()), name: "Source tag".into(), schema: serde_json::json!({"archived":true,"colorRole":"tag.green"}), payload: historical_payload },
      ];
      let mut tagged_document = document_object(
        target_workspace_id,
        actor_id,
        tagged_doc_external_id,
        tagged_doc_id,
        "Tagged copy",
      );
      let WorkspaceContentPublicationObject::Document { tag_ids, .. } = &mut tagged_document else {
        unreachable!("document helper returns a document object");
      };
      tag_ids.push(target_tag_id);
      let blob_bytes = Bytes::from_static(b"atomic blob");
      let rich = publisher
        .publish_copy(
          WorkspaceContentCopyPublicationBatch {
            operation: rich_running.clone(),
            mappings: rich_mappings,
            staging_entries: rich_entries,
            objects: vec![
              tagged_document,
              WorkspaceContentPublicationObject::Blob {
                resource: resource(target_workspace_id, WorkspaceContentResourceKind::Blob, blob_key),
                bytes: blob_bytes.clone(),
                content_type: "application/octet-stream".to_string(),
              },
              WorkspaceContentPublicationObject::Reconciled {
                resource: target_tag_resource,
                envelope: tag_envelope,
              },
            ],
          },
          "copy-publication-test",
        )
        .await
        .expect("publish document, Tag and Blob in one commit");
      assert_eq!(rich.status, WorkspaceContentOperationStatus::Succeeded);
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_tags WHERE workspace_id=$1 AND id IN ($2,$3)")
        .bind(source_workspace_id).bind(source_tag_id).bind(historical_source_tag_id).fetch_one(&pool).await.unwrap(),2,"Copy retains both source catalog records");
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_tag_document_assignments WHERE workspace_id=$1 AND doc_id=$2 AND tag_id IN ($3,$4)")
        .bind(source_workspace_id).bind(source_internal_id).bind(source_tag_id).bind(historical_source_tag_id).fetch_one(&pool).await.unwrap(),2,"Retained source assignments stay intact");
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_tags WHERE workspace_id=$1")
        .bind(target_workspace_id).fetch_one(&pool).await.unwrap(),1,"Many-to-one classification materializes one catalog row");
      assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_content_operation_mappings WHERE operation_id=$1 AND target_kind='tag' AND target_id=$2")
        .bind(rich.id).bind(target_tag_id.to_string()).fetch_one(&pool).await.unwrap(),2,"Both admitted Tag mappings survive the receipt");
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM workspace_tag_document_assignments
         WHERE workspace_id = $1 AND doc_id = $2 AND tag_id = $3",
        )
        .bind(target_workspace_id)
        .bind(tagged_doc_id)
        .bind(target_tag_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );
      assert_eq!(
        sqlx::query_scalar::<_, i64>(
          "SELECT count(*) FROM blobs
         WHERE workspace_id = $1 AND key = $2 AND status = 'completed' AND deleted_at IS NULL",
        )
        .bind(target_workspace_id)
        .bind(blob_key)
        .fetch_one(&pool)
        .await
        .unwrap(),
        1
      );
      assert_eq!(
        myoxus_application::ports::BlobStoragePort::read_blob(
          storage.as_ref(),
          &format!("{target_workspace_id}/{blob_key}"),
        )
        .await
        .expect("committed Blob bytes")
        .data,
        blob_bytes
      );

      sqlx::query("UPDATE workspaces SET storage_quota_bytes = 1 WHERE id = $1")
        .bind(target_workspace_id)
        .execute(&pool)
        .await
        .expect("set a restrictive target policy");
      let quota_doc_id = Uuid::new_v4();
      let quota_blob_key = "quota-rejected.bin";
      let quota_mappings = vec![
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Document,
            "quota-source-document",
          ),
          resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Document,
            "quota-target-document",
          ),
        )
        .unwrap(),
        WorkspaceContentIdMapping::new(
          resource(
            source_workspace_id,
            WorkspaceContentResourceKind::Blob,
            "quota-source.bin",
          ),
          resource(target_workspace_id, WorkspaceContentResourceKind::Blob, quota_blob_key),
        )
        .unwrap(),
      ];
      let quota_draft = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"e".repeat(64),
      );
      let (quota_running, quota_entries) = running_copy(&repository, quota_draft, quota_mappings.clone(), true).await;
      assert!(matches!(
        publisher
          .publish_copy(
            WorkspaceContentCopyPublicationBatch {
              operation: quota_running.clone(),
              mappings: quota_mappings,
              staging_entries: quota_entries,
              objects: vec![
                document_object(
                  target_workspace_id,
                  actor_id,
                  "quota-target-document",
                  quota_doc_id,
                  "Quota rejected",
                ),
                WorkspaceContentPublicationObject::Blob {
                  resource: resource(target_workspace_id, WorkspaceContentResourceKind::Blob, quota_blob_key,),
                  bytes: Bytes::from_static(b"exceeds quota"),
                  content_type: "application/octet-stream".to_string(),
                },
              ],
            },
            "copy-publication-test",
          )
          .await,
        Err(error) if error.failure.code == WorkspaceContentErrorCode::TargetStorageLimit
      ));
      assert_eq!(
        sqlx::query_scalar::<_, i64>("SELECT count(*) FROM docs WHERE id = $1")
          .bind(quota_doc_id)
          .fetch_one(&pool)
          .await
          .unwrap(),
        0,
        "target policy rejection must leave canonical SQL unchanged"
      );
      assert!(matches!(
        myoxus_application::ports::BlobStoragePort::read_blob(
          storage.as_ref(),
          &format!("{target_workspace_id}/{quota_blob_key}"),
        )
        .await,
        Err(myoxus_application::ports::PortError::NotFound(_))
      ));

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind([published.id, rollback_running.id, rich.id, quota_running.id, committed.id])
        .execute(&pool)
        .await
        .expect("delete Copy operations");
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
    helpers::cleanup_users(&pool, &[actor_id, source_reader_id]).await;
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}

#[test]
fn copy_publication_uses_confirmed_staging_after_source_changes() {
  helpers::block_on_large_stack(
    "copy_publication_uses_confirmed_staging_after_source_changes",
    || async {
      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_copy_snapshot_actor").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let source_doc_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, 'snapshot-source', 'Old source title', $3, $3)",
      )
      .bind(source_doc_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed Copy source document");
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3, 1)",
      )
      .bind(source_doc_id)
      .bind(source_workspace_id)
      .bind(vec![0_u8, 0])
      .execute(&pool)
      .await
      .expect("seed confirmed source bytes");

      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      let storage_root = tempfile::tempdir().expect("temporary Copy snapshot storage");
      let storage = Arc::new(
        StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path"))
          .expect("Copy snapshot storage"),
      );
      let publisher = Arc::new(RecordingCopyPublisher::default());
      let target_doc_id = Uuid::new_v4();
      let mapping = WorkspaceContentIdMapping::new(
        resource(
          source_workspace_id,
          WorkspaceContentResourceKind::Document,
          "snapshot-source",
        ),
        resource(
          target_workspace_id,
          WorkspaceContentResourceKind::Document,
          "snapshot-target",
        ),
      )
      .expect("Copy snapshot mapping");
      let staged_bytes = vec![0_u8, 0];
      let staged_body = serde_json::to_vec(&serde_json::json!({
        "schemaVersion": 3,
        "referencePlan": {"version": 2, "source": mapping.source,
          "snapshot_sha256": hex::encode(Sha256::digest(&staged_bytes)), "occurrences": []},
        "sourceHash": hex::encode(Sha256::digest(&staged_bytes)),
        "targetDocId": target_doc_id,
        "title": "Old source title",
        "yjsUpdateBase64": STANDARD.encode(&staged_bytes),
        "metadata": {},
        "tagIds": []
      }))
      .expect("encode staged Copy document");
      let content_hash = hex::encode(Sha256::digest(&staged_body));
      let mut record = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"7".repeat(64),
      );
      let object_key = format!("workspace-content/{}/objects/{content_hash}", record.id);
      let entry = WorkspaceContentStagingEntry::new(
        record.id,
        0,
        mapping.target.clone(),
        object_key.clone(),
        content_hash,
        staged_body.len() as i64,
      )
      .expect("Copy snapshot staging entry");
      repository
        .create_or_get(record.clone())
        .await
        .expect("create Copy snapshot operation");
      repository
        .store_manifest(
          record.id,
          &record.manifest_hash,
          std::slice::from_ref(&mapping),
          std::slice::from_ref(&entry),
        )
        .await
        .expect("store immutable Copy snapshot manifest");
      storage
        .write_blob(BlobWriteRequest {
          key: object_key,
          content_type: Some("application/vnd.myoxus.workspace-content-document+json".to_string()),
          body: Bytes::from(staged_body),
        })
        .await
        .expect("materialize confirmed Copy snapshot");
      for (from, to, diagnostic_instance_id) in [
        (
          WorkspaceContentOperationStatus::Draft,
          WorkspaceContentOperationStatus::Previewed,
          None,
        ),
        (
          WorkspaceContentOperationStatus::Previewed,
          WorkspaceContentOperationStatus::Queued,
          None,
        ),
        (
          WorkspaceContentOperationStatus::Queued,
          WorkspaceContentOperationStatus::Running,
          Some("copy-snapshot-test"),
        ),
      ] {
        record = repository
          .transition(record.id, from, to, None, diagnostic_instance_id)
          .await
          .expect("advance Copy snapshot operation");
      }

      sqlx::query("UPDATE docs SET title = 'New source title', updated_at = now() WHERE id = $1")
        .bind(source_doc_id)
        .execute(&pool)
        .await
        .expect("source metadata write remains available after staging");
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3, 2)",
      )
      .bind(source_doc_id)
      .bind(source_workspace_id)
      .bind(vec![9_u8, 9])
      .execute(&pool)
      .await
      .expect("source payload write remains available after staging");

      let service = WorkspaceContentCopyPublicationService::new(
        repository.clone(),
        repository.clone(),
        Arc::new(NoReuseReconcileSource),
        storage.clone(),
        publisher.clone(),
      );
      service
        .publish(&record, "copy-snapshot-test")
        .await
        .expect("publish the confirmed immutable Copy snapshot");
      let batches = publisher.batches.lock().expect("recording publisher lock");
      let WorkspaceContentPublicationObject::Document { title, yjs_update, .. } = &batches[0].objects[0] else {
        panic!("Copy snapshot must publish a document object");
      };
      assert_eq!(title, "Old source title");
      assert_eq!(yjs_update, &staged_bytes);
      drop(batches);

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
        .bind(record.id)
        .execute(&pool)
        .await
        .expect("delete Copy snapshot operation");
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id]).await;
    },
  );
}

#[test]
fn copy_folder_clones_bound_overview_document_and_projects_overview_doc_id() {
  helpers::block_on_large_stack(
    "copy_folder_clones_bound_overview_document_and_projects_overview_doc_id",
    || async {
      let (_app, pool, auth, api_state) = helpers::setup_app_with_state().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_copy_ovw_actor").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      use futures_util::FutureExt;
      let outcome = std::panic::AssertUnwindSafe(async {
        seed_organizer_root(&pool, source_workspace_id, actor_id).await;
        seed_organizer_root(&pool, target_workspace_id, actor_id).await;

        let doc = api_state.doc().clone();
        let organizer = OrganizerService::new(doc.clone());
        let folder_id = Uuid::new_v4().to_string();
        organizer
          .create_folder(
            source_workspace_id,
            CreateOrganizerFolder {
              id: folder_id.clone(),
              parent_id: None,
              name: "Folder With Overview".into(),
              index: None,
            },
          )
          .await
          .expect("create source folder");

        let overview_lifecycle = api_state.workspace_overview_lifecycle_service().unwrap();
        let (source_overview, _) = overview_lifecycle
          .create_overview_document(actor_id, source_workspace_id, Some(&folder_id))
          .await
          .expect("create folder overview");
        let source_overview_ext = source_overview.reference.resource_id().to_string();
        let overview_yjs = yjs::markdown_to_yjs("Folder Overview", "Copied overview body").unwrap();
        doc
          .push_external_update_raw(
            source_workspace_id,
            myoxus_domain::document_key::DocumentKey::parse(&source_overview_ext).unwrap(),
            overview_yjs.clone(),
            myoxus_application::doc::DocSpaceKind::Workspace,
          )
          .await
          .expect("write overview body");

        let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
          pool.clone(),
          crate::helpers::database_starter_catalog(),
        ));
        let storage_root = tempfile::tempdir().expect("temp storage");
        let storage = Arc::new(StorageAdapter::new_fs(storage_root.path().to_str().unwrap()).expect("storage adapter"));
        let publisher = Arc::new(PgWorkspaceContentCopyPublicationRepository::new(
          pool.clone(),
          storage.clone(),
          crate::helpers::database_starter_catalog(),
        ));
        let permissions = Arc::new(PermissionService::new(auth.clone()));
        let graph_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc.clone());
        let request = WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::Copy,
          source_workspace_id,
          target_workspace_id,
          selection: WorkspaceContentOperationSelection::Resources {
            resources: vec![resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Folder,
              &folder_id,
            )],
          },
          copy_document_acl: false,
          extract_workspace_name: None,
          git_sync_choice: None,
          link_entry_id: None,
          link_parent_id: None,
          link_index: None,
        };
        let draft_id = Uuid::new_v4();
        let prepared = graph_source
          .prepare(actor_id, draft_id, &request, Vec::new())
          .await
          .expect("prepare copy graph with folder overview");
        let graph = WorkspaceContentGraphBuilder
          .build(prepared.input)
          .expect("build copy graph");
        assert!(graph.blockers.is_empty(), "unexpected blockers: {:?}", graph.blockers);
        let mappings: Vec<WorkspaceContentIdMapping> = graph.mappings.iter().map(|m| m.mapping.clone()).collect();
        let overview_mapping = mappings
          .iter()
          .find(|m| {
            m.source.kind() == WorkspaceContentResourceKind::Document && m.source.resource_id() == source_overview_ext
          })
          .expect("graph_source must discover folder overview as an OwnedDependency")
          .clone();
        let folder_mapping = mappings
          .iter()
          .find(|m| m.source.kind() == WorkspaceContentResourceKind::Folder && m.source.resource_id() == folder_id)
          .expect("folder mapping")
          .clone();

        let authorized = WorkspaceContentAuthorizer::new(
          permissions.clone(),
          PgWorkspaceContentAuthorizationSource::new(pool.clone()),
        )
        .preflight(actor_id, graph, prepared.authorization_options)
        .await
        .expect("authorize copy");

        let mut record = operation(
          draft_id,
          Uuid::new_v4(),
          actor_id,
          source_workspace_id,
          target_workspace_id,
          &"a".repeat(64),
        );
        record.preview_revision = Some(authorized.revision);
        repository.create_or_get(record.clone()).await.unwrap();
        store_operation_request(&repository, &record, &mappings, None).await;
        let target_internal_id = Uuid::new_v5(
          &record.id,
          format!(
            "document:{}:{}",
            target_workspace_id,
            overview_mapping.target.resource_id()
          )
          .as_bytes(),
        );
        let source_projection = api_state
          .document_metadata_service()
          .unwrap()
          .get_projection_uncached(source_overview.doc_id, source_workspace_id)
          .await
          .unwrap();
        let mut metadata_json = serde_json::to_value(source_projection).unwrap();
        metadata_json["doc_id"] = serde_json::json!(target_internal_id);
        metadata_json["workspace_id"] = serde_json::json!(target_workspace_id);
        let plan = myoxus_application::workspace_content_operation::copy::prepare_native_reference_plan_with_resolver(
          &overview_mapping.source,
          &overview_yjs,
          &mappings,
          false,
          |addr| async move { Ok(Some(addr)) },
        )
        .await
        .unwrap();
        let body = serde_json::to_vec(&serde_json::json!({
          "schemaVersion": 3,
          "referencePlan": plan,
          "sourceHash": hex::encode(Sha256::digest(&overview_yjs)),
          "sourceDocId": source_overview.doc_id,
          "targetDocId": target_internal_id,
          "title": "Folder Overview",
          "yjsUpdateBase64": STANDARD.encode(&overview_yjs),
          "metadata": metadata_json,
          "tagIds": [],
        }))
        .unwrap();
        let hash = hex::encode(Sha256::digest(&body));
        let key = format!("workspace-content/{}/objects/{hash}", record.id);
        storage
          .write_blob(BlobWriteRequest {
            key: key.clone(),
            content_type: Some("application/json".into()),
            body: Bytes::from(body.clone()),
          })
          .await
          .unwrap();
        let entry = WorkspaceContentStagingEntry::new(
          record.id,
          0,
          overview_mapping.target.clone(),
          key,
          hash,
          body.len() as i64,
        )
        .unwrap();
        repository
          .store_manifest(record.id, &record.manifest_hash, &mappings, &[entry])
          .await
          .unwrap();
        for (from, to, owner_tag) in [
          (
            WorkspaceContentOperationStatus::Draft,
            WorkspaceContentOperationStatus::Previewed,
            None,
          ),
          (
            WorkspaceContentOperationStatus::Previewed,
            WorkspaceContentOperationStatus::Queued,
            None,
          ),
          (
            WorkspaceContentOperationStatus::Queued,
            WorkspaceContentOperationStatus::Running,
            Some("copy-ovw-test"),
          ),
        ] {
          if from == WorkspaceContentOperationStatus::Previewed {
            repository.store_execution_memberships(record.id, &[]).await.unwrap();
          }
          record = repository
            .transition(record.id, from, to, None, owner_tag)
            .await
            .unwrap();
        }

        let reconcile_source = Arc::new(
          myoxus_application::workspace_content_operation::reconcile::WorkspaceContentReconcileSourceService::new(
            None, None, None,
          ),
        );
        let service = WorkspaceContentCopyPublicationService::new(
        repository.clone(),
        repository.clone(),
        reconcile_source,
        storage.clone(),
        publisher.clone(),
      )
      .with_organizer(
        Arc::new(
          myoxus_application::workspace_content_operation::organizer_stage::WorkspaceContentOrganizerStageExecutor::new(
            repository.clone(),
            repository.clone(),
            doc.clone(),
            permissions,
            storage.clone(),
            Arc::new(PgWorkspaceContentRedirectRepository::new(pool.clone(), doc.clone())),
          ),
        ),
        Arc::new(
          myoxus_application::workspace_content_operation::publication::WorkspaceContentOrganizerRevisionService::new(
            doc.clone(),
          ),
        ),
      );
        let published = service
          .publish(&record, "copy-ovw-test")
          .await
          .expect("publish copy with folder overview");
        assert_eq!(published.status, WorkspaceContentOperationStatus::Succeeded);

        // Verify target overview binding, doc_kind='overview', read-only `overviewDocId` projection, and no Organizer link.
        let target_folder_id = folder_mapping.target.resource_id();
        let target_overview_ext = overview_mapping.target.resource_id();
        let copied_row = sqlx::query(
          "SELECT d.id, d.doc_kind, d.external_id, wod.folder_id
         FROM workspace_overview_documents wod
         JOIN docs d ON d.id = wod.doc_id
         WHERE wod.workspace_id = $1 AND wod.folder_id = $2 AND wod.folder_deleted_at IS NULL",
        )
        .bind(target_workspace_id)
        .bind(target_folder_id)
        .fetch_one(&pool)
        .await
        .expect("copied folder overview binding must exist in target workspace");
        assert_eq!(copied_row.get::<String, _>("doc_kind"), "overview");
        assert_eq!(copied_row.get::<String, _>("external_id"), target_overview_ext);

        {
          use myoxus_application::organizer::OrganizerDocumentPort;
          use yrs::{Map, ReadTxn, Transact, Update, updates::decoder::Decode};
          let target_org = doc.load_organizer_document(target_workspace_id).await.unwrap();
          let org_doc = yrs::Doc::new();
          org_doc
            .transact_mut()
            .apply_update(Update::decode_v1(&target_org).unwrap())
            .unwrap();
          let txn = org_doc.transact();
          let projected_ovw = txn
            .get_map(target_folder_id)
            .expect("copied target folder row")
            .get(&txn, "overviewDocId")
            .map(|v| v.to_string(&txn));
          assert_eq!(projected_ovw.as_deref(), Some(target_overview_ext));
        }
        let snapshot = organizer.snapshot(target_workspace_id).await.unwrap();
        assert!(
          snapshot.roots.iter().all(|n| n.children.is_empty()),
          "copied overview document must never be linked as an Organizer entry"
        );

        sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
          .bind(record.id)
          .execute(&pool)
          .await
          .unwrap();
      })
      .catch_unwind()
      .await;
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id]).await;
      if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
      }
    },
  );
}
