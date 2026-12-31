// SPDX-License-Identifier: AGPL-3.0-or-later
//! Extract publication, Git sync follow-up, and delegation persistence tests.

use super::*;

#[test]
fn extract_target_creation_is_hidden_atomic_and_replay_safe() {
  exercise_extract_publication(false, false, false, false, false, false);
}

#[test]
fn extract_git_publication_keeps_content_success_and_durable_retry_ownership() {
  exercise_extract_publication(false, false, true, false, false, false);
}

#[test]
fn extract_disconnect_preserves_git_files_until_permitted_scoped_cleanup() {
  exercise_extract_publication(false, false, true, true, false, false);
}

#[test]
fn extract_git_undo_reverses_only_its_scope_and_preserves_current_edits() {
  exercise_extract_publication(false, false, true, false, true, false);
  exercise_extract_publication(false, false, true, true, true, false);
}

#[test]
fn extract_followup_syncs_preserve_moved_and_detached_ownership() {
  exercise_extract_publication(false, false, true, false, false, true);
  exercise_extract_publication(false, false, true, true, false, true);
}

#[test]
fn extract_ou_manager_publication_survives_revocation_and_preserves_start_snapshot() {
  exercise_extract_publication(true, false, false, false, false, false);
}

#[test]
fn extract_workspace_manager_inherits_owner_memberships_and_survives_source_revocation() {
  exercise_extract_publication(false, true, false, false, false, false);
}

#[allow(clippy::too_many_arguments)]
async fn assert_extract_followup_syncs(
  pool: &sqlx::PgPool,
  state: &myoxus_api::state::ApiState,
  storage: &dyn myoxus_application::ports::BlobStoragePort,
  docs: &DocService,
  actor: Uuid,
  source: Uuid,
  target: Uuid,
  source_profile: Uuid,
  target_profile: Option<Uuid>,
  moved_doc: Uuid,
  remote: &git2::Repository,
  directory: &std::path::Path,
) {
  let tree = remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
  let mut files = std::collections::BTreeMap::new();
  tree
    .walk(git2::TreeWalkMode::PreOrder, |root, entry| {
      if let Ok(blob) = remote.find_blob(entry.id()) {
        files.insert(format!("{root}{}", entry.name().unwrap()), blob.content().to_vec());
      }
      git2::TreeWalkResult::Ok
    })
    .unwrap();
  let retained = docs
    .create_page_lifecycle(source, actor, Some("Retained after extraction".into()), None)
    .await
    .unwrap()
    .document;
  let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
  let ids = std::iter::once(source_profile)
    .chain(target_profile)
    .collect::<Vec<_>>();
  let identity = || async {
    let mut rows = Vec::new();
    for table in [
      "git_sync_bindings",
      "git_sync_file_baselines",
      "git_sync_scope_exclusions",
    ] {
      let query = format!("SELECT to_jsonb(t) FROM {table} t WHERE profile_id=ANY($1) ORDER BY to_jsonb(t)::text");
      rows.push(
        sqlx::query_scalar::<_, serde_json::Value>(sqlx::AssertSqlSafe(query.as_str()))
          .bind(&ids)
          .fetch_all(pool)
          .await
          .unwrap(),
      );
    }
    rows.push(
      sqlx::query_scalar::<_, serde_json::Value>(
        "SELECT to_jsonb(e) FROM workspace_content_extract_targets e WHERE target_workspace_id=$1",
      )
      .bind(target)
      .fetch_all(pool)
      .await
      .unwrap(),
    );
    rows
  };
  let before = identity().await;
  let cutoff = store.history_retention_cutoff(7).await.unwrap();
  for profile in &ids {
    let expired = Uuid::new_v4();
    for (id, days) in [(expired, 30), (Uuid::new_v4(), 20)] {
      sqlx::query(
        "INSERT INTO git_sync_runs(id,profile_id,direction,status,started_at,finished_at)
        VALUES($1,$2,'MyoxusToGit','Failed',now()-make_interval(days=>$3),now()-make_interval(days=>$3))",
      )
      .bind(id)
      .bind(profile)
      .bind(days)
      .execute(pool)
      .await
      .unwrap();
    }
    store.cleanup_auxiliary_history(*profile, cutoff, 1_000).await.unwrap();
    assert!(
      store
        .cleanup_terminal_runs(*profile, cutoff, 1_000)
        .await
        .unwrap()
        .deleted_rows()
        > 0
    );
    assert!(matches!(
      store.get_run(expired).await,
      Err(myoxus_infrastructure::git_sync::GitSyncStoreError::NotFound)
    ));
  }
  assert_eq!(
    identity().await,
    before,
    "history expiry must not mutate receipt-owned bindings, baselines or scope fences"
  );
  let mut original = Vec::new();
  // The existing deterministic runner port accepts a valid, isolated URL. It
  // needs no public network or a new local-file exception in product admission.
  for id in &ids {
    original.push(store.get_profile(*id).await.unwrap());
    sqlx::query("UPDATE git_sync_profiles SET repo_url=$2,sync_direction='MyoxusToGit' WHERE id=$1")
      .bind(id)
      .bind(format!("https://extract.test/{source}.git"))
      .execute(pool)
      .await
      .unwrap();
  }
  let config = myoxus_api::git_sync_engine::runner::RunnerConfig {
    overview_service: state.workspace_overview_service(),
    repo_base_dir: directory.join("followup-mirrors"),
    crypto_key: state.config.crypto.private_key.clone(),
    min_free_disk_mb: 0,
    max_mirror_storage_mb: 0,
    ..Default::default()
  };
  let outputs = crate::git_sync_runner_harness_test::sync_extracted_tree(pool, &config, storage, &ids, &files).await;
  for profile in original {
    sqlx::query("UPDATE git_sync_profiles SET repo_url=$2,sync_direction=$3 WHERE id=$1")
      .bind(profile.id)
      .bind(profile.repo_url)
      .bind(profile.sync_direction.to_string())
      .execute(pool)
      .await
      .unwrap();
  }
  let prefix = "content/extracted-folder/";
  for (path, bytes) in &files {
    if path.starts_with(prefix) {
      assert_eq!(
        outputs[0].get(path),
        Some(bytes),
        "source run must not rewrite/reimport/delete delegated or detached {path}"
      );
    }
  }
  let retained_path: String = sqlx::query_scalar(
    "SELECT repo_path FROM git_sync_document_bindings WHERE profile_id=$1 AND doc_id=$2 AND NOT tombstone",
  )
  .bind(source_profile)
  .bind(retained.id)
  .fetch_one(pool)
  .await
  .unwrap();
  assert!(
    outputs[0].contains_key(&retained_path),
    "the source still publishes its own remaining content"
  );
  assert_eq!(
    sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM docs WHERE id=$1")
      .bind(moved_doc)
      .fetch_one(pool)
      .await
      .unwrap(),
    target
  );
  let source_manifest: GitSyncManifest =
    serde_json::from_slice(outputs[0].get(".myoxus/git-sync-manifest.json").unwrap()).unwrap();
  assert!(!source_manifest.documents.iter().any(|entry| entry.doc_id == moved_doc));
  if let Some(target_profile_id) = target_profile {
    let target_files = &outputs[1];
    for (path, bytes) in &outputs[0] {
      if !path.starts_with(prefix) {
        assert_eq!(
          target_files.get(path),
          Some(bytes),
          "target run must not change the remaining source scope"
        );
      }
    }
    let current_path: String = sqlx::query_scalar(
      "SELECT repo_path FROM git_sync_document_bindings WHERE profile_id=$1 AND doc_id=$2 AND NOT tombstone",
    )
    .bind(target_profile_id)
    .bind(moved_doc)
    .fetch_one(pool)
    .await
    .unwrap();
    let body = std::str::from_utf8(target_files.get(&current_path).unwrap()).unwrap();
    assert!(
      body.contains("Body survives equal attachments"),
      "only the target publishes current local content, not the old captured Git body: {current_path}: {body}"
    );
    let manifest: GitSyncManifest = serde_json::from_slice(
      target_files
        .get("content/extracted-folder/.myoxus/git-sync-manifest.json")
        .unwrap(),
    )
    .unwrap();
    assert_eq!(manifest.workspace_id, target);
    assert!(manifest.documents.iter().any(|entry| entry.doc_id == moved_doc));
  }
}

fn exercise_extract_publication(
  ou_owned: bool,
  direct_manager: bool,
  git_enabled: bool,
  disconnect: bool,
  undo: bool,
  followup: bool,
) {
  helpers::block_on_large_stack("extract_publication", move || async move {
    // Retain safe publication phases/reasons when an invariant fails.
    let _trace_guard = tracing::subscriber::set_default(
      tracing_subscriber::fmt()
        .with_max_level(tracing::Level::WARN)
        .with_test_writer()
        .finish(),
    );
    let (_app, pool, auth, api_state) = helpers::setup_app_with_state().await;
    let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_extract_owner").await;
    let workspace_owner_id = if direct_manager {
      helpers::seed_user(&pool, &auth, "xws_extract_workspace_owner").await.0
    } else {
      actor_id
    };
    let source_workspace_id = helpers::create_workspace(&pool, workspace_owner_id).await;
    if direct_manager {
      sqlx::query("INSERT INTO workspace_memberships (workspace_id, user_id, role, status) VALUES ($1, $2, 'Manager', 'Accepted')")
        .bind(source_workspace_id).bind(actor_id).execute(&pool).await.expect("seed direct workspace manager");
    }
    let permission = Arc::new(PermissionService::new(auth.clone()));
    let mut organization_fixture = None;
    let owner = if ou_owned {
      let organization_id = helpers::default_organization_id(&pool).await;
      let type_id = helpers::preset_unit_type_id(&pool, "team").await;
      let unit_id =
        helpers::create_organization_unit(&pool, organization_id, type_id, None, "Extract manager unit").await;
      helpers::make_manager_of(&pool, actor_id, unit_id).await;
      let previous_policy: bool =
        sqlx::query_scalar("SELECT manager_can_create_workspaces FROM organization_policy WHERE organization_id = $1")
          .bind(organization_id)
          .fetch_one(&pool)
          .await
          .expect("original OU creation policy");
      sqlx::query("UPDATE organization_policy SET manager_can_create_workspaces = false WHERE organization_id = $1")
        .bind(organization_id)
        .execute(&pool)
        .await
        .expect("ordinary creation policy is not an extraction prerequisite");
      sqlx::query("UPDATE workspaces SET owner_user_id = NULL, owner_principal_type = 'ou', owner_principal_id = $2, management_unit_id = $2 WHERE id = $1")
        .bind(source_workspace_id).bind(unit_id).execute(&pool).await.expect("OU-owned source");
      sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2")
        .bind(source_workspace_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("manager has no direct workspace membership");
      sqlx::query(
        "INSERT INTO organization_unit_workspace (unit_id, workspace_id, relationship) VALUES ($1, $2, 'owner')",
      )
      .bind(unit_id)
      .bind(source_workspace_id)
      .execute(&pool)
      .await
      .expect("source OU owner link");
      organization_fixture = Some((organization_id, unit_id, previous_policy));
      WorkspaceContentOwnerPrincipal {
        principal_type: OwnerPrincipalType::Ou,
        principal_id: unit_id,
      }
    } else {
      WorkspaceContentOwnerPrincipal {
        principal_type: OwnerPrincipalType::User,
        principal_id: workspace_owner_id,
      }
    };
    use futures_util::FutureExt;
    let target_workspace_id = Uuid::new_v4();
    let mut fixture_workspaces = vec![source_workspace_id, target_workspace_id];
    let mut fixture_operations = Vec::new();
    let git_directory = tempfile::tempdir().unwrap();
    let outcome = std::panic::AssertUnwindSafe(async {
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, title, is_workspace_root, doc_kind, created_by, updated_by)
       VALUES ($1, $1, 'Extract source', true, 'system', $2, $2)",
    )
    .bind(source_workspace_id)
    .bind(actor_id)
    .execute(&pool)
    .await
    .expect("seed source root");
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $1, $2, 1)",
    )
    .bind(source_workspace_id)
    .bind(yjs::create_initial_workspace_doc("Extract source"))
    .execute(&pool)
    .await
    .expect("seed source root update");
    let folder_id = Uuid::new_v4().to_string();
    let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
    let organizer_service = OrganizerService::new(doc_service.clone());
    organizer_service
      .create_folder(
        source_workspace_id,
        CreateOrganizerFolder {
          id: folder_id.clone(),
          parent_id: None,
          name: "Extracted Folder".to_string(),
          index: Some("a0".to_string()),
        },
      )
      .await
      .expect("create Extract source folder");
    let overview_lifecycle = api_state.workspace_overview_lifecycle_service().unwrap();
    let (folder_overview, _) = overview_lifecycle
      .create_overview_document(actor_id, source_workspace_id, Some(&folder_id))
      .await
      .expect("create folder overview bound to extracted folder");
    let folder_overview_ext = folder_overview.reference.resource_id().to_string();
    sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($2, $1, 'Owner') ON CONFLICT DO NOTHING")
      .bind(folder_overview.doc_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed Extract folder overview permission");
    let document_id = Uuid::new_v4();
    let document_key = Uuid::new_v4().to_string();
    let blob_key = "extract-attachment.bin";
    let equal_blob_key = "extract-equal-attachment.bin";
    sqlx::query(
      "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
       VALUES ($1, $2, $3, 'Extracted document', $4, $4)",
    )
    .bind(document_id)
    .bind(source_workspace_id)
    .bind(&document_key)
    .bind(actor_id)
    .execute(&pool)
    .await
    .expect("seed Extract document");
    let tag_id = Uuid::new_v4();
    sqlx::query("INSERT INTO workspace_tags (id,workspace_id,name,slug,color_role) VALUES ($1,$2,'Extract Tag','extract-tag','tag.blue')")
      .bind(tag_id).bind(source_workspace_id).execute(&pool).await.unwrap();
    sqlx::query(
      "INSERT INTO workspace_tag_document_assignments (workspace_id,doc_id,tag_id,position) VALUES ($1,$2,$3,0)",
    )
    .bind(source_workspace_id)
    .bind(document_id)
    .bind(tag_id)
    .execute(&pool)
    .await
    .unwrap();
    sqlx::query(
      "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
       VALUES ($1, $2, $3, 1)",
    )
    .bind(document_id)
    .bind(source_workspace_id)
    .bind(yjs::append_imported_attachments(&yjs::markdown_to_yjs("Extracted document","Body survives equal attachments").unwrap(),
      &[blob_key,equal_blob_key].map(|key| yjs::ImportedAttachment {source_id:key.into(),name:key.into(),mime:"application/octet-stream".into(),size:18})).unwrap())
    .execute(&pool)
    .await
    .expect("seed Extract document update");
    sqlx::query(
      "INSERT INTO doc_user_permissions (user_id, doc_id, role)
       VALUES ($2, $1, 'Owner')",
    )
    .bind(document_id)
    .bind(actor_id)
    .execute(&pool)
    .await
    .expect("seed Extract document permission");
    organizer_service
      .create_link(
        source_workspace_id,
        CreateOrganizerLink {
          id: Uuid::new_v4().to_string(),
          parent_id: folder_id.clone(),
          link_type: OrganizerLinkType::Doc,
          target_id: document_key.clone(),
          target_workspace_id: None,
          index: Some("a1".to_string()),
        },
      )
      .await
      .expect("link Extract document");
    let organizer_snapshot = organizer_service
      .snapshot(source_workspace_id)
      .await
      .expect("snapshot Extract source organizer");
    let folder = resource(
      source_workspace_id,
      WorkspaceContentResourceKind::Folder,
      folder_id.clone(),
    );
    let planned_operation_id = Uuid::new_v4();
    let graph = WorkspaceContentGraphBuilder
      .build(WorkspaceContentGraphInput {
        operation_id: planned_operation_id,
        kind: WorkspaceContentOperationKind::ExtractFolder,
        source_workspace_id,
        target_workspace_id,
        selection: WorkspaceContentSelection::FolderSubtree {
          organizer: organizer_snapshot,
          folder_id: folder_id.clone(),
        },
        resources: vec![
          WorkspaceContentGraphResource {
        database_system_role: None,
            resource: folder,
            permission_resource_id: None,
            revision: "extract-folder-revision".to_string(),
            display_name: Some("Extracted Folder".to_string()),
            schema_revision: None,
            persistence_relations: vec!["doc_updates".to_string()],
            publicly_shared: false,
            tag_archived: false,
          },
          WorkspaceContentGraphResource {
        database_system_role: None,
            resource: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              document_key.clone(),
            ),
            permission_resource_id: Some(document_id),
            revision: "extract-document-revision".to_string(),
            display_name: Some("Extracted document".to_string()),
            schema_revision: None,
            persistence_relations: vec!["docs".to_string()],
            publicly_shared: false,
            tag_archived: false,
          },
          WorkspaceContentGraphResource {
        database_system_role: None,
            resource: resource(source_workspace_id, WorkspaceContentResourceKind::Blob, blob_key),
            permission_resource_id: None,
            revision: "extract-blob-revision".to_string(),
            display_name: Some("Extract attachment".to_string()),
            schema_revision: None,
            persistence_relations: vec!["blobs".to_string()],
            publicly_shared: false,
            tag_archived: false,
          },
          WorkspaceContentGraphResource {
        database_system_role: None,
            resource: resource(source_workspace_id,WorkspaceContentResourceKind::Blob,equal_blob_key),
            permission_resource_id:None,revision:"extract-equal-blob".into(),display_name:Some("Equal bytes".into()),
            schema_revision:None,persistence_relations:vec!["blobs".into()],publicly_shared:false,tag_archived:false,
          },
          WorkspaceContentGraphResource {
            database_system_role: None,
            resource: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              folder_overview_ext.clone(),
            ),
            permission_resource_id: Some(folder_overview.doc_id),
            revision: "extract-overview-revision".to_string(),
            display_name: Some("Extracted Folder".to_string()),
            schema_revision: None,
            persistence_relations: vec!["docs".to_string(), "workspace_overview_documents".to_string()],
            publicly_shared: false,
            tag_archived: false,
          },
          WorkspaceContentGraphResource {
        database_system_role: None,
            resource: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Tag,
              tag_id.to_string(),
            ),
            permission_resource_id: None,
            revision: "extract-tag-revision".into(),
            display_name: Some("Extract Tag".into()),
            schema_revision: None,
            persistence_relations: vec!["workspace_tags".into()],
            publicly_shared: false,
            tag_archived: false,
          },
        ],
        references: vec![
          WorkspaceContentGraphReference {
            relation: "workspace_overview_documents".to_string(),
            source: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Folder,
              folder_id.clone(),
            ),
            target: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              folder_overview_ext.clone(),
            ),
            purpose: WorkspaceContentReferencePurpose::OwnedDependency,
            target_exists: true,
          },
          WorkspaceContentGraphReference {
            relation: "blobs".to_string(),
            source: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              document_key.clone(),
            ),
            target: resource(source_workspace_id, WorkspaceContentResourceKind::Blob, blob_key),
            purpose: WorkspaceContentReferencePurpose::OwnedDependency,
            target_exists: true,
          },
          WorkspaceContentGraphReference {
            relation:"blobs".into(),source:resource(source_workspace_id,WorkspaceContentResourceKind::Document,&document_key),
            target:resource(source_workspace_id,WorkspaceContentResourceKind::Blob,equal_blob_key),
            purpose:WorkspaceContentReferencePurpose::OwnedDependency,target_exists:true,
          },
          WorkspaceContentGraphReference {
            relation: "workspace_tag_document_assignments".into(),
            source: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Document,
              document_key.clone(),
            ),
            target: resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Tag,
              tag_id.to_string(),
            ),
            purpose: WorkspaceContentReferencePurpose::OwnedDependency,
            target_exists: true,
          },
        ],
        target_definitions: Vec::new(),
        target_resource_ids: Vec::new(),
        mapping_overrides: Vec::new(),

      })
      .expect("valid Extract graph");
    let mappings = graph
      .mappings
      .iter()
      .map(|mapping| mapping.mapping.clone())
      .collect::<Vec<_>>();
    let target_blob_key=mappings.iter().find(|m|m.source.kind()==WorkspaceContentResourceKind::Blob && m.source.resource_id()==blob_key).unwrap().target.resource_id().to_string();
    let shared_target_key=mappings.iter().find(|m|m.source.kind()==WorkspaceContentResourceKind::Blob && m.source.resource_id()==equal_blob_key).unwrap().target.resource_id().to_string();
    let authorizer = WorkspaceContentAuthorizer::new(
      permission.clone(),
      PgWorkspaceContentAuthorizationSource::new(pool.clone()),
    );
    let root_configuration = configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
      folder_ids: Some(Some(vec![folder_id.clone()])),
      register_presentation: Some(Some(overview_columns("status"))), ..Default::default()
    }).await;
    let overview_before = root_configuration.clone();
    let workspace_store = SqlxWorkspaceStore::new(pool.clone(), crate::helpers::database_starter_catalog());
    let options = WorkspaceContentAuthorizationOptions {
      overview: Some(WorkspaceContentOverviewSnapshot {
        source: WorkspaceContentOverviewState::from_workspace(
          source_workspace_id,
          overview_before.overview_revision,
          overview_before.overview_settings.clone(),
        ),
        target: None,
        extracted_folder_id: Some(folder_id.clone()),
      }),
      copy_document_acl: false,
      extract_target_principal: Some(owner.clone()),
      ..Default::default()
    };
    let authorized = authorizer
      .preflight(actor_id, graph.clone(), options.clone())
      .await
      .expect("authorize extraction through the central effective role");
    assert!(authorized.blockers.is_empty());
    let preview_revision = authorized.revision.clone();
    let now = Utc::now();
    let draft = WorkspaceContentOperationRecord {
      id: planned_operation_id,
      idempotency_id: Uuid::new_v4(),
      actor_id,
      kind: WorkspaceContentOperationKind::ExtractFolder,
      source_workspace_id,
      target_workspace_id: None,
      status: WorkspaceContentOperationStatus::Draft,
      preview_revision: Some(preview_revision.clone()),
      manifest_hash: hex::encode(Sha256::digest(graph.revision.as_bytes())),
      error: None,
      diagnostic_instance_id: None,
      created_at: now,
      updated_at: now,
    };
    fixture_operations.push(draft.id);
    let repository = PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
    repository.create_or_get(draft.clone()).await.expect("create Extract");
    repository
      .store_request(
        draft.id,
        &WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::ExtractFolder,
          source_workspace_id,
          target_workspace_id,
          selection: WorkspaceContentOperationSelection::FolderSubtree {
            folder_id: folder_id.clone(),
          },
          copy_document_acl: false,
          extract_workspace_name: Some("Extracted Folder".to_string()), git_sync_choice: None,
          link_entry_id: None,
          link_parent_id: None,
          link_index: None,
        },
        None,
      )
      .await
      .expect("store Extract request with reserved target");
    let previewed = repository
      .transition(
        draft.id,
        WorkspaceContentOperationStatus::Draft,
        WorkspaceContentOperationStatus::Previewed,
        None,
        None,
      )
      .await
      .expect("preview Extract");
    let name = WorkspaceName::parse("Extracted Folder").expect("valid target name");
    let created = WorkspaceContentExtractTargetService::new(repository.clone())
      .create(previewed.clone(), name.clone(), authorized.clone())
      .await
      .expect("create hidden Extract target");
    assert_eq!(created.workspace_id, target_workspace_id);
    repository
      .store_manifest(draft.id, &draft.manifest_hash, &mappings, &[])
      .await
      .expect("store Extract manifest after its isolated target exists");

    let target = sqlx::query(
      "SELECT lifecycle_state, lifecycle_owner_kind, lifecycle_owner_id,
              owner_principal_type::text AS owner_principal_type, owner_principal_id
         FROM workspaces WHERE id = $1",
    )
    .bind(target_workspace_id)
    .fetch_one(&pool)
    .await
    .expect("load hidden target");
    assert_eq!(target.get::<String, _>("lifecycle_state"), "extracting");
    assert_eq!(
      target.get::<Option<String>, _>("lifecycle_owner_kind").as_deref(),
      Some("workspace_content")
    );
    assert_eq!(target.get::<Option<Uuid>, _>("lifecycle_owner_id"), Some(draft.id));
    assert_eq!(
      target.get::<String, _>("owner_principal_type"),
      owner.principal_type.as_str()
    );
    assert_eq!(
      target.get::<Option<Uuid>, _>("owner_principal_id"),
      Some(owner.principal_id)
    );
    assert_eq!(
      sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM workspace_memberships
          WHERE workspace_id = $1 AND user_id = $2 AND role = 'Owner' AND status = 'Accepted'",
      )
      .bind(target_workspace_id)
      .bind(actor_id)
      .fetch_one(&pool)
      .await
      .unwrap(),
      if ou_owned || direct_manager { 0 } else { 1 }
    );
    assert!(
      sqlx::query_scalar::<_, Vec<u8>>(
        "SELECT payload FROM doc_updates WHERE workspace_id = $1 AND doc_id = $1 AND sequence = 1",
      )
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("initial target root update")
      .len()
        > 8,
      "Extract root must be a materialized Yjs update, not an empty placeholder"
    );

    let replay = WorkspaceContentExtractTargetService::new(PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog()))
      .create(previewed, name, authorized)
      .await
      .expect("exact replay from a fresh repository instance");
    assert_eq!(replay, created);
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_content_extract_targets WHERE operation_id = $1")
        .bind(draft.id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      1
    );

    repository
      .store_manifest(draft.id, &draft.manifest_hash, &mappings, &[])
      .await
      .expect("persist Extract mapping manifest");
    let queued = repository
      .transition(
        draft.id,
        WorkspaceContentOperationStatus::Previewed,
        WorkspaceContentOperationStatus::Queued,
        None,
        None,
      )
      .await
      .expect("queue Extract");
    let running = repository
      .transition(
        draft.id,
        WorkspaceContentOperationStatus::Queued,
        WorkspaceContentOperationStatus::Running,
        None,
        Some("extract-publication-test"),
      )
      .await
      .expect("claim Extract");
    assert_eq!(queued.target_workspace_id, Some(target_workspace_id));
    let repository = Arc::new(repository);
    let storage_root = tempfile::tempdir().expect("temporary Extract storage");
    let storage = Arc::new(
      StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path"))
        .expect("Extract publication storage"),
    );
    let blob_bytes = Bytes::from_static(b"extract attachment");
    sqlx::query(
      "INSERT INTO blobs (workspace_id, key, size, mime, status)
       VALUES ($1, $2, $3, 'application/octet-stream', 'completed')",
    )
    .bind(source_workspace_id)
    .bind(blob_key)
    .bind(i64::try_from(blob_bytes.len()).expect("bounded fixture"))
    .execute(&pool)
    .await
    .expect("seed Extract Blob metadata");
    storage
      .write_blob(BlobWriteRequest {
        key: format!("{source_workspace_id}/{blob_key}"),
        content_type: Some("application/octet-stream".to_string()),
        body: blob_bytes.clone(),
      })
      .await
      .expect("seed Extract Blob payload");
    sqlx::query("INSERT INTO blobs(workspace_id,key,size,mime,status) VALUES($1,$2,$3,'application/octet-stream','completed')")
      .bind(source_workspace_id).bind(equal_blob_key).bind(blob_bytes.len() as i64).execute(&pool).await.unwrap();
    storage.write_blob(BlobWriteRequest{key:format!("{source_workspace_id}/{equal_blob_key}"),content_type:Some("application/octet-stream".into()),body:blob_bytes.clone()}).await.unwrap();
    let transfer = WorkspaceContentMovePublicationService::new(
      repository.clone(),
      repository.clone(),
      permission.clone(),
      repository.clone(),
      repository.clone(),
      doc_service.clone(),
      Arc::new(PgWorkspaceContentMovePublicationRepository::new(
        pool.clone(),
        storage.clone(), crate::helpers::database_starter_catalog())),
      "extract-publication-test".to_string(),
    )
    .with_extract(repository.clone(), storage.clone());
    assert_eq!(
      permission
        .get_effective_workspace_role(actor_id, target_workspace_id)
        .await
        .expect("ordinary target access"),
      None,
      "an unpublished target must remain hidden from ordinary workspace authorization"
    );
    assert_eq!(
      repository
        .extract_target_owner(&running)
        .await
        .expect("owned target principal"),
      Some(owner.clone())
    );
    let mut unrelated_operation = running.clone();
    unrelated_operation.id = Uuid::new_v4();
    assert_eq!(
      repository
        .extract_target_owner(&unrelated_operation)
        .await
        .expect("other operation denied"),
      None
    );
    let mut unrelated_actor = running.clone();
    unrelated_actor.actor_id = Uuid::new_v4();
    assert_eq!(
      repository
        .extract_target_owner(&unrelated_actor)
        .await
        .expect("other actor denied"),
      None
    );

    if let Some((organization_id, unit_id, _)) = organization_fixture {
      assert!(
        !api_state.workspace()
          .list_workspaces(actor_id)
          .await
          .expect("manager discovery")
          .iter().any(|workspace| workspace.id == target_workspace_id)
      );
      sqlx::query("UPDATE organization_unit_member SET role = 'member' WHERE unit_id = $1 AND user_id = $2")
        .bind(unit_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("revoke OU manager role");
      sqlx::query("UPDATE organization_policy SET manager_can_create_workspaces = false WHERE organization_id = $1")
        .bind(organization_id)
        .execute(&pool)
        .await
        .expect("revoke OU creation policy");
    } else if !git_enabled {
      sqlx::query("UPDATE workspace_memberships SET role = 'Reader' WHERE workspace_id = $1 AND user_id = $2")
        .bind(target_workspace_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("revoke target write capability");
      assert!(
        matches!(transfer.execute(running.clone()).await, Err(error) if error.failure.code == WorkspaceContentErrorCode::ExtractMembershipSnapshotChanged)
      );
      sqlx::query("UPDATE workspace_memberships SET role = $3 WHERE workspace_id = $1 AND user_id = $2")
        .bind(target_workspace_id)
        .bind(actor_id)
        .bind(if direct_manager { "Manager" } else { "Owner" })
        .execute(&pool)
        .await
        .expect("restore target membership snapshot");
    }
    sqlx::query("UPDATE workspaces SET lifecycle_owner_id = $2 WHERE id = $1")
      .bind(target_workspace_id)
      .bind(Uuid::new_v4())
      .execute(&pool)
      .await
      .expect("change target lifecycle owner");
    assert!(
      matches!(transfer.execute(running.clone()).await, Err(error) if error.failure.code == WorkspaceContentErrorCode::TransferForbidden)
    );
    sqlx::query("UPDATE workspaces SET lifecycle_owner_id = $2 WHERE id = $1")
      .bind(target_workspace_id)
      .bind(running.id)
      .execute(&pool)
      .await
      .expect("restore operation-owned target");

    // Freeze publication content before changing permissions. Neither the
    // worker replay nor the SQL publication may reinterpret actor authority.
    let mut git_descendant=None;
    let git_profile = if git_enabled {
      let profile_id = Uuid::new_v4();
      sqlx::query("INSERT INTO git_sync_profiles (id,workspace_id,owner_id,repo_url,branch,root_path,sync_direction,trigger_mode,auth_method,enabled)
        VALUES ($1,$2,$3,$4,'main','content/','GitToMyoxus','Manual','HttpsToken',true)")
        .bind(profile_id).bind(source_workspace_id).bind(actor_id)
        .bind(format!("file://{}",git_directory.path().join("remote.git").display()))
        .execute(&pool).await.unwrap();
      let credential_id=Uuid::new_v4();
      let encrypted=myoxus_infrastructure::crypto::encrypt(&api_state.config.crypto.private_key,br#"{"token":"local-fixture-not-a-secret"}"#).unwrap();
      sqlx::query("INSERT INTO git_sync_credentials (id,profile_id,auth_method,encrypted_data) VALUES ($1,$2,'HttpsToken',$3)")
        .bind(credential_id).bind(profile_id).bind(encrypted).execute(&pool).await.unwrap();
      sqlx::query("UPDATE git_sync_profiles SET credential_id=$2 WHERE id=$1")
        .bind(profile_id).bind(credential_id).execute(&pool).await.unwrap();
      let git_store=myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
      if undo {
        let workspace=helpers::create_workspace(&pool,actor_id).await;
        fixture_workspaces.push(workspace);
        let child=Uuid::new_v4();
        sqlx::query("INSERT INTO git_sync_profiles (id,workspace_id,owner_id,repo_url,branch,root_path,manifest_path,sync_direction,trigger_mode,auth_method,enabled)
          VALUES ($1,$2,$3,$4,'main','content/extracted-folder/delegated','content/extracted-folder/delegated/.myoxus/git-sync-manifest.json','GitToMyoxus','Manual','HttpsToken',false)")
          .bind(child).bind(workspace).bind(actor_id).bind(format!("file://{}",git_directory.path().join("remote.git").display())).execute(&pool).await.unwrap();
        let fence = git_store
          .add_scope_exclusion(myoxus_infrastructure::git_sync::NewScopeExclusion {
            profile_id,
            repo_path: "content/extracted-folder/delegated",
            is_directory: true,
            destination_profile_id: Some(child),
            originating_operation_id: Uuid::new_v4(),
            expected_scope_revision: 0,
          })
          .await
          .unwrap();
        git_descendant=Some((child,fence));
      }
      let source = git_store.get_profile(profile_id).await.unwrap();
      let binding_id = Uuid::new_v4();
      let sync_id = Uuid::new_v4();
      let path = "content/extracted-folder/doc.md";
      sqlx::query("INSERT INTO git_sync_document_bindings (id,profile_id,workspace_id,doc_id,sync_id,repo_path)
        VALUES ($1,$2,$3,$4,$5,$6)")
        .bind(binding_id).bind(profile_id).bind(source_workspace_id).bind(document_id).bind(sync_id).bind(path)
        .execute(&pool).await.unwrap();
      let file_id = Uuid::new_v4();
      let file_hash = hex::encode(Sha256::digest(&blob_bytes));
      sqlx::query("INSERT INTO git_sync_file_bindings (id,profile_id,workspace_id,blob_key,repo_path,content_hash)
        VALUES ($1,$2,$3,$4,'content/extracted-folder/attachment.bin',$5)")
        .bind(file_id).bind(profile_id).bind(source_workspace_id).bind(blob_key).bind(&file_hash)
        .execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO git_sync_file_baselines (profile_id,blob_key,repo_path,content_hash) VALUES ($1,$2,'content/extracted-folder/attachment.bin',$3)")
        .bind(profile_id).bind(blob_key).bind(&file_hash).execute(&pool).await.unwrap();
      let shared_id=Uuid::new_v4();
      sqlx::query("INSERT INTO git_sync_file_bindings (id,profile_id,workspace_id,blob_key,repo_path,content_hash)
        VALUES ($1,$2,$3,$4,'content/shared.bin',$5)")
        .bind(shared_id).bind(profile_id).bind(source_workspace_id).bind(equal_blob_key).bind(&file_hash).execute(&pool).await.unwrap();
      let shared_path=myoxus_application::git_sync::export::asset_repo_path("content/extracted-folder",&shared_target_key,"application/octet-stream").unwrap().as_str().to_owned();
      let body="Accepted Git body; later target edits must not be exported here.\n\n![Shared](../shared.bin)\n\n![SharedRef][asset]\n\n[asset]: ../shared.bin \"kept title\"\n\n`[literal](../shared.bin)`\n";
      let markdown=myoxus_application::git_sync::export::compose_markdown_file(&myoxus_application::git_sync::export::ExportFrontmatter {
        sync_id,doc_id:document_id,workspace_id:source_workspace_id,title:"Extracted document".into(),
      },body);
      let marker=myoxus_application::workspace_overview::markdown::GIT_OVERVIEW_MARKER;
      let source_overview=format!("{marker}\n\n# Extract source\n\n[Extract source](README.md)\n\n- [Introduction reference](extracted-folder/README.md)\n\n## Folders\n\n- [Extracted Folder](extracted-folder/README.md)\n\n## Documents\n\n");
      let target_overview=format!("{marker}\n\n# Extracted Folder\n\n[Extract source](../README.md) / [Extracted Folder](README.md)\n\n## Documents\n\n| Title |\n| --- |\n| [Extracted document](doc.md) |\n");
      let mut manifest=GitSyncManifest::new(source_workspace_id,"captured".into(),vec![GitSyncManifestFolder {
        organizer_id:folder_id.clone(),parent_organizer_id:None,name:"Extracted Folder".into(),
        organizer_path:vec![folder_id.clone()],path:vec!["Extracted Folder".into()],repo_dir:None,
        overview:Some(GitSyncManifestOverview {repo_path:"content/extracted-folder/README.md".into(),content_hash:hex::encode(Sha256::digest(target_overview.as_bytes()))}),
      }],vec![GitSyncManifestDocument {doc_id:document_id,organizer_entry_id:None,organizer_folder_ids:vec![folder_id.clone()],
        repo_path:path.into(),title:"Extracted document".into(),content_hash:hex::encode(Sha256::digest(body.as_bytes())),source_format:None}]);
      manifest.overview=Some(GitSyncManifestOverview {repo_path:"content/README.md".into(),content_hash:hex::encode(Sha256::digest(source_overview.as_bytes()))});
      if disconnect && !undo {
        for child in ["edited","delegated"] {
          manifest.folders.push(GitSyncManifestFolder {organizer_id:child.into(),parent_organizer_id:Some(folder_id.clone()),
            organizer_path:vec![folder_id.clone(),child.into()],path:vec!["Extracted Folder".into(),child.into()],name:child.into(),repo_dir:None,
            overview:Some(GitSyncManifestOverview {repo_path:format!("content/extracted-folder/{child}/README.md"),
              content_hash:hex::encode(Sha256::digest(b"generated child"))})});
        }
      }
      let mut files=std::collections::BTreeMap::from([
        (path.to_owned(),markdown.into_bytes()),
        ("content/README.md".into(),source_overview.into_bytes()),
        ("content/extracted-folder/README.md".into(),target_overview.into_bytes()),
        ("content/extracted-folder/attachment.bin".into(),blob_bytes.to_vec()),
        ("content/shared.bin".into(),blob_bytes.to_vec()),
        (source.manifest_path.clone(),manifest.to_json().unwrap().into_bytes()),
      ]);
      if disconnect && !undo {
        for child in ["edited","delegated"] {
          files.insert(format!("content/extracted-folder/{child}/README.md"),b"generated child".to_vec());
        }
      }
      if undo {
        files.insert("content/extracted-folder/delegated/note.md".into(),b"independently delegated content".to_vec());
        files.insert("content/extracted-folder/delegated/.myoxus/git-sync-manifest.json".into(),b"independently delegated manifest".to_vec());
      }
      let remote=git2::Repository::init_bare(git_directory.path().join("remote.git")).unwrap();
      let local=git2::Repository::init_opts(git_directory.path().join("seed"),git2::RepositoryInitOptions::new().initial_head("main").unwrap()).unwrap();
      for (path,bytes) in &files {
        let destination=local.workdir().unwrap().join(path);
        std::fs::create_dir_all(destination.parent().unwrap()).unwrap();std::fs::write(destination,bytes).unwrap();
      }
      let mut index=local.index().unwrap();index.add_all(["*"],git2::IndexAddOption::DEFAULT,None).unwrap();index.write().unwrap();
      let tree=local.find_tree(index.write_tree().unwrap()).unwrap();
      let signature=git2::Signature::now("Git fixture","fixture@myoxus.test").unwrap();
      let oid=local.commit(Some("HEAD"),&signature,&signature,"accepted capture",&tree,&[]).unwrap();
      let baseline_hash=if disconnect {hex::encode(Sha256::digest(body.as_bytes()))} else {
        let imported=myoxus_application::markdown::markdown_to_yjs("Extracted document",body).unwrap();
        let normalized=myoxus_application::markdown::yjs_to_markdown(&imported).unwrap().unwrap();
        hex::encode(Sha256::digest(normalized.markdown.as_bytes()))
      };
      sqlx::query("UPDATE git_sync_document_bindings
         SET (baseline_content_hash, baseline_commit_oid, baseline_myoxus_updated_at, baseline_captured_at) = ($2,$3,now(),now())
         WHERE id = $1")
        .bind(binding_id).bind(&baseline_hash).bind(oid.to_string()).execute(&pool).await.unwrap();
      if disconnect {
        sqlx::query("INSERT INTO git_sync_conflicts (profile_id,binding_id,doc_id,repo_path,conflict_type) VALUES ($1,$2,$3,$4,'BothModified')")
          .bind(profile_id).bind(binding_id).bind(document_id).bind(path).execute(&pool).await.unwrap();
        let historic_run=Uuid::new_v4();
        sqlx::query("INSERT INTO git_sync_runs (id,profile_id,direction,trigger_source,status,finished_at,commit_after,observed_remote_oid) VALUES ($1,$2,'GitToMyoxus','Manual','Completed',now(),$3,$3)")
          .bind(historic_run).bind(profile_id).bind(oid.to_string()).execute(&pool).await.unwrap();
        for (key,repo_path) in [(blob_key,"content/extracted-folder/attachment.bin"),(equal_blob_key,"content/shared.bin")] {
          sqlx::query("INSERT INTO git_sync_file_conflicts (profile_id,run_id,blob_key,repo_path) VALUES ($1,$2,$3,$4)")
            .bind(profile_id).bind(historic_run).bind(key).bind(repo_path).execute(&pool).await.unwrap();
        }
        let history:i64=sqlx::query_scalar("INSERT INTO doc_histories (doc_id,workspace_id,snapshot) VALUES ($1,$2,$3) RETURNING id")
          .bind(document_id).bind(source_workspace_id).bind(vec![0u8]).fetch_one(&pool).await.unwrap();
        sqlx::query("INSERT INTO git_sync_history_capture_receipts (profile_id,activation_generation,history_id,workspace_id) VALUES ($1,1,$2,$3)")
          .bind(profile_id).bind(history).bind(source_workspace_id).execute(&pool).await.unwrap();
      }
      local.remote("origin",remote.path().to_str().unwrap()).unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
      remote.set_head("refs/heads/main").unwrap();
      let capture=myoxus_api::git_sync_engine::extract_capture::ExtractGitCapture::new(api_state.clone());
      let capture_paths=vec![path.into(),"content/extracted-folder/attachment.bin".into(),"content/shared.bin".into()];
      let verified=capture.capture(actor_id,&source,&folder_id,&capture_paths).await.unwrap().unwrap();
      assert_eq!(verified.head_oid,oid.to_string());
      let offline=git_directory.path().join("offline.git");
      std::fs::rename(remote.path(),&offline).unwrap();
      let cached=capture.capture(actor_id,&source,&folder_id,&capture_paths).await.unwrap().unwrap();
      assert_eq!(cached.head_oid,verified.head_oid,"an outage may reuse exact last-verified structural evidence");
      let mut stale=source.clone();stale.updated_at+=chrono::Duration::seconds(1);
      assert!(capture.capture(actor_id,&stale,&folder_id,&capture_paths).await.unwrap().is_none(),"configuration drift invalidates offline proof");
      std::fs::rename(&offline,git_directory.path().join("remote.git")).unwrap();
      let plan = myoxus_application::workspace_content_operation::WorkspaceContentGitSyncPlan {
        undo: None,
        target_configuration: Some(myoxus_application::workspace_content_operation::extract_git_profile_configuration(&source)),
        choice: if disconnect { myoxus_application::workspace_content_operation::WorkspaceContentGitSyncChoice::Disconnect }
          else { myoxus_application::workspace_content_operation::WorkspaceContentGitSyncChoice::Move },
        source_profile_id: profile_id, source_profile_owner_id: actor_id,
        source_profile_updated_at: source.updated_at, source_scope_revision: source.scope_revision,
        direction: source.sync_direction, trigger: source.trigger_mode, intended_enabled: source.enabled,
        repository: source.repo_url, branch: source.branch, source_root: source.root_path,
        source_manifest: source.manifest_path, target_root: "content/extracted-folder".into(),
        target_manifest: "content/extracted-folder/.myoxus/git-sync-manifest.json".into(),
        remote_oid: Some(oid.to_string()), observed_hashes: files.iter().map(|(path,bytes)|(path.clone(),hex::encode(Sha256::digest(bytes)))).collect(), manifest_inventory: Some(serde_json::to_value(manifest).unwrap()),
        documents: vec![myoxus_application::workspace_content_operation::WorkspaceContentGitSyncDocument {
          binding_id, doc_id: document_id, sync_id, repo_path: path.into(), content_hash: None,
          baseline_hash: Some(baseline_hash), baseline_repo_path: Some(path.into()), baseline_myoxus_path: Some(path.into()),
          source_format: myoxus_domain::git_sync::GitSyncSourceFormat::Markdown,
        }], files: vec![myoxus_application::workspace_content_operation::WorkspaceContentGitSyncFile {
          binding_id: file_id, blob_key: blob_key.into(), repo_path: "content/extracted-folder/attachment.bin".into(), content_hash: file_hash,
        }], shared_files: vec![myoxus_application::workspace_content_operation::WorkspaceContentGitSyncSharedFile {
          source:myoxus_application::workspace_content_operation::WorkspaceContentGitSyncFile {
            binding_id:shared_id,blob_key:equal_blob_key.into(),repo_path:"content/shared.bin".into(),content_hash:hex::encode(Sha256::digest(&blob_bytes)),
          },target_blob_key:shared_target_key.clone(),target_repo_path:shared_path,mime_type:"application/octet-stream".into(),file_size:blob_bytes.len() as i64,
        }], delegated_descendants: if let Some((_,fence))=&git_descendant {vec![myoxus_application::workspace_content_operation::WorkspaceContentGitSyncDelegation {
          repo_path:fence.repo_path.as_str().into(),is_directory:true,destination_profile_id:fence.destination_profile_id,
          originating_operation_id:fence.originating_operation_id,scope_revision:fence.scope_revision,
        }]} else if disconnect && !undo {vec![myoxus_application::workspace_content_operation::WorkspaceContentGitSyncDelegation {
          repo_path:"content/extracted-folder/delegated".into(),is_directory:true,destination_profile_id:None,originating_operation_id:draft.id,scope_revision:1,
        }]} else {vec![]},
      };
      // Exercise the SQL publication boundary directly; public admission remains
      // blocked until receipt-owned Undo is available.
      sqlx::query("UPDATE workspace_content_extract_targets SET git_sync_plan = $2 WHERE operation_id = $1")
        .bind(draft.id).bind(serde_json::to_value(plan).unwrap()).execute(&pool).await.unwrap();
      Some(profile_id)
    } else { None };
    sqlx::query("INSERT INTO workspace_doc_view_daily (workspace_id, doc_id, date, total_views) VALUES ($1, $2::text, CURRENT_DATE, 3)")
      .bind(source_workspace_id).bind(document_id).execute(&pool).await.expect("source views before admission");
    let admission_manifest = repository
      .prepare_move_revision_manifest(&running, &mappings)
      .await
      .expect("capture Extract content manifest");
    sqlx::query("UPDATE workspace_doc_view_daily SET total_views = 7 WHERE workspace_id = $1 AND doc_id = $2::text")
      .bind(source_workspace_id).bind(document_id).execute(&pool).await.expect("views after admission are not content changes");
    sqlx::query("INSERT INTO workspace_doc_view_daily (workspace_id, doc_id, date, total_views) VALUES ($1, $2::text, CURRENT_DATE - 1, 2)")
      .bind(source_workspace_id).bind(document_id).execute(&pool).await.expect("another view bucket cannot make publication stale");
    if !ou_owned {
      sqlx::query("UPDATE workspace_memberships SET role = 'Reader' WHERE workspace_id = $1 AND user_id = $2")
        .bind(source_workspace_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("change source membership after admission");
    }
    assert!(
      authorizer
        .preflight(actor_id, graph, options)
        .await
        .unwrap()
        .blockers
        .contains(&WorkspaceContentBlocker::PermissionDenied),
      "revocation must still deny a new extraction, not the admitted operation"
    );
    sqlx::query("UPDATE doc_user_permissions SET role = 'Reader' WHERE doc_id = $1 AND user_id = $2")
      .bind(document_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("edit live document grant after admission");
    sqlx::query("UPDATE docs SET default_role = 'none', updated_at = now() WHERE id = $1")
      .bind(document_id)
      .execute(&pool)
      .await
      .expect("edit document default permission");
    let live_metadata_revision: i64 = sqlx::query_scalar("SELECT metadata_revision FROM docs WHERE id = $1")
      .bind(document_id)
      .fetch_one(&pool)
      .await
      .unwrap();
    assert!(live_metadata_revision > admission_manifest.documents[0].metadata_revision);
    sqlx::query("INSERT INTO document_edit_capture_state(workspace_id,doc_id,dirty_revision,first_pending_at,configured_enabled,configured_interval_ms,lifecycle_active)
      VALUES($1,$2,1,now()-interval '1 hour',true,900000,true) ON CONFLICT(workspace_id,doc_id) DO UPDATE SET dirty_revision=1")
      .bind(source_workspace_id).bind(document_id).execute(&pool).await.unwrap();
    let published = transfer.execute(running.clone()).await.expect("publish Extract");
    assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT workspace_id FROM document_edit_capture_state WHERE doc_id=$1")
      .bind(document_id).fetch_one(&pool).await.unwrap(),target_workspace_id,"Extract reuses the same capture-intent transition");
    assert_eq!(sqlx::query_scalar::<_,Option<i64>>("SELECT last_captured_revision FROM document_edit_capture_state WHERE doc_id=$1")
      .bind(document_id).fetch_one(&pool).await.unwrap(),None,"Extract does not acknowledge an uncaptured revision");
    let tag_workspace: (Uuid, Uuid) = sqlx::query_as("SELECT a.workspace_id,t.workspace_id FROM workspace_tag_document_assignments a JOIN workspace_tags t ON t.id=a.tag_id WHERE a.doc_id=$1")
      .bind(document_id).fetch_one(&pool).await.unwrap();
    assert_eq!(tag_workspace, (target_workspace_id, target_workspace_id));
    assert!(
      sqlx::query_scalar::<_, i64>("SELECT metadata_revision FROM docs WHERE id = $1")
        .bind(document_id)
        .fetch_one(&pool)
        .await
        .unwrap()
        > live_metadata_revision,
      "publication must advance live metadata freshness, not restore the captured revision"
    );
    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT role FROM doc_user_permissions WHERE doc_id = $1 AND user_id = $2")
        .bind(document_id)
        .bind(actor_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      "Reader"
    );
    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT default_role FROM docs WHERE id = $1")
        .bind(document_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      "none"
    );
    if !ou_owned {
      assert_eq!(
        sqlx::query_scalar::<_, String>(
          "SELECT role FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2"
        )
        .bind(source_workspace_id)
        .bind(actor_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        "Reader",
        "completion must not restore source authority"
      );
      assert_eq!(
        sqlx::query_scalar::<_, String>(
          "SELECT role FROM workspace_memberships WHERE workspace_id = $1 AND user_id = $2"
        )
        .bind(target_workspace_id)
        .bind(actor_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
        if direct_manager { "Manager" } else { "Owner" },
        "the new workspace inherits the admission-time members"
      );
    }
    if let Some((organization_id, unit_id, _)) = organization_fixture {
      assert_eq!(
        permission
          .get_effective_workspace_role(actor_id, target_workspace_id)
          .await
          .unwrap(),
        Some(WorkspaceRole::Collaborator),
        "the demoted OU member keeps the workspace default after publication"
      );
      helpers::make_manager_of(&pool, actor_id, unit_id).await;
      sqlx::query("UPDATE organization_policy SET manager_can_create_workspaces = true WHERE organization_id = $1")
        .bind(organization_id)
        .execute(&pool)
        .await
        .expect("restore fixture creation policy");
    }
    assert_eq!(
      repository
        .extract_target_owner(&running)
        .await
        .expect("published target is no longer hidden"),
      None
    );
    assert_eq!(published.status, WorkspaceContentOperationStatus::Succeeded);
    let target_overview = workspace_store.get_workspace(target_workspace_id).await.unwrap().unwrap();
    assert_eq!(target_overview.overview_settings.register_presentation, root_configuration.overview_settings.register_presentation,
      "the selected folder inherits its original workspace default before becoming a root");
    assert_eq!(target_overview.overview_settings.folder_ids, None);
    assert!(!target_overview.overview_settings.folders.contains_key(&folder_id), "retained workspace-root has no hidden settings scope");
    let mut source_expected = overview_before.overview_settings.clone();
    source_expected.folders.remove(&folder_id);
    assert_eq!(workspace_store.get_workspace(source_workspace_id).await.unwrap().unwrap().overview_settings, source_expected,
      "Extract removes only the selected folder binding from the source");
    // Verify the extracted folder overview was promoted to the target workspace root (`folder_id IS NULL`),
    // `rootOverviewDocId` was projected on the target root YDoc, and `overviewDocId` was stripped from the source placeholder.
    let promoted_ovw = sqlx::query(
      "SELECT wod.workspace_id, wod.folder_id, d.doc_kind
       FROM workspace_overview_documents wod
       JOIN docs d ON d.id = wod.doc_id
       WHERE wod.doc_id = $1 AND wod.folder_deleted_at IS NULL",
    )
    .bind(folder_overview.doc_id)
    .fetch_one(&pool)
    .await
    .expect("extracted folder overview must remain bound in target workspace");
    assert_eq!(promoted_ovw.get::<Uuid, _>("workspace_id"), target_workspace_id);
    assert_eq!(promoted_ovw.get::<Option<String>, _>("folder_id"), None);
    assert_eq!(promoted_ovw.get::<String, _>("doc_kind"), "overview");
    let target_root_payload = doc_service.load_full_doc(target_workspace_id, target_workspace_id).await.unwrap();
    let target_root_proj = yjs::extract_root_metadata_projection(&target_root_payload).unwrap();
    assert_eq!(
      target_root_proj.root_overview_doc_id.as_deref(),
      Some(folder_overview_ext.as_str()),
      "Extract must project promoted rootOverviewDocId onto target root YDoc"
    );
    {
      use myoxus_application::organizer::OrganizerDocumentPort;
      use yrs::{Map, ReadTxn, Transact, Update, updates::decoder::Decode};
      let source_org = doc_service.load_organizer_document(source_workspace_id).await.unwrap();
      let org_doc = yrs::Doc::new();
      org_doc.transact_mut().apply_update(Update::decode_v1(&source_org).unwrap()).unwrap();
      let txn = org_doc.transact();
      if let Some(placeholder) = txn.get_map(folder_id.as_str()) {
        assert!(
          placeholder.get(&txn, "overviewDocId").is_none(),
          "Extract workspace placeholder row in source Organizer must not retain stale overviewDocId"
        );
      }
    }

    let staged = repository.list_staging_entries(draft.id).await.unwrap();
    assert_eq!(staged.len(),2);
    assert_eq!(staged[0].content_hash(),staged[1].content_hash());
    assert_ne!(staged[0].object_key(),staged[1].object_key(),"equal-byte resources cannot share a manifest row");
    for entry in &staged {
      assert_eq!(storage.read_blob(&format!("{target_workspace_id}/{}",entry.resource.resource_id())).await.unwrap().data,blob_bytes);
    }
    assert_eq!(storage.read_blob(&format!("{source_workspace_id}/{equal_blob_key}")).await.unwrap().data,blob_bytes);

    assert_eq!(
      sqlx::query_scalar::<_, String>("SELECT lifecycle_state FROM workspaces WHERE id = $1")
        .bind(target_workspace_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      "active"
    );
    let source_rows = organizer_service
      .snapshot(source_workspace_id)
      .await
      .expect("source organizer after Extract");
    let replacement = &source_rows.roots[0].row;
    assert_eq!(replacement.id, folder_id);
    assert_eq!(replacement.row_type, "workspace");
    assert_eq!(replacement.data, target_workspace_id.to_string());
    assert_eq!(replacement.index, "a0");
    assert_eq!(replacement.target_workspace_id, Some(target_workspace_id));
    let target_rows = organizer_service
      .snapshot(target_workspace_id)
      .await
      .expect("target organizer after Extract");
    assert_eq!(target_rows.roots[0].row.id, folder_id);
    assert_eq!(target_rows.roots[0].row.row_type, "workspace-root");
    assert_eq!(target_rows.roots[0].children.len(), 1);
    assert_eq!(target_rows.roots[0].children[0].row.data, document_key);
    assert_eq!(
      sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM docs WHERE id = $1")
        .bind(document_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      target_workspace_id
    );
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
        .bind(target_workspace_id)
        .bind(&target_blob_key)
        .fetch_one(&pool)
        .await
        .unwrap(),
      1
    );
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
        .bind(source_workspace_id)
        .bind(blob_key)
        .fetch_one(&pool)
        .await
        .unwrap(),
      1
    );
    assert_eq!(
      sqlx::query_scalar::<_, Uuid>("SELECT workspace_id FROM workspace_tags WHERE id = $1")
        .bind(tag_id)
        .fetch_one(&pool)
        .await
        .unwrap(),
      source_workspace_id
    );
    assert_eq!(
      sqlx::query_scalar::<_, Uuid>(
        "SELECT workspace_id FROM workspace_tag_document_assignments WHERE doc_id = $1 AND tag_id = $2",
      )
      .bind(document_id)
      .bind(mappings.iter().find(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Tag).map(|mapping| Uuid::parse_str(mapping.target.resource_id()).unwrap()).expect("admitted target Tag"))
      .fetch_one(&pool)
      .await
      .unwrap(),
      target_workspace_id
    );
    assert_eq!(
      storage
        .read_blob(&format!("{target_workspace_id}/{target_blob_key}"))
        .await
        .expect("published Extract Blob")
        .data,
      blob_bytes
    );
    assert_eq!(
      sqlx::query_scalar::<_, i64>(
        "SELECT count(*) FROM workspace_content_operation_redirects WHERE operation_id = $1",
      )
      .bind(draft.id)
      .fetch_one(&pool)
      .await
      .unwrap(),
      mappings.iter().filter(|mapping| !matches!(mapping.source.kind(), WorkspaceContentResourceKind::Tag|WorkspaceContentResourceKind::Blob)).count() as i64
    );

    let replayed_publication = WorkspaceContentExtractRecoveryService::new(
      repository.clone(),
      repository.clone(),
      storage.clone(),
      "extract-published-replay-test".to_string(),
    )
    .recover(
      draft.id,
      RedactedWorkspaceContentError::new(
        WorkspaceContentErrorCode::WorkerExecutionFailed,
        "workspace content execution failed",
      )
      .expect("valid replay failure"),
    )
    .await
    .expect("published Extract recovery replay");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT sum(total_views)::bigint FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
      .bind(source_workspace_id).bind(document_id).fetch_one(&pool).await.unwrap(), 9, "source observations stay in their original workspace");
    assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_doc_view_daily WHERE workspace_id=$1 AND doc_id=$2::text")
      .bind(target_workspace_id).bind(document_id).fetch_one(&pool).await.unwrap(), 0, "Extract starts a fresh destination view history");
    assert_eq!(
      replayed_publication.status,
      WorkspaceContentOperationStatus::Succeeded,
      "recovery replay must preserve a published Extract"
    );
    assert_eq!(
      storage
        .read_blob(&format!("{target_workspace_id}/{target_blob_key}"))
        .await
        .expect("published Extract Blob after recovery replay")
        .data,
      blob_bytes
    );

    if let Some(source_profile) = git_profile {
      let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
      if disconnect {
        use myoxus_application::workspace_content_operation::worker::WorkspaceContentGitMetadataExecutor;
        let source=store.get_profile(source_profile).await.unwrap();
        assert!(store.get_profile_by_workspace(target_workspace_id).await.unwrap().is_none());
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM git_sync_profiles WHERE workspace_id=$1")
          .bind(target_workspace_id).fetch_one(&pool).await.unwrap(),0,"Disconnect creates no disabled target profile either");
        assert!(sqlx::query_scalar::<_,bool>("SELECT tombstone FROM git_sync_document_bindings WHERE profile_id=$1 AND doc_id=$2")
          .bind(source_profile).bind(document_id).fetch_one(&pool).await.unwrap());
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM git_sync_document_bindings binding WHERE binding.baseline_content_hash IS NOT NULL AND binding.profile_id=$1")
          .bind(source_profile).fetch_one(&pool).await.unwrap(),0);
        assert_eq!(sqlx::query_scalar::<_,String>("SELECT resolution FROM git_sync_conflicts WHERE profile_id=$1 AND doc_id=$2")
          .bind(source_profile).bind(document_id).fetch_one(&pool).await.unwrap(),"Dismissed");
        assert_eq!(sqlx::query_scalar::<_,String>("SELECT resolution FROM git_sync_file_conflicts WHERE profile_id=$1 AND blob_key=$2")
          .bind(source_profile).bind(blob_key).fetch_one(&pool).await.unwrap(),"Dismissed");
        assert_eq!(sqlx::query_scalar::<_,String>("SELECT resolution FROM git_sync_file_conflicts WHERE profile_id=$1 AND blob_key=$2")
          .bind(source_profile).bind(equal_blob_key).fetch_one(&pool).await.unwrap(),"Open","shared conflict remains independently actionable");
        assert!(sqlx::query_scalar::<_,bool>("SELECT discarded_at IS NOT NULL FROM git_sync_history_capture_receipts WHERE profile_id=$1")
          .bind(source_profile).fetch_one(&pool).await.unwrap());
        assert!(sqlx::query_scalar::<_,bool>("SELECT tombstoned FROM git_sync_file_bindings WHERE profile_id=$1 AND blob_key=$2")
          .bind(source_profile).bind(blob_key).fetch_one(&pool).await.unwrap());
        assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM git_sync_file_baselines WHERE profile_id=$1 AND repo_path='content/extracted-folder/attachment.bin'")
          .bind(source_profile).fetch_one(&pool).await.unwrap(),0);
        assert!(store.writer_scope(&source).await.unwrap().excludes("content/extracted-folder/doc.md").unwrap());
        let metadata=myoxus_api::git_sync_engine::extract_metadata::ExtractGitMetadata::new(
          api_state.clone(),repository.clone(),myoxus_api::git_sync_engine::locking::new_locks());
        assert!(!repository.has_reconcilable_git_work(draft.id).await.unwrap());
        assert!(matches!(metadata.execute(draft.id).await,Err(AuthError::Storage(code))
          if code==WorkspaceContentErrorCode::GitSyncOutboundCleanupPending.as_str()));
        let remote=git2::Repository::open_bare(git_directory.path().join("remote.git")).unwrap();
        let untouched=remote.head().unwrap().target().unwrap();
        let captured=repository.pending_extract_git_work(draft.id).await.unwrap().unwrap();
        assert_eq!(Some(untouched.to_string()),captured.plan.remote_oid,"SQL publication and read-only cleanup make no Git write");
        // Explicit repair is permitted, but cannot itself grant cleanup before
        // an outbound source run has actually committed its valid manifest.
        sqlx::query("UPDATE workspace_memberships SET role='Owner' WHERE workspace_id=$1 AND user_id=$2")
          .bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
        sqlx::query("UPDATE git_sync_profiles SET sync_direction='MyoxusToGit',updated_at=now() WHERE id=$1")
          .bind(source_profile).execute(&pool).await.unwrap();
        assert!(!repository.disconnect_outbound_admitted(draft.id).await.unwrap());
        let profile=store.get_profile(source_profile).await.unwrap();
        let (run,_)=store.create_pending_run_if_absent(source_profile,profile.sync_direction,myoxus_domain::git_sync::GitSyncRunSource::Manual).await.unwrap();
        store.persist_dispatch_job_id(run.id,&format!("disconnect-fixture:{}",run.id)).await.unwrap();
        // This fixture exercises cleanup admission/readback with real Git.
        // The existing detached-child runner fixture owns outbound execution;
        // represent its completed, fenced manifest here without a new harness.
        let local=git2::Repository::clone(remote.path().to_str().unwrap(),git_directory.path().join("outbound")).unwrap();
        let mut manifest:GitSyncManifest=serde_json::from_value(captured.plan.manifest_inventory.clone().unwrap()).unwrap();
        manifest.documents.clear();manifest.folders.clear();
        std::fs::write(local.workdir().unwrap().join(&profile.manifest_path),manifest.to_json().unwrap()).unwrap();
        if !undo {
          std::fs::write(local.workdir().unwrap().join("content/extracted-folder/edited/README.md"),b"externally edited generated file").unwrap();
          std::fs::write(local.workdir().unwrap().join("content/extracted-folder/new-authored.md"),b"independent authored file").unwrap();
        }
        let mut index=local.index().unwrap();index.add_all(["*"],git2::IndexAddOption::DEFAULT,None).unwrap();index.write().unwrap();
        let tree=local.find_tree(index.write_tree().unwrap()).unwrap();
        let parent=local.head().unwrap().peel_to_commit().unwrap();
        let signature=git2::Signature::now("Source fixture","fixture@myoxus.test").unwrap();
        let outbound=local.commit(Some("HEAD"),&signature,&signature,"fenced outbound inventory",&tree,&[&parent]).unwrap();
        local.find_remote("origin").unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
        sqlx::query("UPDATE git_sync_runs SET status='Completed',finished_at=now(),commit_after=$2,observed_remote_oid=$2 WHERE id=$1")
          .bind(run.id).bind(outbound.to_string()).execute(&pool).await.unwrap();
        assert!(repository.has_reconcilable_git_work(draft.id).await.unwrap());
        let tree=remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
        let read=|path:&str|tree.get_path(std::path::Path::new(path)).unwrap().to_object(&remote).unwrap().as_blob().unwrap().content().to_vec();
        let document_before=read("content/extracted-folder/doc.md");
        assert!(tree.get_path(std::path::Path::new("content/extracted-folder/README.md")).is_ok());
        metadata.execute(draft.id).await.expect("cleanup only unchanged generated detached output");
        let cleaned=remote.head().unwrap().target().unwrap();
        let tree=remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
        assert!(tree.get_path(std::path::Path::new("content/extracted-folder/README.md")).is_err());
        let read=|path:&str|tree.get_path(std::path::Path::new(path)).unwrap().to_object(&remote).unwrap().as_blob().unwrap().content().to_vec();
        assert_eq!(read("content/extracted-folder/doc.md"),document_before,"authored frontmatter/body remain detached and unchanged");
        assert_eq!(read("content/extracted-folder/attachment.bin"),blob_bytes);
        assert_eq!(read("content/shared.bin"),blob_bytes);
        if !undo {
        assert_eq!(read("content/extracted-folder/edited/README.md"),b"externally edited generated file");
        assert_eq!(read("content/extracted-folder/delegated/README.md"),b"generated child");
        assert_eq!(read("content/extracted-folder/new-authored.md"),b"independent authored file");
        }
        assert!(!repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
        metadata.execute(draft.id).await.unwrap();
        assert_eq!(remote.head().unwrap().target(),Some(cleaned));
        if !undo {
        // Recover a lost SQL acknowledgement after an external author has
        // reintroduced the deleted path. An applied deletion is never replayed.
        local.find_remote("origin").unwrap().fetch(&["main"],None,None).unwrap();
        let applied=local.find_object(cleaned,None).unwrap();
        local.reset(&applied,git2::ResetType::Hard,None).unwrap();
        std::fs::write(local.workdir().unwrap().join("content/extracted-folder/README.md"),b"new authored README").unwrap();
        let mut index=local.index().unwrap();index.add_all(["*"],git2::IndexAddOption::DEFAULT,None).unwrap();index.write().unwrap();
        let tree=local.find_tree(index.write_tree().unwrap()).unwrap();
        let parent=local.head().unwrap().peel_to_commit().unwrap();
        let reintroduced=local.commit(Some("HEAD"),&signature,&signature,"reintroduced authored README",&tree,&[&parent]).unwrap();
        local.find_remote("origin").unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
        sqlx::query("UPDATE workspace_content_extract_targets SET git_sync_pending=true WHERE operation_id=$1")
          .bind(draft.id).execute(&pool).await.unwrap();
        metadata.execute(draft.id).await.expect("ancestor readback preserves reintroduced detached paths");
        assert_eq!(remote.head().unwrap().target(),Some(reintroduced));
        assert!(!repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
        }
        assert_eq!(store.get_profile(source_profile).await.unwrap().sync_direction,myoxus_domain::git_sync::SyncDirection::MyoxusToGit);
        if followup {
          assert_extract_followup_syncs(&pool,&api_state,storage.as_ref(),&doc_service,actor_id,
            source_workspace_id,target_workspace_id,source_profile,None,document_id,&remote,git_directory.path()).await;
        }
      } else {
      let target_id: Uuid = sqlx::query_scalar("SELECT id FROM git_sync_profiles WHERE workspace_id=$1")
        .bind(target_workspace_id).fetch_one(&pool).await.unwrap();
      let target = store.get_profile(target_id).await.unwrap();
      assert!(!target.enabled, "target sync waits, independently of content usability");
      assert_eq!(target.sync_direction, myoxus_domain::git_sync::SyncDirection::GitToMyoxus);
      assert_eq!(target.root_path, "content/extracted-folder");
      let binding: (Uuid,Uuid) = sqlx::query_as("SELECT profile_id,workspace_id FROM git_sync_document_bindings WHERE doc_id=$1")
        .bind(document_id).fetch_one(&pool).await.unwrap();
      assert_eq!(binding, (target.id,target_workspace_id));
      let file: (Uuid,Uuid,String) = sqlx::query_as("SELECT profile_id,workspace_id,blob_key FROM git_sync_file_bindings WHERE profile_id=$1 AND repo_path='content/extracted-folder/attachment.bin'")
        .bind(target.id).fetch_one(&pool).await.unwrap();
      assert_eq!(file, (target.id,target_workspace_id,target_blob_key.clone()), "file bindings use the actual copied Blob identity");
      assert!(sqlx::query_scalar::<_,bool>("SELECT EXISTS(SELECT 1 FROM git_sync_file_baselines WHERE profile_id=$1 AND repo_path='content/extracted-folder/attachment.bin' AND blob_key=$2)")
        .bind(target.id).bind(&target_blob_key).fetch_one(&pool).await.unwrap());
      let source = store.get_profile(source_profile).await.unwrap();
      assert!(source.enabled);
      assert!(store.assert_profile_scope_unambiguous(&source).await.is_ok(), "parent sync remains runnable");
      assert!(store.assert_profile_scope_unambiguous(&target).await.is_err(), "direct CLI writers must honor pending target metadata");
      assert!(store.writer_scope(&source).await.unwrap().excludes("content/extracted-folder/doc.md").unwrap());
      assert!(repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
      if followup {
        let cutoff=store.history_retention_cutoff(7).await.unwrap();
        assert_eq!(store.cleanup_auxiliary_history(source_profile,cutoff,1_000).await.unwrap().protected_profiles,1,
          "Succeeded SQL publication still owns pending Git recovery");
        assert_eq!(store.cleanup_terminal_runs(target.id,cutoff,1_000).await.unwrap().protected_profiles,1);
        assert!(repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
      }
      assert!(repository.list_reconcilable_operation_ids(1_000).await.unwrap().contains(&draft.id));
      assert!(store.delete_profile(source_profile).await.is_err(), "pending handoff cannot lose its source");
      let metadata=Arc::new(myoxus_api::git_sync_engine::extract_metadata::ExtractGitMetadata::new(
        api_state.clone(),repository.clone(),myoxus_api::git_sync_engine::locking::new_locks()));
      let worker = myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerService::new(repository.clone(),Uuid::new_v4())
        .with_git_metadata_executor(metadata.clone());
      use myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerPort;
      let offline=git_directory.path().join("offline.git");
      std::fs::rename(git_directory.path().join("remote.git"),&offline).unwrap();
      assert!(matches!(worker.execute(myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerEnvelope { operation_id: draft.id }).await,
        Err(AuthError::Storage(code)) if code==WorkspaceContentErrorCode::GitSyncRemoteUnavailable.as_str()));
      worker.finalize_retry_exhaustion(draft.id).await.unwrap();
      assert!(repository.git_work_status(draft.id).await.unwrap().unwrap().retry_exhausted);
      assert!(!repository.list_reconcilable_operation_ids(1_000).await.unwrap().contains(&draft.id));
      std::fs::rename(&offline,git_directory.path().join("remote.git")).unwrap();
      repository.retry_git_work(draft.id, actor_id).await.unwrap();
      assert!(repository.has_reconcilable_git_work(draft.id).await.unwrap());
      assert_eq!(repository.get(draft.id).await.unwrap().unwrap().status, WorkspaceContentOperationStatus::Succeeded);
      assert_eq!(sqlx::query_scalar::<_,i64>("SELECT count(*) FROM workspace_content_extract_targets WHERE operation_id=$1")
        .bind(draft.id).fetch_one(&pool).await.unwrap(),1);
      sqlx::query("UPDATE docs SET title='Edited after publication',updated_at=now() WHERE id=$1")
        .bind(document_id).execute(&pool).await.unwrap();
      use myoxus_application::workspace_content_operation::worker::WorkspaceContentGitMetadataExecutor;
      metadata.execute(draft.id).await.expect("complete only the accepted Git metadata");
      metadata.execute(draft.id).await.expect("completed metadata delivery is read-only");
      assert!(!repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
      assert!(store.get_profile(target.id).await.unwrap().enabled);
      let remote=git2::Repository::open_bare(git_directory.path().join("remote.git")).unwrap();
      if followup {
        assert_extract_followup_syncs(&pool,&api_state,storage.as_ref(),&doc_service,actor_id,
          source_workspace_id,target_workspace_id,source_profile,Some(target.id),document_id,&remote,git_directory.path()).await;
      }
      let tree=remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
      let read=|path:&str| {let object=tree.get_path(std::path::Path::new(path)).unwrap().to_object(&remote).unwrap();
        object.as_blob().unwrap().content().to_vec()};
      let target_manifest:GitSyncManifest=serde_json::from_slice(&read(&target.manifest_path)).unwrap();
      let source_manifest:GitSyncManifest=serde_json::from_slice(&read(&source.manifest_path)).unwrap();
      assert_eq!(target_manifest.workspace_id,target_workspace_id);
      assert_eq!(target_manifest.documents[0].doc_id,document_id);
      assert!(source_manifest.documents.is_empty());
      let source_readme=String::from_utf8(read("content/README.md")).unwrap();
      assert!(source_readme.contains("- [Introduction reference](extracted-folder/README.md)"));
      assert!(!source_readme.contains("- [Extracted Folder](extracted-folder/README.md)"));
      let text=String::from_utf8(read("content/extracted-folder/doc.md")).unwrap();
      let (header,body)=myoxus_application::git_sync::export::split_markdown_file(&text);
      assert_eq!(myoxus_application::git_sync::export::ExportFrontmatter::from_yaml(&header.unwrap()).unwrap().workspace_id,target_workspace_id);
      let shared_path=myoxus_application::git_sync::export::asset_repo_path("content/extracted-folder",&shared_target_key,"application/octet-stream").unwrap().as_str().to_owned();
      let shared_relative=shared_path.strip_prefix("content/extracted-folder/").unwrap();
      assert_eq!(body,format!("Accepted Git body; later target edits must not be exported here.\n\n![Shared]({shared_relative})\n\n![SharedRef][asset]\n\n[asset]: {shared_relative} \"kept title\"\n\n`[literal](../shared.bin)`\n"));
      assert_eq!(read(&shared_path),blob_bytes);
      assert_eq!(read("content/shared.bin"),blob_bytes,"source shared bytes survive");
      assert_eq!(sqlx::query_scalar::<_,String>("SELECT title FROM docs WHERE id=$1").bind(document_id).fetch_one(&pool).await.unwrap(),"Edited after publication");
      assert!(store.assert_profile_scope_unambiguous(&target).await.is_ok());
      // Recreate lost SQL acknowledgement after the remote already applied the
      // prepared commit, then advance that branch independently. Recovery must
      // recognize the ancestor rather than replaying a stale tree or content.
      if !undo && !followup {
      sqlx::query("UPDATE git_sync_profiles SET enabled=false WHERE id=$1").bind(target.id).execute(&pool).await.unwrap();
      sqlx::query("UPDATE workspace_content_extract_targets SET git_sync_pending=true WHERE operation_id=$1")
        .bind(draft.id).execute(&pool).await.unwrap();
      let sibling=git2::Repository::clone(remote.path().to_str().unwrap(),git_directory.path().join("sibling")).unwrap();
      std::fs::write(sibling.workdir().unwrap().join("retained-sibling.txt"),b"independent branch work").unwrap();
      let retained_id=Uuid::new_v4();
      let mut evolved=source_manifest.clone();
      evolved.documents.push(GitSyncManifestDocument {doc_id:retained_id,organizer_entry_id:None,organizer_folder_ids:vec![],
        repo_path:"content/retained.md".into(),title:"New retained sibling".into(),content_hash:hex::encode(Sha256::digest(b"new sibling body")),source_format:None});
      std::fs::write(sibling.workdir().unwrap().join(&source.manifest_path),evolved.to_json().unwrap()).unwrap();
      std::fs::write(sibling.workdir().unwrap().join("content/retained.md"),b"new sibling body").unwrap();
      let mut index=sibling.index().unwrap();index.add_all(["*"],git2::IndexAddOption::DEFAULT,None).unwrap();index.write().unwrap();
      let tree=sibling.find_tree(index.write_tree().unwrap()).unwrap();
      let parent=sibling.head().unwrap().peel_to_commit().unwrap();
      let signature=git2::Signature::now("Sibling fixture","fixture@myoxus.test").unwrap();
      let advanced=sibling.commit(Some("HEAD"),&signature,&signature,"independent sibling",&tree,&[&parent]).unwrap();
      sibling.find_remote("origin").unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
      metadata.execute(draft.id).await.expect("read back the applied ancestor after lost acknowledgement");
      assert_eq!(remote.head().unwrap().target(),Some(advanced),"Retry cannot create another metadata commit");
      assert!(!repository.git_work_status(draft.id).await.unwrap().unwrap().pending);
      let current_tree=remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
      let current_manifest=current_tree.get_path(std::path::Path::new(&source.manifest_path)).unwrap().to_object(&remote).unwrap();
      let retained:GitSyncManifest=serde_json::from_slice(current_manifest.as_blob().unwrap().content()).unwrap();
      assert_eq!(retained.documents[0].doc_id,retained_id,"source manifest updates survive receipt recovery");
      sqlx::query("UPDATE git_sync_profiles SET enabled=false WHERE id=$1").bind(target.id).execute(&pool).await.unwrap();
      sqlx::query("UPDATE workspace_content_extract_targets SET git_sync_pending=true WHERE operation_id=$1")
        .bind(draft.id).execute(&pool).await.unwrap();
      let owned=sibling.workdir().unwrap().join("content/extracted-folder/doc.md");
      let divergent=std::fs::read_to_string(&owned).unwrap().replace("Accepted Git body;","External divergence;");
      std::fs::write(&owned,&divergent).unwrap();
      let mut index=sibling.index().unwrap();index.add_path(std::path::Path::new("content/extracted-folder/doc.md")).unwrap();index.write().unwrap();
      let tree=sibling.find_tree(index.write_tree().unwrap()).unwrap();
      let parent=sibling.head().unwrap().peel_to_commit().unwrap();
      let changed=sibling.commit(Some("HEAD"),&signature,&signature,"external owned-byte edit",&tree,&[&parent]).unwrap();
      sibling.find_remote("origin").unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
      assert!(matches!(worker.execute(myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerEnvelope {operation_id:draft.id}).await,
        Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncMetadataConflict.as_str()));
      assert_eq!(remote.head().unwrap().target(),Some(changed));
      let pending=repository.git_work_status(draft.id).await.unwrap().unwrap();
      assert!(pending.pending && pending.retry_exhausted);
      assert_eq!(pending.error_code,Some(WorkspaceContentErrorCode::GitSyncMetadataConflict));
      assert_eq!(repository.get(draft.id).await.unwrap().unwrap().status,WorkspaceContentOperationStatus::Succeeded);
      }
      }
    }

    if undo {
      let source_profile=git_profile.unwrap();
      let store=myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool.clone());
      sqlx::query("UPDATE workspace_memberships SET role='Owner' WHERE workspace_id=$1 AND user_id=$2")
        .bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
      sqlx::query("UPDATE docs SET title='Current edit survives Undo',updated_at=now() WHERE id=$1")
        .bind(document_id).execute(&pool).await.unwrap();
      sqlx::query("UPDATE git_sync_profiles SET polling_interval_secs=987,updated_at=now() WHERE id=$1")
        .bind(source_profile).execute(&pool).await.unwrap();
      let credential_before=store.get_profile(source_profile).await.unwrap().credential_id;
      let reverse=mappings.iter().map(|mapping|WorkspaceContentIdMapping::new(mapping.target.clone(),mapping.source.clone()).unwrap()).collect::<Vec<_>>();
      let request=WorkspaceContentOperationRequest {kind:WorkspaceContentOperationKind::Move,
        source_workspace_id:target_workspace_id,target_workspace_id:source_workspace_id,
        selection:WorkspaceContentOperationSelection::Resources {resources:reverse.iter().filter(|mapping|!matches!(mapping.source.kind(),WorkspaceContentResourceKind::Blob|WorkspaceContentResourceKind::Tag)).map(|mapping|mapping.source.clone()).collect()},
        copy_document_acl:false,extract_workspace_name:None,git_sync_choice:None,link_entry_id:None,link_parent_id:None,link_index:None};
      let graph_source=PgWorkspaceContentGraphSource::new(pool.clone(),doc_service.clone())
        .with_git_capture(Arc::new(myoxus_api::git_sync_engine::extract_capture::ExtractGitCapture::new(api_state.clone())));
      let independent=Uuid::new_v4().to_string();
      organizer_service.create_folder(target_workspace_id,CreateOrganizerFolder {id:independent.clone(),parent_id:Some(folder_id.clone()),name:"Independent target content".into(),index:None}).await.unwrap();
      assert!(matches!(graph_source.prepare_with_origin(actor_id,Uuid::new_v4(),&request,vec![],Some(draft.id)).await,
        Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncUndoTargetNotEmpty.as_str()));
      organizer_service.delete_folder(target_workspace_id,&independent).await.unwrap();
      let root=store.get_profile(source_profile).await.unwrap().root_path;
      sqlx::query("UPDATE git_sync_profiles SET root_path='changed-root/' WHERE id=$1").bind(source_profile).execute(&pool).await.unwrap();
      assert!(matches!(graph_source.prepare_with_origin(actor_id,Uuid::new_v4(),&request,vec![],Some(draft.id)).await,
        Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncUndoOwnershipChanged.as_str()));
      sqlx::query("UPDATE git_sync_profiles SET root_path=$2 WHERE id=$1").bind(source_profile).bind(root).execute(&pool).await.unwrap();
      if !disconnect {
        let child=myoxus_application::workspace_content_operation::extract_git_profile_id(draft.id);
        let conflict:Uuid=sqlx::query_scalar("INSERT INTO git_sync_conflicts (profile_id,doc_id,repo_path,conflict_type,myoxus_content) VALUES ($1,$2,'content/extracted-folder/doc.md','BothModified','unresolved local input') RETURNING id")
          .bind(child).bind(document_id).fetch_one(&pool).await.unwrap();
        assert!(matches!(graph_source.prepare_with_origin(actor_id,Uuid::new_v4(),&request,vec![],Some(draft.id)).await,
          Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncUndoPending.as_str()),"Undo must not cascade-delete an open conflict while removing the child profile");
        sqlx::query("DELETE FROM git_sync_conflicts WHERE id=$1").bind(conflict).execute(&pool).await.unwrap();
        sqlx::query("UPDATE git_sync_profiles SET polling_interval_secs=321 WHERE id=$1").bind(child).execute(&pool).await.unwrap();
        assert!(matches!(graph_source.prepare_with_origin(actor_id,Uuid::new_v4(),&request,vec![],Some(draft.id)).await,
          Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncUndoOwnershipChanged.as_str()),"Undo cannot discard independently changed target configuration");
        sqlx::query("UPDATE git_sync_profiles SET polling_interval_secs=NULL WHERE id=$1").bind(child).execute(&pool).await.unwrap();
        let local=git2::Repository::clone(git_directory.path().join("remote.git").to_str().unwrap(),git_directory.path().join("undo-divergence")).unwrap();
        let path=std::path::Path::new("content/extracted-folder/doc.md");
        let original=std::fs::read(local.workdir().unwrap().join(path)).unwrap();
        let signature=git2::Signature::now("Undo fixture","fixture@myoxus.test").unwrap();
        for (body,changed) in [(b"external changed body".to_vec(),true),(original,false)] {
          std::fs::write(local.workdir().unwrap().join(path),body).unwrap();
          let mut index=local.index().unwrap();index.add_path(path).unwrap();index.write().unwrap();
          let tree=local.find_tree(index.write_tree().unwrap()).unwrap();let parent=local.head().unwrap().peel_to_commit().unwrap();
          local.commit(Some("HEAD"),&signature,&signature,"owned-byte observation",&tree,&[&parent]).unwrap();
          local.find_remote("origin").unwrap().push(&["refs/heads/main:refs/heads/main"],None).unwrap();
          if changed {assert!(matches!(graph_source.prepare_with_origin(actor_id,Uuid::new_v4(),&request,vec![],Some(draft.id)).await,
            Err(AuthError::InvalidInput(code)) if code==WorkspaceContentErrorCode::GitSyncUndoContentChanged.as_str()));}
        }
      }
      let counter=prepared_move_batch(&pool,&repository,actor_id,target_workspace_id,source_workspace_id,reverse,Some(draft.id)).await;
      fixture_operations.push(counter.operation.id);
      let captured=graph_source.prepare_with_origin(actor_id,counter.operation.id,&request,vec![],Some(draft.id)).await.expect("receipt-owned inverse preflight");
      repository.store_git_undo_plan(counter.operation.id,captured.authorization_options.git_sync_plan.as_ref()).await.unwrap();
      let published=transfer.execute(counter.operation.clone()).await.expect("SQL-first Git Undo on the existing Move publisher");
      assert_eq!(published.status,WorkspaceContentOperationStatus::Succeeded);
      assert!(repository.git_work_status(counter.operation.id).await.unwrap().unwrap().pending);
      assert!(repository.git_work_status(draft.id).await.unwrap().is_none(),"the original Extract cannot offer Retry for the counter-Move's pending metadata");
      assert!(repository.has_reconcilable_git_work(counter.operation.id).await.unwrap());
      assert_eq!(sqlx::query_scalar::<_,Uuid>("SELECT workspace_id FROM docs WHERE id=$1").bind(document_id).fetch_one(&pool).await.unwrap(),source_workspace_id);
      let metadata=Arc::new(myoxus_api::git_sync_engine::extract_metadata::ExtractGitMetadata::new(api_state.clone(),repository.clone(),myoxus_api::git_sync_engine::locking::new_locks()));
      use myoxus_application::workspace_content_operation::worker::{WorkspaceContentGitMetadataExecutor,WorkspaceContentWorkerPort};
      let worker=myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerService::new(repository.clone(),Uuid::new_v4()).with_git_metadata_executor(metadata.clone());
      worker.execute(myoxus_application::workspace_content_operation::worker::WorkspaceContentWorkerEnvelope {operation_id:counter.operation.id}).await
        .expect("a succeeded counter-Move still dispatches its pending inverse Git metadata");
      metadata.execute(counter.operation.id).await.unwrap();
      assert!(!repository.git_work_status(counter.operation.id).await.unwrap().unwrap().pending);
      let source=store.get_profile(source_profile).await.unwrap();
      assert_eq!(source.credential_id,credential_before);
      assert_eq!(source.polling_interval_secs,Some(987));
      assert!(!store.writer_scope(&source).await.unwrap().excludes("content/extracted-folder/doc.md").unwrap());
      assert_eq!(sqlx::query_scalar::<_,String>("SELECT title FROM docs WHERE id=$1").bind(document_id).fetch_one(&pool).await.unwrap(),"Current edit survives Undo");
      let remote=git2::Repository::open_bare(git_directory.path().join("remote.git")).unwrap();
      let tree=remote.head().unwrap().peel_to_commit().unwrap().tree().unwrap();
      assert!(tree.get_path(std::path::Path::new("content/extracted-folder/.myoxus/git-sync-manifest.json")).is_err());
      let read=|path:&str|tree.get_path(std::path::Path::new(path)).unwrap().to_object(&remote).unwrap().as_blob().unwrap().content().to_vec();
      let restored:GitSyncManifest=serde_json::from_slice(&read(&source.manifest_path)).unwrap();
      assert!(restored.documents.iter().any(|document|document.doc_id==document_id));
      if disconnect {
        assert!(sqlx::query_scalar::<_,bool>("SELECT binding.baseline_myoxus_updated_at<document.updated_at FROM git_sync_document_bindings binding JOIN docs document ON document.id=binding.doc_id
          WHERE binding.profile_id=$1 AND binding.doc_id=$2")
          .bind(source_profile).bind(document_id).fetch_one(&pool).await.unwrap(),"restored baseline must not acknowledge the current local edit");
      }
      let bytes=read("content/extracted-folder/doc.md");
      let text=std::str::from_utf8(&bytes).unwrap();
      let (header,body)=myoxus_application::git_sync::export::split_markdown_file(text);
      assert_eq!(myoxus_application::git_sync::export::ExportFrontmatter::from_yaml(&header.unwrap()).unwrap().workspace_id,source_workspace_id);
      assert!(body.contains("![Shared](../shared.bin)"));
      if let Some((child,fence))=&git_descendant {
        assert!(store.get_profile(*child).await.is_ok());
        assert!(store.scope_exclusions(source_profile).await.unwrap().iter().any(|remaining|remaining.id==fence.id));
        assert_eq!(read("content/extracted-folder/delegated/note.md"),b"independently delegated content");
        assert_eq!(read("content/extracted-folder/delegated/.myoxus/git-sync-manifest.json"),b"independently delegated manifest");
      }
    }

    if !ou_owned && !direct_manager && !git_enabled {
      // The preceding checks proved one-time Extract admission after revocation.
      // Return current destination authority before admitting a normal Undo Move.
      sqlx::query("UPDATE workspace_memberships SET role='Owner' WHERE workspace_id=$1 AND user_id=$2")
        .bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
      let _independent_doc = doc_service.create_page_lifecycle(source_workspace_id, actor_id, Some("Independent source work".into()), None)
        .await.unwrap().document;
      let independent_folder = Uuid::new_v4().to_string();
      organizer_service.create_folder(source_workspace_id, CreateOrganizerFolder {
        id: independent_folder.clone(), parent_id: None, name: "Independent source folder".into(), index: None,
      }).await.unwrap();
      configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
        register_presentation: Some(Some(overview_columns("version"))), ..Default::default()
      }).await;
      let source_before_undo = configure_overview(&pool, source_workspace_id, WorkspaceOverviewSettingsPatch {
        scope: OverviewSettingsScope::Folder(independent_folder.clone()),
        register_presentation: Some(Some(overview_columns("status"))),
        ..Default::default()
      }).await;
      configure_overview(&pool, target_workspace_id, WorkspaceOverviewSettingsPatch {
        folder_ids: Some(Some(vec![])), ..Default::default()
      }).await;
      let added_child = Uuid::new_v4().to_string();
      organizer_service.create_folder(target_workspace_id, CreateOrganizerFolder {
        id: added_child.clone(), parent_id: Some(folder_id.clone()), name: "Added after Extract".into(), index: None,
      }).await.unwrap();
      let target_before_undo = configure_overview(&pool, target_workspace_id, WorkspaceOverviewSettingsPatch {
        scope: OverviewSettingsScope::Folder(added_child.clone()),
        register_presentation: Some(Some(overview_columns("classification"))), ..Default::default()
      }).await;
      // Verify `PgWorkspaceContentGraphSource::prepare` discovers the extracted workspace's
      // root overview (`folder_id IS NULL`) as an OwnedDependency of the structural workspace-root folder.
      let undo_graph_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone());
      let undo_probe_req = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Move,
        source_workspace_id: target_workspace_id,
        target_workspace_id: source_workspace_id,
        selection: WorkspaceContentOperationSelection::FolderSubtree { folder_id: folder_id.clone() },
        copy_document_acl: false,
        extract_workspace_name: None,
        git_sync_choice: None,
        link_entry_id: None,
        link_parent_id: None,
        link_index: None,
      };
      let undo_prepared = undo_graph_source
        .prepare(actor_id, Uuid::new_v4(), &undo_probe_req, Vec::new())
        .await
        .expect("prepare Undo graph");
      assert!(
        undo_prepared.input.references.iter().any(|r| {
          r.relation == "workspace_overview_documents"
            && r.source.resource_id() == folder_id
            && r.target.resource_id() == folder_overview_ext
        }),
        "Undo graph source must discover target root overview via structural workspace-root folder"
      );

      let mut inverse = mappings.iter().map(|mapping| WorkspaceContentIdMapping::new(mapping.target.clone(), mapping.source.clone()).unwrap()).collect::<Vec<_>>();
      inverse.push(WorkspaceContentIdMapping::new(
        resource(target_workspace_id, WorkspaceContentResourceKind::Folder, &added_child),
        resource(source_workspace_id, WorkspaceContentResourceKind::Folder, &added_child),
      ).unwrap());
      let counter = prepared_move_batch(&pool, &repository, actor_id, target_workspace_id, source_workspace_id, inverse, Some(draft.id)).await;
      fixture_operations.push(counter.operation.id);
      transfer.execute(counter.operation).await.expect("native receipt-bound Extract Undo with current descendant identities");
      let restored = workspace_store.get_workspace(source_workspace_id).await.unwrap().unwrap();
      let remaining = workspace_store.get_workspace(target_workspace_id).await.unwrap().unwrap();
      assert_eq!(restored.overview_settings.folders.get(&folder_id), overview_before.overview_settings.folders.get(&folder_id),
        "Undo restores the exact folder override/None state, not the promoted effective default");
      assert_eq!(restored.overview_settings.register_presentation, source_before_undo.overview_settings.register_presentation);
      assert_eq!(restored.overview_settings.folders.get(&independent_folder), source_before_undo.overview_settings.folders.get(&independent_folder));
      assert_eq!(restored.overview_settings.folders.get(&added_child), target_before_undo.overview_settings.folders.get(&added_child),
        "settings of newly added descendant identities follow the existing counter-Move");
      assert_eq!(remaining.overview_settings.register_presentation, None);
      assert_eq!(remaining.overview_settings.folder_ids, Some(vec![]), "independent target root preferences survive Undo");
      assert!(remaining.overview_settings.folders.is_empty());
      assert!(restored.overview_revision > source_before_undo.overview_revision);
      assert!(remaining.overview_revision > target_before_undo.overview_revision);
      // Verify Extract Undo restored the overview binding to `source_workspace_id` / `Some(folder_id)`,
      // re-projected `overviewDocId` on the source folder row, and cleared `rootOverviewDocId` on the target root.
      let restored_ovw = sqlx::query(
        "SELECT workspace_id, folder_id FROM workspace_overview_documents WHERE doc_id = $1 AND folder_deleted_at IS NULL",
      )
      .bind(folder_overview.doc_id)
      .fetch_one(&pool)
      .await
      .expect("restored overview binding in source workspace");
      assert_eq!(restored_ovw.get::<Uuid, _>("workspace_id"), source_workspace_id);
      assert_eq!(restored_ovw.get::<Option<String>, _>("folder_id").as_deref(), Some(folder_id.as_str()));
      let target_root_after = doc_service.load_full_doc(target_workspace_id, target_workspace_id).await.unwrap();
      assert_eq!(
        yjs::extract_root_metadata_projection(&target_root_after).unwrap().root_overview_doc_id,
        None,
        "Extract Undo must clear rootOverviewDocId on target workspace"
      );
      {
        use myoxus_application::organizer::OrganizerDocumentPort;
        use yrs::{Map, ReadTxn, Transact, Update, updates::decoder::Decode};
        let source_org = doc_service.load_organizer_document(source_workspace_id).await.unwrap();
        let org_doc = yrs::Doc::new();
        org_doc.transact_mut().apply_update(Update::decode_v1(&source_org).unwrap()).unwrap();
        let txn = org_doc.transact();
        let restored_proj = txn
          .get_map(folder_id.as_str())
          .expect("restored source folder row")
          .get(&txn, "overviewDocId")
          .map(|v| v.to_string(&txn));
        assert_eq!(
          restored_proj.as_deref(),
          Some(folder_overview_ext.as_str()),
          "Extract Undo must restore overviewDocId projection on source folder row"
        );
      }
      let restored_tree = organizer_service.snapshot(source_workspace_id).await.unwrap();
      assert!(restored_tree.roots.iter().any(|node| node.row.id == folder_id && node.row.is_folder()),
        "the original folder identity returns without another root wrapper");
    }

    if ou_owned {
      assert_eq!(
        permission
          .get_effective_workspace_role(actor_id, target_workspace_id)
          .await
          .expect("published OU access"),
        Some(WorkspaceRole::Admin)
      );
      assert!(
        api_state.workspace()
          .list_workspaces(actor_id)
          .await
          .expect("published manager discovery")
          .iter().any(|workspace| workspace.id == target_workspace_id)
      );
      sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
        .bind(draft.id)
        .execute(&pool)
        .await
        .expect("clean OU Extract operation");
    } else {
      for cancelled in [false, true] {
        let recovery_target_id = Uuid::new_v4();
        fixture_workspaces.push(recovery_target_id);
        let mut recovery_draft = operation(
          Uuid::new_v4(),
          Uuid::new_v4(),
          actor_id,
          source_workspace_id,
          recovery_target_id,
          &"e".repeat(64),
        );
        recovery_draft.kind = WorkspaceContentOperationKind::ExtractFolder;
        fixture_operations.push(recovery_draft.id);
        sqlx::query(
          "INSERT INTO workspaces (
         id, owner_user_id, owner_principal_type, owner_principal_id,
         created_by_user_id, name, name_normalized, lifecycle_state,
         lifecycle_owner_kind, lifecycle_owner_id
       )
       VALUES ($1, $2, 'user', $2, $2, 'Recovery Extract',
               'recovery extract', 'extracting', 'workspace_content', $3)",
        )
        .bind(recovery_target_id)
        .bind(actor_id)
        .bind(recovery_draft.id)
        .execute(&pool)
        .await
        .expect("seed recovery target");
        repository
          .create_or_get(recovery_draft.clone())
          .await
          .expect("create recovery Extract");
        sqlx::query(
          "INSERT INTO workspace_memberships
         (workspace_id, user_id, role, status, joined_at)
       VALUES ($1, $2, 'Owner', 'Accepted', now())",
        )
        .bind(recovery_target_id)
        .bind(actor_id)
        .execute(&pool)
        .await
        .expect("seed recovery target membership");
        sqlx::query(
          "INSERT INTO workspace_content_extract_targets (
         operation_id, source_workspace_id, source_folder_id, target_workspace_id,
         owner_principal_type, owner_principal_id, membership_revision,
         membership_snapshot, acl_publication_plan
       )
       VALUES ($1, $2, 'recovery-folder', $3, 'user', $4,
               'recovery-revision', $5, '[]'::jsonb)",
        )
        .bind(recovery_draft.id)
        .bind(source_workspace_id)
        .bind(recovery_target_id)
        .bind(actor_id)
        .bind(
          serde_json::to_value(vec![WorkspaceContentMemberRevision {
            user_id: actor_id,
            role: WorkspaceRole::Owner,
          }])
          .unwrap(),
        )
        .execute(&pool)
        .await
        .expect("seed recovery receipt");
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
          repository
            .transition(recovery_draft.id, from, to, None, None)
            .await
            .expect("advance recovery Extract");
        }
        let failure = RedactedWorkspaceContentError::new(
          WorkspaceContentErrorCode::PreflightStale,
          "workspace content publication snapshot is stale",
        )
        .expect("safe failure")
        .with_phase("publication");
        // Real publication creates these target-private intents before I/O.
        // They must not keep the unpublished target alive after compensation.
        let private_blob = resource(recovery_target_id, WorkspaceContentResourceKind::Blob, "private-recovery-blob");
        repository.append_compensation(WorkspaceContentCompensationIntent {
          operation_id: recovery_draft.id, sequence: 1_000_000,
          kind: "delete_operation_blob".into(), target: private_blob.clone(),
          target_kind_override: None,
        }).await.expect("durable private Blob cleanup intent");
        let private_key = format!("{recovery_target_id}/private-recovery-blob");
        storage.write_blob(BlobWriteRequest {
          key: private_key.clone(), content_type: Some("application/octet-stream".into()),
          body: Bytes::from_static(b"unpublished recovery bytes"),
        }).await.expect("unpublished materialization");
        if cancelled {
          repository
            .cancel_unpublished(recovery_draft.id, actor_id)
            .await
            .expect("cancellation wins race");
        }
        let cleanup = repository
          .mark_extract_cleanup_required(recovery_draft.id, "cleanup-test", failure.clone())
          .await
          .expect("persist interrupted compensation");
        assert_eq!(cleanup.status, WorkspaceContentOperationStatus::CleanupRequired);
        if cancelled {
          assert_eq!(
            cleanup.error.as_ref().unwrap().message(),
            "workspace content cancellation cleanup requires retry"
          );
          assert!(repository.resume_cleanup_required(recovery_draft.id).await.is_err());
        } else {
          assert_eq!(cleanup.error, Some(failure.clone()));
          let resumed = repository
            .resume_cleanup_required(recovery_draft.id)
            .await
            .expect("resume only cleanup");
          assert_eq!(resumed.status, WorkspaceContentOperationStatus::CleanupRequired);
          assert_eq!(resumed.error, Some(failure.clone()));
        }
        if !cancelled {
          let unavailable_storage = Arc::new(InterleavedPublicationStorage {
            inner: storage.clone(), paused_key: String::new(),
            written: tokio::sync::Notify::new(), resume: tokio::sync::Notify::new(),
            reject_deletes: true,
          });
          let interrupted = WorkspaceContentExtractRecoveryService::new(
            repository.clone(), repository.clone(), unavailable_storage,
            "extract-recovery-unavailable-storage".into(),
          ).recover(recovery_draft.id, failure.clone()).await;
          assert!(matches!(interrupted, Err(AuthError::Storage(code)) if code == WorkspaceContentErrorCode::BlobCompensationFailed.as_str()));
          let retained = repository.get(recovery_draft.id).await.unwrap().unwrap();
          assert_eq!(retained.status, WorkspaceContentOperationStatus::CleanupRequired);
          assert_eq!(retained.error, Some(failure.clone()), "cleanup failure never replaces the originating publication failure");
          assert_eq!(retained.target_workspace_id, Some(recovery_target_id));
          assert!(storage.read_blob(&private_key).await.is_ok(), "failed deletion retains private bytes and their recovery intent");
          assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_content_operation_compensations WHERE operation_id=$1 AND completed_at IS NULL")
            .bind(recovery_draft.id).fetch_one(&pool).await.unwrap(), 1);
        }
        let recovered = WorkspaceContentExtractRecoveryService::new(
          repository.clone(),
          repository.clone(),
          storage.clone(),
          "extract-recovery-test".to_string(),
        )
        .recover(recovery_draft.id, failure.clone())
        .await
        .expect("compensate unpublished Extract");
        assert_eq!(
          recovered.status,
          if cancelled {
            WorkspaceContentOperationStatus::Cancelled
          } else {
            WorkspaceContentOperationStatus::Failed
          }
        );
        assert_eq!(recovered.error, if cancelled { None } else { Some(failure) });
        assert_eq!(recovered.target_workspace_id, None);
        assert!(matches!(storage.read_blob(&private_key).await, Err(PortError::NotFound(_))), "operation-private bytes must be removed before their target");
        assert_eq!(sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_content_operation_compensations WHERE operation_id=$1")
          .bind(recovery_draft.id).fetch_one(&pool).await.unwrap(), 0, "completed intents must not retain a RESTRICT reference");
        assert!(
          !sqlx::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM workspaces WHERE id = $1)")
            .bind(recovery_target_id)
            .fetch_one(&pool)
            .await
            .unwrap(),
          "pre-publication compensation removes only the operation-owned hidden target"
        );

        sqlx::query("DELETE FROM workspace_content_operations WHERE id = $1")
          .bind(recovery_draft.id)
          .execute(&pool)
          .await
          .unwrap();
      }
    }
    }).catch_unwind().await;
    sqlx::query("DELETE FROM workspace_content_operation_requests WHERE operation_id = ANY($1)")
      .bind(&fixture_operations)
      .execute(&pool)
      .await
      .expect("remove exact fixture Undo request edges");
    // Immediate RESTRICT checks cannot rely on the row order of a multi-row
    // parent DELETE. Remove this fixture's inverse receipt edges explicitly.
    sqlx::query("DELETE FROM workspace_content_extract_targets WHERE operation_id = ANY($1)")
      .bind(&fixture_operations)
      .execute(&pool)
      .await
      .expect("remove exact fixture counter-Move receipt edges");
    sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
      .bind(&fixture_operations)
      .execute(&pool)
      .await
      .expect("clean exact Extract operation fixtures even after assertion failure");
    helpers::cleanup_workspaces(&pool, &fixture_workspaces).await;
    let remaining: i64 = sqlx::query_scalar("SELECT count(*) FROM workspaces WHERE id = ANY($1)")
      .bind(&fixture_workspaces)
      .fetch_one(&pool)
      .await
      .expect("verify Extract workspace cleanup");
    if let Some((organization_id, unit_id, previous_policy)) = organization_fixture {
      helpers::cleanup_organization_units(&pool, &[unit_id]).await;
      sqlx::query("UPDATE organization_policy SET manager_can_create_workspaces = $2 WHERE organization_id = $1")
        .bind(organization_id)
        .bind(previous_policy)
        .execute(&pool)
        .await
        .expect("restore original OU creation policy");
    }
    helpers::cleanup_users(&pool, &[actor_id, workspace_owner_id]).await;
    assert_eq!(remaining, 0, "Extract fixture cleanup must not hide a SQL failure");
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}
