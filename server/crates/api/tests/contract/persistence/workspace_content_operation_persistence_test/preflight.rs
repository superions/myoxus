// SPDX-License-Identifier: AGPL-3.0-or-later
//! Preflight, durable state, and task source discovery persistence tests.

use super::*;

pub(super) fn run_folder_preflight_reconciles_organizer_targets_for_move_and_extract() {
  helpers::block_on_large_stack(
    "folder_preflight_reconciles_organizer_targets_for_move_and_extract",
    || async {
      let (_app, pool, auth) = helpers::setup_app().await;
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_folder_preflight_actor").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let move_target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      use futures_util::FutureExt;
      let outcome = std::panic::AssertUnwindSafe(async {
      seed_organizer_root(&pool, source_workspace_id, actor_id).await;
      seed_organizer_root(&pool, move_target_workspace_id, actor_id).await;

      let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
      let organizer = OrganizerService::new(doc_service.clone());
      let root_folder_id = Uuid::new_v4().to_string();
      let nested_folder_id = Uuid::new_v4().to_string();
      organizer
        .create_folder(
          source_workspace_id,
          CreateOrganizerFolder {
            id: root_folder_id.clone(),
            parent_id: None,
            name: "Folder preflight root".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create preflight root folder");
      organizer
        .create_folder(
          source_workspace_id,
          CreateOrganizerFolder {
            id: nested_folder_id.clone(),
            parent_id: Some(root_folder_id.clone()),
            name: "Folder preflight nested".to_string(),
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("create nested preflight folder");

      let document_id = Uuid::new_v4();
      let document_key = Uuid::new_v4().to_string();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by)
         VALUES ($1, $2, $3, '', $4, $4)",
      )
      .bind(document_id)
      .bind(source_workspace_id)
      .bind(&document_key)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed folder preflight document");
      let referenced_id = Uuid::new_v4();
      let referenced_key = "G-BOQ6jk9Ko2uqJ0eplg3";
      let incidental_key = "unrelated-plain-text";
      for key in [referenced_key, incidental_key] {
        sqlx::query("INSERT INTO docs (id, workspace_id, external_id, title, created_by, updated_by) VALUES ($1, $2, $3, 'Reference target', $4, $4)")
          .bind(if key == referenced_key { referenced_id } else { Uuid::new_v4() })
          .bind(source_workspace_id).bind(key).bind(actor_id).execute(&pool).await.expect("seed reference target");
      }
      // Deliberately retain an obsolete index entry like the reported incident.
      // The current leaf and workspace-local external key are authoritative.
      sqlx::query("INSERT INTO document_graph_occurrences (workspace_id, source_doc_id, source_block_id, raw_target_doc_id, target_doc_id, link_kind, params_key, target_state) VALUES ($1, $2, 'linked', $3, NULL, 'embed_linked_doc', 'none', 'unresolved')")
        .bind(source_workspace_id).bind(document_id).bind(referenced_key).execute(&pool).await.expect("seed stale reference projection");
      let leaf = {
        use yrs::{Doc, Map, ReadTxn, Transact};
        let leaf = Doc::new();
        let blocks = leaf.get_or_insert_map("blocks");
        let mut txn = leaf.transact_mut();
        let link = blocks.insert(&mut txn, "linked", yrs::MapPrelim::default());
        link.insert(&mut txn, "sys:flavour", "myoxus:embed-linked-doc");
        link.insert(&mut txn, "prop:pageId", referenced_key);
        let paragraph = blocks.insert(&mut txn, "plain", yrs::MapPrelim::default());
        paragraph.insert(&mut txn, "sys:flavour", "myoxus:paragraph");
        paragraph.insert(&mut txn, "prop:text", incidental_key);
        txn.encode_state_as_update_v1(&yrs::StateVector::default())
      };
      sqlx::query(
        "INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence)
         VALUES ($1, $2, $3, 1)",
      )
      .bind(document_id)
      .bind(source_workspace_id)
      .bind(leaf)
      .execute(&pool)
      .await
      .expect("seed folder preflight document update");
      organizer
        .create_link(
          source_workspace_id,
          CreateOrganizerLink {
            id: Uuid::new_v4().to_string(),
            parent_id: nested_folder_id,
            link_type: OrganizerLinkType::Doc,
            target_id: document_key.clone(),
            target_workspace_id: None,
            index: Some("a0".to_string()),
          },
        )
        .await
        .expect("link folder preflight document");

      let collection_catalog = {
        use yrs::{Doc, Map, ReadTxn, Transact};
        let root = Doc::new();
        root.get_or_insert_map("setting").insert(&mut root.transact_mut(), "collections",
          yrs::Any::Array(vec![yrs::Any::Map(Arc::new(std::collections::HashMap::from([
            ("id".into(), yrs::Any::from("retained-collection")),
            ("futureRule".into(), yrs::Any::from("preserved")),
            ("allowList".into(), yrs::Any::Array(vec![yrs::Any::from(referenced_key)].into())),
          ])))].into()));
        root.transact().encode_state_as_update_v1(&yrs::StateVector::default())
      };
      sqlx::query("INSERT INTO doc_updates (doc_id, workspace_id, payload, sequence) VALUES ($1, $1, $2, 2)")
        .bind(source_workspace_id).bind(&collection_catalog).execute(&pool).await.unwrap();
      organizer.create_link(source_workspace_id, CreateOrganizerLink {
        id: Uuid::new_v4().to_string(), parent_id: root_folder_id.clone(),
        link_type: OrganizerLinkType::Collection, target_id: "retained-collection".into(),
        target_workspace_id: None, index: Some("a1".into()),
      }).await.expect("ordinary placement reads the canonical catalog");
      let source_catalog_before = yjs::extract_workspace_collections(&doc_service.load_full_doc_consistent(source_workspace_id, source_workspace_id).await.unwrap()).unwrap();
      let graph_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone());
      let mut requests = vec![
        WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::Move,
          source_workspace_id,
          target_workspace_id: move_target_workspace_id,
          selection: WorkspaceContentOperationSelection::Resources {
            resources: vec![resource(
              source_workspace_id,
              WorkspaceContentResourceKind::Folder,
              root_folder_id.clone(),
            )],
          },
          copy_document_acl: false,
          extract_workspace_name: None, git_sync_choice: None,
          link_entry_id: None,
          link_parent_id: None,
          link_index: None,
        },
        WorkspaceContentOperationRequest {
          kind: WorkspaceContentOperationKind::ExtractFolder,
          source_workspace_id,
          target_workspace_id: Uuid::new_v4(),
          selection: WorkspaceContentOperationSelection::FolderSubtree {
            folder_id: root_folder_id.clone(),
          },
          copy_document_acl: false,
          extract_workspace_name: Some("Folder preflight extract".to_string()), git_sync_choice: None,
          link_entry_id: None,
          link_parent_id: None,
          link_index: None,
        },
      ];
      requests.push(WorkspaceContentOperationRequest { kind: WorkspaceContentOperationKind::Copy, ..requests[0].clone() });

      for request in requests {
        sqlx::query("UPDATE docs SET deleted_at = NULL WHERE id = $1")
          .bind(document_id)
          .execute(&pool)
          .await
          .expect("restore authoritative document");
        let complete = graph_source
          .prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new())
          .await
          .expect("prepare fully materialized folder graph");
        let complete = WorkspaceContentGraphBuilder
          .build(complete.input)
          .expect("build fully materialized folder graph");
        assert_eq!(complete.resources.len(), 3);
        assert_eq!(
          complete
            .resources
            .iter()
            .find(|resource| resource.resource.resource_id() == document_key)
            .expect("untitled document remains in graph")
            .display_name
            .as_deref(),
          Some("")
        );
        assert!(
          complete.blockers.is_empty(),
          "a complete folder graph must be executable"
        );
        assert!(
          complete
            .references
            .iter()
            .any(|reference| reference.target.resource_id() == referenced_key)
        );
        assert!(
          !complete
            .references
            .iter()
            .any(|reference| reference.target.resource_id() == incidental_key)
        );

        assert!(!complete.mappings.iter().any(|mapping| mapping.mapping.source.kind() == WorkspaceContentResourceKind::Collection));
        assert!(!complete.resources.iter().any(|item| item.resource.resource_id() == referenced_key), "lateral Collection allow-list documents are not adopted");
        let mappings = complete.mappings.iter().map(|planned| planned.mapping.clone()).collect::<Vec<_>>();
        let projection = organizer.project_move(source_workspace_id, request.target_workspace_id, &mappings, &[]).await.unwrap();
        assert!(projection.target_rows.iter().any(|row| row.row_type == "collection" && row.data == "retained-collection" && row.target_workspace_id == Some(source_workspace_id)));
        assert_eq!(yjs::extract_workspace_collections(&doc_service.load_full_doc_consistent(source_workspace_id, source_workspace_id).await.unwrap()).unwrap(), source_catalog_before);

        sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
          .bind(referenced_id)
          .execute(&pool)
          .await
          .expect("delete typed reference target");
        let missing = WorkspaceContentGraphBuilder
          .build(
            graph_source
              .prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new())
              .await
              .expect("prepare missing typed reference")
              .input,
          )
          .expect("build missing typed reference");
        assert!(missing.blockers.is_empty(), "contained reference absence must not block transfer");
        assert!(missing.missing_resources.is_empty(), "only missing direct roots need source repair");
        assert!(missing.references.iter().any(|reference| reference.target.resource_id() == referenced_key && reference.placement == myoxus_application::workspace_content_operation::preflight::WorkspaceContentReferencePlacement::Broken));
        let projection = myoxus_api::graphql::auth::WorkspaceContentPreflightType::from_result(
          myoxus_application::workspace_content_operation::control::WorkspaceContentPreflightResult {
            operation: operation(Uuid::new_v4(), Uuid::new_v4(), actor_id, source_workspace_id, request.target_workspace_id, "reference-preview"),
            preflight: myoxus_application::workspace_content_operation::authorization::WorkspaceContentAuthorizedPreflight {
              legacy_empty_revision: None,
              graph: missing.clone(), membership_impacts: Vec::new(), extract_memberships: Vec::new(),
              extract_target_principal: None, git_sync_plan: None, required_confirmations: Vec::new(), blockers: Vec::new(), revision: missing.revision.clone(),
            },
          }, None,
        ).unwrap();
        assert!(projection.missing_resources.is_empty(), "the consuming API must not tell the user to repair an admitted omission");
        sqlx::query("UPDATE docs SET deleted_at = NULL WHERE id = $1")
          .bind(referenced_id)
          .execute(&pool)
          .await
          .expect("restore typed reference target");

        sqlx::query("UPDATE docs SET deleted_at = now() WHERE id = $1")
          .bind(document_id)
          .execute(&pool)
          .await
          .expect("remove authoritative document while retaining its Organizer edge");
        let dangling = graph_source
          .prepare(Uuid::nil(), Uuid::nil(), &request, Vec::new())
          .await
          .expect("prepare dangling Organizer graph");
        let dangling = WorkspaceContentGraphBuilder
          .build(dangling.input)
          .expect("classify an absent Organizer target without an internal graph error");
        assert!(dangling.blockers.is_empty());
        assert!(dangling.missing_resources.is_empty());
        assert_eq!(dangling.resources.len(), 2, "both containing folders survive the omitted placement");
        assert!(dangling.broken_reference_count >= 1);
        let mappings = dangling.mappings.iter().map(|planned| planned.mapping.clone()).collect::<Vec<_>>();
        let before = organizer.snapshot(source_workspace_id).await.unwrap();
        let resolver = PgWorkspaceContentRedirectRepository::new(pool.clone(), doc_service.clone());
        let decisions = myoxus_application::workspace_content_operation::organizer_stage::prepare_organizer_reference_decisions(
          &before, &mappings, |resource| {
            let resolver = &resolver;
            async move { resolver.canonical_reference(&resource).await }
          },
        ).await.expect("canonical Organizer decisions");
        let copy = organizer.project_copy(Uuid::new_v4(), source_workspace_id, request.target_workspace_id, &mappings, &decisions).await.unwrap();
        let moved = organizer.project_move(source_workspace_id, request.target_workspace_id, &mappings, &decisions).await.unwrap();
        for rows in [&copy.rows, &moved.target_rows] {
          assert_eq!(rows.iter().filter(|row| row.is_folder()).count(), 2);
          assert!(!rows.iter().any(|row| row.data == document_key));
          assert!(rows.iter().any(|row| row.row_type == "collection" && row.target_workspace_id == Some(source_workspace_id)));
        }
        assert_eq!(organizer.snapshot(source_workspace_id).await.unwrap(), before, "projections do not repair the source");
      }

      // An offline profile cannot prove that no unbound authored file occupies
      // the selected physical subtree; a complete branch capture can.
      sqlx::query("UPDATE docs SET deleted_at = NULL WHERE id = $1")
        .bind(document_id).execute(&pool).await.unwrap();
      let profile_id = Uuid::new_v4();
      sqlx::query("INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
        VALUES ($1, $2, $3, 'https://git.example.test/team/repo.git', 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', false)")
        .bind(profile_id).bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
      let binding_id = Uuid::new_v4();
      let bound_path = "content/folder-preflight-root/folder-preflight-nested/doc.md";
      sqlx::query("INSERT INTO git_sync_document_bindings (id, profile_id, workspace_id, doc_id, sync_id, repo_path)
        VALUES ($1, $2, $3, $4, $5, $6)")
        .bind(binding_id).bind(profile_id).bind(source_workspace_id).bind(document_id)
        .bind(Uuid::new_v4()).bind(bound_path).execute(&pool).await.unwrap();
      let request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::ExtractFolder,
        source_workspace_id,
        target_workspace_id: Uuid::new_v4(),
        selection: WorkspaceContentOperationSelection::FolderSubtree { folder_id: root_folder_id.clone() },
        copy_document_acl: false,
        extract_workspace_name: Some("Git scope preflight".into()),
        git_sync_choice: None,
        link_entry_id: None, link_parent_id: None, link_index: None,
      };
      let offline = graph_source.prepare(actor_id, Uuid::new_v4(), &request, Vec::new()).await.unwrap();
      let offline_plan = offline.authorization_options.git_sync_plan.as_ref().expect("Git profile is present");
      assert_eq!(offline_plan.choice, myoxus_application::workspace_content_operation::WorkspaceContentGitSyncChoice::Move);
      assert!(offline.authorization_options.git_sync_blockers.contains(&WorkspaceContentBlocker::GitSyncOwnershipUnproven));
      let overview_path = format!("{}/README.md", offline_plan.target_root);
      let overview_hash = hex::encode(sha2::Sha256::digest(b"generated overview"));
      let body_hash = hex::encode(sha2::Sha256::digest(b"bound document"));
      let manifest = GitSyncManifest::new(
        source_workspace_id,
        "recorded".into(),
        vec![GitSyncManifestFolder {
          organizer_id: root_folder_id.clone(), parent_organizer_id: None,
          name: "Folder preflight root".into(), organizer_path: vec![root_folder_id.clone()],
          path: vec!["Folder preflight root".into()], repo_dir: None,
          overview: Some(GitSyncManifestOverview { repo_path: overview_path.clone(), content_hash: overview_hash.clone() }),
        }],
        vec![GitSyncManifestDocument {
          doc_id: document_id, organizer_entry_id: None,
          organizer_folder_ids: vec![root_folder_id.clone()], repo_path: bound_path.into(),
          title: "".into(), content_hash: body_hash.clone(), source_format: None,
        }],
      );
      let captured = WorkspaceContentGitSyncCapture {
        remote_verified: true,
        head_oid: "1234567890abcdef".into(), manifest,
        observed_paths: BTreeSet::from([overview_path.clone(), bound_path.into()]),
        path_hashes: [(overview_path, overview_hash), (bound_path.into(), body_hash)]
          .into_iter().collect(),
        document_body_hashes: [(bound_path.into(), hex::encode(Sha256::digest(b"bound document")))].into_iter().collect(),
      };
      let git_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone())
        .with_git_capture(Arc::new(ExtractBranchFixture(captured.clone())));
      let prepared = git_source.prepare(actor_id, Uuid::new_v4(), &request, Vec::new()).await.unwrap();
      assert!(prepared.authorization_options.git_sync_blockers.is_empty(), "remote inventory must prove the nested subtree");
      assert_eq!(prepared.authorization_options.git_sync_plan.as_ref().unwrap().documents.len(), 1);
      let mut unowned_capture = captured.clone();
      unowned_capture.observed_paths.insert(format!("{}/unbound.md", offline_plan.target_root));
      let unowned_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone())
        .with_git_capture(Arc::new(ExtractBranchFixture(unowned_capture)));
      let unowned = unowned_source.prepare(actor_id, Uuid::new_v4(), &request, Vec::new()).await.unwrap();
      assert!(unowned.authorization_options.git_sync_blockers.contains(&WorkspaceContentBlocker::GitSyncOwnershipUnproven),
        "an authored file absent from both bindings and generated manifest outputs cannot cross ownership boundaries");
      let mut changed_body = captured.clone();
      changed_body.document_body_hashes.insert(bound_path.into(), hex::encode(Sha256::digest(b"changed document")));
      let changed_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone())
        .with_git_capture(Arc::new(ExtractBranchFixture(changed_body)));
      let changed = changed_source.prepare(actor_id, Uuid::new_v4(), &request, Vec::new()).await.unwrap();
      assert!(changed.authorization_options.git_sync_blockers.contains(&WorkspaceContentBlocker::GitSyncOwnershipUnproven),
        "a remotely edited body invalidates the last manifest ownership evidence");
      sqlx::query("UPDATE git_sync_document_bindings SET repo_path = 'content/outside.md' WHERE id = $1")
        .bind(binding_id).execute(&pool).await.unwrap();
      let escaped = git_source.prepare(actor_id, Uuid::new_v4(), &request, Vec::new()).await.unwrap();
      assert!(escaped.authorization_options.git_sync_blockers.contains(&WorkspaceContentBlocker::GitSyncScopeAmbiguous),
        "a bound selected document outside the physical subtree must block before publication");
      sqlx::query("UPDATE git_sync_document_bindings SET repo_path = $2 WHERE id = $1")
        .bind(binding_id).bind(bound_path).execute(&pool).await.unwrap();
      let empty_folder_id = Uuid::new_v4().to_string();
      organizer.create_folder(source_workspace_id, CreateOrganizerFolder {
        id: empty_folder_id.clone(), parent_id: Some(root_folder_id.clone()),
        name: "Empty".into(), index: Some("a9".into()),
      }).await.unwrap();
      let empty_overview = format!("{}/empty/README.md", offline_plan.target_root);
      let mut empty_capture = captured;
      empty_capture.manifest.folders.push(GitSyncManifestFolder {
        organizer_id: empty_folder_id.clone(), parent_organizer_id: Some(root_folder_id.clone()),
        name: "Empty".into(), organizer_path: vec![root_folder_id, empty_folder_id.clone()],
        path: vec!["Folder preflight root".into(), "Empty".into()], repo_dir: None,
        overview: Some(GitSyncManifestOverview { repo_path: empty_overview.clone(), content_hash: hex::encode(Sha256::digest(b"empty overview")) }),
      });
      empty_capture.observed_paths.insert(empty_overview.clone());
      empty_capture.path_hashes.insert(empty_overview, hex::encode(Sha256::digest(b"empty overview")));
      let empty_source = PgWorkspaceContentGraphSource::new(pool.clone(), doc_service.clone())
        .with_git_capture(Arc::new(ExtractBranchFixture(empty_capture)));
      let empty_request = WorkspaceContentOperationRequest {
        selection: WorkspaceContentOperationSelection::FolderSubtree { folder_id: empty_folder_id },
        target_workspace_id: Uuid::new_v4(), ..request
      };
      let empty = empty_source.prepare(actor_id, Uuid::new_v4(), &empty_request, Vec::new()).await.unwrap();
      assert!(empty.authorization_options.git_sync_blockers.is_empty(), "a manifest-owned empty folder has physical proof: {:?} root={:?} docs={:?}", empty.authorization_options.git_sync_blockers, empty.authorization_options.git_sync_plan.as_ref().map(|plan| &plan.target_root), empty.authorization_options.git_sync_plan.as_ref().map(|plan| &plan.documents));
      assert!(empty.authorization_options.git_sync_plan.as_ref().unwrap().documents.is_empty());
      let other_profile = Uuid::new_v4();
      sqlx::query("INSERT INTO git_sync_profiles (id, workspace_id, owner_id, repo_url, branch, root_path, sync_direction, trigger_mode, auth_method, enabled)
        VALUES ($1, $2, $3, 'https://git.example.test/team/other.git', 'main', 'content/', 'Bidirectional', 'Manual', 'HttpsToken', false)")
        .bind(other_profile).bind(source_workspace_id).bind(actor_id).execute(&pool).await.unwrap();
      let ambiguous = empty_source.prepare(actor_id, Uuid::new_v4(), &empty_request, Vec::new()).await.unwrap();
      assert_eq!(ambiguous.authorization_options.git_sync_blockers, vec![WorkspaceContentBlocker::GitSyncScopeAmbiguous]);
      assert!(ambiguous.authorization_options.git_sync_plan.is_none(), "multiple profiles never choose a winner");

      }).catch_unwind().await;
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, move_target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id]).await;
      if let Err(panic) = outcome {
        std::panic::resume_unwind(panic);
      }
    },
  );
}

pub(super) async fn run_durable_workspace_content_state_is_atomic_bounded_and_idempotent(pool: sqlx::PgPool) {
  let options = pool.connect_options();
  pool.close().await;
  helpers::block_on_large_stack(
    "durable_workspace_content_state_is_atomic_bounded_and_idempotent",
    move || async move {
      let pool = sqlx::postgres::PgPoolOptions::new()
        .max_connections(2)
        .connect_with((*options).clone())
        .await
        .expect("connect owned outbox test database");
      myoxus_infrastructure::tls::initialize_crypto_provider();
      myoxus_infrastructure::migrations::run(&pool).await.expect("migrations");
      let (_app, pool, auth) = helpers::setup_app_with_pool(pool).await;
      assert_dependency_manifest_matches_schema(&pool).await;
      let xws_product_trigger_count: i64 = sqlx::query_scalar(
        "SELECT count(*) FROM pg_trigger
         WHERE NOT tgisinternal AND tgname LIKE 'xws_guard_%'",
      )
      .fetch_one(&pool)
      .await
      .expect("inspect migrated trigger catalog");
      assert_eq!(
        xws_product_trigger_count, 0,
        "workspace-content operations must not add feature-specific triggers to product writes"
      );
      let lease_table_exists: bool =
        sqlx::query_scalar("SELECT to_regclass('public.workspace_content_operation_leases') IS NOT NULL")
          .fetch_one(&pool)
          .await
          .expect("inspect migrated relation catalog");
      assert!(
        !lease_table_exists,
        "workspace-content operations must not retain a feature-local resource lease table"
      );
      let (actor_id, _session) = helpers::seed_user(&pool, &auth, "xws_state_actor").await;
      let (recipient_id, _session) = helpers::seed_user(&pool, &auth, "xws_state_recipient").await;
      let (inactive_id, _session) = helpers::seed_user(&pool, &auth, "xws_state_inactive").await;
      let source_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let target_workspace_id = helpers::create_workspace(&pool, actor_id).await;
      let repository = Arc::new(PgWorkspaceContentOperationRepository::new(
        pool.clone(),
        crate::helpers::database_starter_catalog(),
      ));
      sqlx::query(
        r#"
        INSERT INTO workspace_memberships (workspace_id, user_id, role, status)
        VALUES
          ($1, $3, 'Admin', 'Accepted'),
          ($1, $4, 'Manager', 'Pending'),
          ($2, $3, 'Reader', 'Pending')
        "#,
      )
      .bind(source_workspace_id)
      .bind(target_workspace_id)
      .bind(recipient_id)
      .bind(inactive_id)
      .execute(&pool)
      .await
      .expect("seed membership impact states");
      let graph = membership_graph(source_workspace_id, target_workspace_id);
      let authorizer = WorkspaceContentAuthorizer::new(
        Arc::new(PermissionService::new(auth.clone())),
        PgWorkspaceContentAuthorizationSource::new(pool.clone()),
      );
      let preview = authorizer
        .preflight(actor_id, graph.clone(), WorkspaceContentAuthorizationOptions::default())
        .await
        .expect("authorize without a source-member enrollment plan");
      assert!(preview.blockers.is_empty());
      assert!(preview.membership_impacts.is_empty());
      assert!(preview.required_confirmations.is_empty());
      sqlx::query(
        r#"
        UPDATE workspace_memberships
        SET status = CASE WHEN user_id = $3 THEN 'Accepted' ELSE 'Revoked' END
        WHERE workspace_id IN ($1, $2)
          AND user_id IN ($3, $4)
        "#,
      )
      .bind(source_workspace_id)
      .bind(target_workspace_id)
      .bind(recipient_id)
      .bind(inactive_id)
      .execute(&pool)
      .await
      .expect("accept target and revoke inactive source");
      let refreshed = authorizer
        .preflight(actor_id, graph, WorkspaceContentAuthorizationOptions::default())
        .await
        .expect("membership changes do not become transfer prerequisites");
      assert!(refreshed.membership_impacts.is_empty());
      assert_eq!(refreshed.revision, preview.revision);
      let manifest_hash = "a".repeat(64);
      let mut record = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &manifest_hash,
      );
      record.preview_revision = Some("api-preflight-revision".to_string());

      // Exercise both deployed SQL allowlists and repository readback, not
      // only enum serialization. The SQLx fixture owns all temporary rows.
      let mut diagnostic = record.clone();
      diagnostic.id = Uuid::new_v4();
      diagnostic.idempotency_id = Uuid::new_v4();
      repository
        .create_or_get(diagnostic.clone())
        .await
        .expect("diagnostic operation");
      for (before, after) in [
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
          .transition(diagnostic.id, before, after, None, Some("cause-contract"))
          .await
          .unwrap();
      }
      repository
        .append_compensation(WorkspaceContentCompensationIntent {
          operation_id: diagnostic.id,
          sequence: 0,
          kind: "delete_operation_blob".into(),
          target: resource(
            target_workspace_id,
            WorkspaceContentResourceKind::Blob,
            "diagnostic-owned-blob",
          ),
          target_kind_override: None,
        })
        .await
        .unwrap();
      for code in [
        WorkspaceContentErrorCode::MoveContentRevisionChanged,
        WorkspaceContentErrorCode::MoveWorkspaceRootChanged,
        WorkspaceContentErrorCode::MoveRecipientSnapshotChanged,
        WorkspaceContentErrorCode::MoveRelatedRowsChanged,
        WorkspaceContentErrorCode::PublicationSerializationConflict,
        WorkspaceContentErrorCode::PublicationDeadlock,
        WorkspaceContentErrorCode::ExtractRecoveryStateChanged,
        WorkspaceContentErrorCode::OperationStateInvalid,
      ] {
        let failure = RedactedWorkspaceContentError::new(code, code.safe_message().unwrap())
          .unwrap()
          .with_phase("publication");
        repository
          .transition(
            diagnostic.id,
            WorkspaceContentOperationStatus::Running,
            WorkspaceContentOperationStatus::Running,
            Some(failure.clone()),
            Some("cause-contract"),
          )
          .await
          .unwrap();
        assert_eq!(
          repository.get(diagnostic.id).await.unwrap().unwrap().error,
          Some(failure)
        );
        sqlx::query("UPDATE workspace_content_operation_compensations SET last_error_code=$2, last_error_message=$3 WHERE operation_id=$1")
          .bind(diagnostic.id).bind(code.as_str()).bind(code.safe_message().unwrap()).execute(&pool).await.expect("precise compensation cause persists");
        let stored: String = sqlx::query_scalar(
          "SELECT last_error_code FROM workspace_content_operation_compensations WHERE operation_id=$1",
        )
        .bind(diagnostic.id)
        .fetch_one(&pool)
        .await
        .unwrap();
        assert_eq!(stored, code.as_str());
      }
      sqlx::query("DELETE FROM workspace_content_operations WHERE id=$1")
        .bind(diagnostic.id)
        .execute(&pool)
        .await
        .expect("remove diagnostic fixture before outbox assertions");

      let (first, second) = tokio::join!(
        repository.create_or_get(record.clone()),
        repository.create_or_get(record.clone())
      );
      let first = first.expect("first idempotent create");
      let second = second.expect("concurrent idempotent replay");
      assert_ne!(
        first.created, second.created,
        "exactly one concurrent caller must insert"
      );
      assert_eq!(first.record.id, second.record.id);

      let mut changed_replay = record.clone();
      changed_replay.kind = WorkspaceContentOperationKind::Move;
      assert!(
        is_invalid_input(repository.create_or_get(changed_replay).await),
        "an idempotency id must not accept changed immutable input"
      );

      let source_doc = resource(
        source_workspace_id,
        WorkspaceContentResourceKind::Document,
        "source-doc",
      );
      let operation_request = WorkspaceContentOperationRequest {
        kind: WorkspaceContentOperationKind::Copy,
        source_workspace_id,
        target_workspace_id,
        selection: WorkspaceContentOperationSelection::Resources {
          resources: vec![source_doc.clone()],
        },
        copy_document_acl: false,
        extract_workspace_name: None,
        git_sync_choice: None,
        link_entry_id: None,
        link_parent_id: None,
        link_index: None,
      };
      repository
        .store_request(record.id, &operation_request, None)
        .await
        .expect("persist exact API request");
      repository
        .store_request(record.id, &operation_request, None)
        .await
        .expect("exact API request replay");
      assert!(
        is_invalid_input(
          repository
            .store_request(
              record.id,
              &WorkspaceContentOperationRequest {
                copy_document_acl: true,
                ..operation_request.clone()
              },
              None,
            )
            .await
        ),
        "the persisted request must reject an idempotency replay with changed options"
      );
      let target_doc = resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Document,
        "target-doc",
      );
      let mapping = WorkspaceContentIdMapping::new(source_doc.clone(), target_doc.clone()).expect("same-kind mapping");
      let reversed_mapping =
        WorkspaceContentIdMapping::new(target_doc.clone(), source_doc.clone()).expect("same-kind mapping");
      assert!(
        matches!(repository.store_manifest(record.id, &manifest_hash, &[reversed_mapping], &[]).await,
          Err(AuthError::InvalidInput(code)) if code == WorkspaceContentErrorCode::MappingPlanInvalid.as_str()),
        "manifest resources must stay inside their declared source/target boundary"
      );
      let staging = WorkspaceContentStagingEntry::new(
        record.id,
        0,
        target_doc.clone(),
        format!("workspace-content/{}/document", record.id),
        "b".repeat(64),
        4096,
      )
      .expect("bounded staging entry");
      repository
        .store_manifest(
          record.id,
          &manifest_hash,
          std::slice::from_ref(&mapping),
          std::slice::from_ref(&staging),
        )
        .await
        .expect("store complete manifest");
      repository
        .store_manifest(
          record.id,
          &manifest_hash,
          std::slice::from_ref(&mapping),
          std::slice::from_ref(&staging),
        )
        .await
        .expect("exact manifest replay");
      assert_eq!(repository.list_mappings(record.id).await.unwrap(), vec![mapping]);
      assert_eq!(
        repository.list_staging_entries(record.id).await.unwrap(),
        vec![staging.clone()]
      );

      let changed_staging = WorkspaceContentStagingEntry::new(
        record.id,
        0,
        target_doc.clone(),
        staging.object_key(),
        "c".repeat(64),
        staging.size_bytes,
      )
      .expect("changed but structurally valid staging entry");
      assert!(
        matches!(repository.store_manifest(record.id, &manifest_hash, &[], &[changed_staging]).await,
          Err(AuthError::InvalidInput(code)) if code == WorkspaceContentErrorCode::StagingReplayConflict.as_str()),
        "divergent or incomplete manifest replay must fail atomically"
      );
      assert_eq!(
        repository.list_staging_entries(record.id).await.unwrap(),
        vec![staging.clone()]
      );

      let previewed = repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Draft,
          WorkspaceContentOperationStatus::Previewed,
          None,
          Some("api-node-redacted"),
        )
        .await
        .expect("legal compare-and-transition");
      assert_eq!(previewed.status, WorkspaceContentOperationStatus::Previewed);
      assert!(
        is_invalid_input(
          repository
            .transition(
              record.id,
              WorkspaceContentOperationStatus::Draft,
              WorkspaceContentOperationStatus::Queued,
              None,
              None,
            )
            .await
        ),
        "stale expected state must not transition"
      );
      assert!(
        is_invalid_input(
          repository
            .transition(
              record.id,
              WorkspaceContentOperationStatus::Previewed,
              WorkspaceContentOperationStatus::Succeeded,
              None,
              None,
            )
            .await
        ),
        "illegal state edge must not transition"
      );
      assert!(
        repository
          .queue_previewed(&WorkspaceContentExecuteRequest {
            operation_id: record.id,
            actor_id: recipient_id,
            revision: "api-preflight-revision".to_string(),
            confirmations: Vec::new(),
          })
          .await
          .is_err(),
        "a different actor must not queue another actor's operation"
      );
      assert!(
        repository
          .queue_previewed(&WorkspaceContentExecuteRequest {
            operation_id: record.id,
            actor_id,
            revision: "stale-revision".to_string(),
            confirmations: Vec::new(),
          })
          .await
          .is_err(),
        "a stale execute revision must not mutate the operation"
      );
      repository
        .store_execution_memberships(
          record.id,
          &[WorkspaceContentExecutionMembership {
            user_id: recipient_id,
            role: WorkspaceRole::Admin,
          }],
        )
        .await
        .expect("persist exact execution membership plan");
      let queued_record = repository
        .queue_previewed(&WorkspaceContentExecuteRequest {
          operation_id: record.id,
          actor_id,
          revision: "api-preflight-revision".to_string(),
          confirmations: Vec::new(),
        })
        .await
        .expect("queue actor-bound current preflight");
      assert_eq!(queued_record.status, WorkspaceContentOperationStatus::Queued);
      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Queued,
          WorkspaceContentOperationStatus::Running,
          None,
          Some("worker-node-redacted"),
        )
        .await
        .expect("claim operation");

      let transient = RedactedWorkspaceContentError::new(
        WorkspaceContentErrorCode::StorageUnavailable,
        "Operation storage is temporarily unavailable.",
      )
      .unwrap()
      .with_phase("blob_materialization");
      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Running,
          WorkspaceContentOperationStatus::Running,
          Some(transient.clone()),
          Some("retry-worker"),
        )
        .await
        .expect("persist actual retry failure");
      assert_eq!(repository.get(record.id).await.unwrap().unwrap().error, Some(transient));
      let latest = RedactedWorkspaceContentError::new(
        WorkspaceContentErrorCode::DatabaseUnavailable,
        "The operation repository is temporarily unavailable.",
      )
      .unwrap()
      .with_phase("publication");
      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Running,
          WorkspaceContentOperationStatus::Running,
          Some(latest.clone()),
          Some("retry-worker"),
        )
        .await
        .expect("replace prior retry with latest actual cause");
      assert_eq!(repository.get(record.id).await.unwrap().unwrap().error, Some(latest));

      let source_blob = resource(source_workspace_id, WorkspaceContentResourceKind::Blob, "source-blob");
      let target_blob = resource(target_workspace_id, WorkspaceContentResourceKind::Blob, "target-blob");
      let doc_mapping =
        WorkspaceContentIdMapping::new(source_doc.clone(), target_doc.clone()).expect("same-kind document mapping");
      let blob_mapping =
        WorkspaceContentIdMapping::new(source_blob, target_blob.clone()).expect("same-kind blob mapping");
      let blob_staging = WorkspaceContentStagingEntry::new(
        record.id,
        1,
        target_blob,
        format!("workspace-content/{}/blob", record.id),
        "d".repeat(64),
        8192,
      )
      .expect("bounded blob staging entry");
      repository
        .store_manifest(
          record.id,
          &manifest_hash,
          &[doc_mapping, blob_mapping],
          &[staging.clone(), blob_staging.clone()],
        )
        .await
        .expect("running Copy may extend the complete operation-owned manifest");
      assert_eq!(
        repository.list_staging_entries(record.id).await.unwrap(),
        vec![staging, blob_staging],
        "running staging remains cumulative and sequence ordered"
      );

      let redirect = WorkspaceContentRedirect {
        operation_id: record.id,
        source: source_doc.clone(),
        target: target_doc.clone(),
      };
      assert!(
        is_invalid_input(
          repository
            .insert_redirect(WorkspaceContentRedirect {
              operation_id: record.id,
              source: target_doc.clone(),
              target: source_doc.clone(),
            })
            .await
        ),
        "redirect direction must match the operation boundary"
      );
      assert!(repository.insert_redirect(redirect.clone()).await.unwrap());
      assert!(!repository.insert_redirect(redirect.clone()).await.unwrap());
      let conflicting_redirect = WorkspaceContentRedirect {
        target: resource(
          target_workspace_id,
          WorkspaceContentResourceKind::Document,
          "other-target",
        ),
        ..redirect
      };
      assert!(
        is_invalid_input(repository.insert_redirect(conflicting_redirect).await),
        "one source identity must not redirect to two targets"
      );

      let ordinary_doc_id = Uuid::new_v4();
      let ordinary_database_id = Uuid::new_v4();
      sqlx::query(
        "INSERT INTO docs (id, workspace_id, external_id, created_by) VALUES ($1, $2, 'ordinary-source-doc', $3)",
      )
      .bind(ordinary_doc_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed ordinary document");
      sqlx::query(
        "INSERT INTO workspace_databases (id, workspace_id, title, created_by) VALUES ($1, $2, 'Ordinary database', $3)",
      )
      .bind(ordinary_database_id)
      .bind(source_workspace_id)
      .bind(actor_id)
      .execute(&pool)
      .await
      .expect("seed ordinary Database");
      sqlx::query("UPDATE docs SET title = 'unblocked' WHERE id = $1")
        .bind(ordinary_doc_id)
        .execute(&pool)
        .await
        .expect("normal document writes remain independent of XWS operations");
      sqlx::query("UPDATE workspace_databases SET title = 'Unblocked' WHERE id = $1")
        .bind(ordinary_database_id)
        .execute(&pool)
        .await
        .expect("normal Database writes remain independent of XWS operations");

      let recipient_snapshot = repository
        .recipient_snapshot(source_workspace_id, actor_id)
        .await
        .expect("snapshot recipient metadata");
      let recipient = recipient_intent(
        &record,
        &recipient_snapshot,
        recipient_id,
        1,
        vec![WorkspaceContentResourceKind::Document],
      );
      assert!(repository.enqueue_recipient(recipient.clone()).await.unwrap());
      assert!(!repository.enqueue_recipient(recipient.clone()).await.unwrap());
      assert!(
        is_invalid_input(
          repository
            .enqueue_recipient(WorkspaceContentRecipientIntent {
              resource_count: 2,
              ..recipient
            })
            .await
        ),
        "outbox replay must preserve the original recipient snapshot"
      );
      let claimed = repository.claim(10).await.expect("claim notification intent");
      assert_eq!(claimed.len(), 1);
      assert_eq!(claimed[0].source_workspace_id, source_workspace_id);
      assert_eq!(
        claimed[0].source_workspace_name,
        recipient_snapshot.source_workspace_name
      );
      assert_eq!(claimed[0].actor_id, actor_id);
      assert_eq!(
        repository.claim(10).await.unwrap().len(),
        0,
        "active leases prevent duplicate dispatch"
      );
      repository
        .mark_failed(claimed[0].id, "redis_fanout")
        .await
        .expect("release failed fanout for retry");
      let retried = repository.claim(10).await.expect("reclaim failed notification");
      assert_eq!(retried.len(), 1);
      assert_eq!(retried[0].id, claimed[0].id);
      repository
        .mark_dispatched(retried[0].id)
        .await
        .expect("complete notification dispatch");

      let compensation = WorkspaceContentCompensationIntent {
        operation_id: record.id,
        sequence: 0,
        kind: "delete_staged_document".to_string(),
        target: target_doc.clone(),
        target_kind_override: None,
      };
      assert!(repository.append_compensation(compensation.clone()).await.unwrap());
      assert!(!repository.append_compensation(compensation.clone()).await.unwrap());
      assert!(
        is_invalid_input(
          repository
            .append_compensation(WorkspaceContentCompensationIntent {
              target: resource(
                target_workspace_id,
                WorkspaceContentResourceKind::Document,
                "other-target"
              ),
              ..compensation
            })
            .await
        ),
        "compensation sequence must not be rebound to another target"
      );

      repository
        .transition(
          record.id,
          WorkspaceContentOperationStatus::Running,
          WorkspaceContentOperationStatus::Succeeded,
          None,
          None,
        )
        .await
        .expect("finish first operation before recovery contract");
      assert!(
        repository.get(record.id).await.unwrap().unwrap().error.is_none(),
        "success clears both obsolete cause and phase"
      );
      let queued = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"e".repeat(64),
      );
      repository
        .create_or_get(queued.clone())
        .await
        .expect("create recovery operation");
      repository
        .transition(
          queued.id,
          WorkspaceContentOperationStatus::Draft,
          WorkspaceContentOperationStatus::Previewed,
          None,
          None,
        )
        .await
        .expect("preview recovery operation");
      repository
        .transition(
          queued.id,
          WorkspaceContentOperationStatus::Previewed,
          WorkspaceContentOperationStatus::Queued,
          None,
          None,
        )
        .await
        .expect("queue recovery operation");

      let recovered_wakes = Arc::new(RecordingQueue {
        fail: false,
        wakes: Mutex::new(Vec::new()),
      });
      let fresh_coordinator =
        WorkspaceContentClusterCoordinator::new(repository.clone(), recovered_wakes.clone(), None, None);
      let reconciled_count = fresh_coordinator.reconcile(50).await.unwrap();
      let recovered_wakes = recovered_wakes.wakes.lock().expect("recording queue lock");
      assert_eq!(
        recovered_wakes.len(),
        reconciled_count,
        "every reconcilable SQL row must produce one queue wake-up"
      );
      assert_eq!(
        recovered_wakes
          .iter()
          .filter(|operation_id| **operation_id == queued.id)
          .count(),
        1,
        "a fresh service instance must reconstruct this operation's lost queue wake-up exactly once"
      );
      drop(recovered_wakes);

      let failing_queue = Arc::new(RecordingQueue {
        fail: true,
        wakes: Mutex::new(Vec::new()),
      });
      let fresh_coordinator = WorkspaceContentClusterCoordinator::new(repository.clone(), failing_queue, None, None);
      assert_eq!(fresh_coordinator.reconcile(50).await.unwrap_err().dependency(), "queue");
      assert_eq!(
        repository.get(queued.id).await.unwrap().unwrap().status,
        WorkspaceContentOperationStatus::Queued,
        "a failed wake-up must not mutate authoritative operation state"
      );

      assert!(
        repository.cancel_unpublished(record.id, actor_id).await.is_err(),
        "a terminal published operation must never be reopened as cancelled"
      );

      let cancellation = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"f".repeat(64),
      );
      repository
        .create_or_get(cancellation.clone())
        .await
        .expect("create cancellation recovery operation");
      assert!(
        repository
          .cancel_unpublished(cancellation.id, recipient_id)
          .await
          .is_err(),
        "another actor must not cancel the operation"
      );
      assert_eq!(
        repository
          .cancel_unpublished(cancellation.id, actor_id)
          .await
          .expect("cancel unpublished operation")
          .status,
        WorkspaceContentOperationStatus::Cancelled
      );
      let private_key = Uuid::new_v5(&cancellation.id, b"private-cancellation-blob").to_string();
      let committed_key = Uuid::new_v5(&cancellation.id, b"committed-cancellation-blob").to_string();
      for (sequence, key) in [(1_000_000, &private_key), (1_000_001, &committed_key)] {
        repository
          .append_compensation(WorkspaceContentCompensationIntent {
            operation_id: cancellation.id,
            sequence,
            kind: "delete_operation_blob".into(),
            target: resource(target_workspace_id, WorkspaceContentResourceKind::Blob, key),
            target_kind_override: None,
          })
          .await
          .expect("durable private materialization intent");
      }
      sqlx::query("INSERT INTO blobs(workspace_id,key,size,mime,status) VALUES ($1,$2,5,'text/plain','completed')")
        .bind(target_workspace_id)
        .bind(&committed_key)
        .execute(&pool)
        .await
        .expect("canonical catalog remains protected");
      let expected_cleanup = vec![resource(
        target_workspace_id,
        WorkspaceContentResourceKind::Blob,
        &private_key,
      )];
      assert_eq!(
        repository
          .cancelled_private_blob_targets(cancellation.id)
          .await
          .unwrap(),
        expected_cleanup,
        "only the cancelled operation's unpublished private address can be compensated"
      );
      assert_eq!(
        repository
          .mark_cancel_cleanup_required(cancellation.id)
          .await
          .expect("mark failed cancellation cleanup")
          .status,
        WorkspaceContentOperationStatus::CleanupRequired
      );
      assert_eq!(
        repository
          .cancelled_private_blob_targets(cancellation.id)
          .await
          .unwrap(),
        expected_cleanup,
        "cancellation cleanup retries retain the same receipt/catalog fencing"
      );
      assert!(
        repository.resume_cleanup_required(cancellation.id).await.is_err(),
        "cancellation cleanup must not resume semantic publication"
      );
      assert_eq!(
        repository
          .complete_cancel_cleanup(cancellation.id)
          .await
          .expect("complete cancellation cleanup")
          .status,
        WorkspaceContentOperationStatus::Cancelled
      );

      let mut retryable = operation(
        Uuid::new_v4(),
        Uuid::new_v4(),
        actor_id,
        source_workspace_id,
        target_workspace_id,
        &"0".repeat(64),
      );
      retryable.preview_revision = Some("retry-revision".to_string());
      repository
        .create_or_get(retryable.clone())
        .await
        .expect("create retry recovery operation");
      repository
        .transition(
          retryable.id,
          WorkspaceContentOperationStatus::Draft,
          WorkspaceContentOperationStatus::Failed,
          Some(
            RedactedWorkspaceContentError::new(
              WorkspaceContentErrorCode::WorkerExecutionFailed,
              "retryable worker failure",
            )
            .expect("valid redacted retry fixture")
            .with_phase("publication"),
          ),
          Some("failed-worker"),
        )
        .await
        .expect("fail retry recovery operation");
      assert!(
        repository
          .retry_failed(retryable.id, recipient_id, "retry-revision")
          .await
          .is_err(),
        "another actor must not retry the operation"
      );
      assert!(
        repository
          .retry_failed(retryable.id, actor_id, "stale-revision")
          .await
          .is_err(),
        "retry must remain bound to the current preflight revision"
      );
      assert_eq!(
        repository
          .retry_failed(retryable.id, actor_id, "retry-revision")
          .await
          .expect("queue authorized retry")
          .status,
        WorkspaceContentOperationStatus::Queued
      );
      assert!(
        repository.get(retryable.id).await.unwrap().unwrap().error.is_none(),
        "authorized retry clears the failed attempt before a new actual failure"
      );

      sqlx::query("DELETE FROM workspace_content_operations WHERE id = ANY($1)")
        .bind([record.id, queued.id, cancellation.id, retryable.id])
        .execute(&pool)
        .await
        .expect("delete XWS operations");
      helpers::cleanup_workspaces(&pool, &[source_workspace_id, target_workspace_id]).await;
      helpers::cleanup_users(&pool, &[actor_id, recipient_id, inactive_id]).await;
    },
  );
}

#[test]
fn task_source_discovery_binds_internal_identity_without_editor_key_retargeting() {
  helpers::block_on_large_stack("task-source-discovery-identity", || async {
    use futures_util::FutureExt;
    use myoxus_domain::database::{DatabaseEditingRepository, DatabaseProjectionRepository};
    async fn graph_source_projection(app: &axum::Router, session: Uuid, workspace: Uuid) -> serde_json::Value {
      let response=helpers::gql(app,session,serde_json::json!({
        "query":"query($w:String!){workspace(id:$w){documentGraph(input:{direction:Both,first:20}){databaseReferences{targetDocId rawTargetDocId referenceKind targetWorkspaceId}}}}",
        "variables":{"w":workspace},
      })).await;
      assert!(response.get("errors").is_none(), "{response}");
      response["data"]["workspace"]["documentGraph"]["databaseReferences"]
        .as_array()
        .expect("graph references")
        .iter()
        .find(|r| r["referenceKind"] == "TaskSource")
        .expect("capture source in actual GraphQL graph")
        .clone()
    }
    let (app, pool, auth) = helpers::setup_app().await;
    let (actor, session) = helpers::seed_user(&pool, &auth, "task-source-discovery-owner").await;
    let source_workspace = helpers::create_workspace(&pool, actor).await;
    let target_workspace = helpers::create_workspace(&pool, actor).await;
    let outcome=std::panic::AssertUnwindSafe(async {
      seed_organizer_root(&pool,source_workspace,actor).await;
      seed_organizer_root(&pool,target_workspace,actor).await;
      let source=Uuid::new_v4();let database=Uuid::new_v4();let row=Uuid::new_v4();
      let source_key="capture-meeting-note";
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by,updated_by) VALUES($1,$2,$3,'Original source',$4,$4)")
        .bind(source).bind(source_workspace).bind(source_key).bind(actor).execute(&pool).await.unwrap();
      // A local editor key spelling the retained internal UUID is another Doc.
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by,updated_by) VALUES($1,$2,$3,'UUID-key impostor',$4,$4)")
        .bind(Uuid::new_v4()).bind(source_workspace).bind(source.to_string()).bind(actor).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO workspace_databases(id,workspace_id,title,created_by,updated_by) VALUES($1,$2,'Capture Project',$3,$3)")
        .bind(database).bind(source_workspace).bind(actor).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO workspace_database_rows(id,database_id,row_kind,title,position,created_by,updated_by) VALUES($1,$2,'task','Captured action',0,$3,$3)")
        .bind(row).bind(database).bind(actor).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO database_row_source_links(row_id,source_workspace_id,source_document_id,source_external_id) VALUES($1,$2,$3,$4)")
        .bind(row).bind(source_workspace).bind(source).bind(source_key).execute(&pool).await.unwrap();
      let database_repo=PgDatabaseRepository::new(pool.clone(), crate::helpers::database_starter_catalog());
      database_repo.refresh_document_references_for_row(row).await.unwrap();
      let graph_source=PgWorkspaceContentGraphSource::new(pool.clone(),DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))));
      let request=WorkspaceContentOperationRequest {
        kind:WorkspaceContentOperationKind::Copy,source_workspace_id:source_workspace,target_workspace_id:target_workspace,
        selection:WorkspaceContentOperationSelection::Resources {resources:vec![resource(source_workspace,WorkspaceContentResourceKind::Database,database.to_string())]},
        copy_document_acl:false,extract_workspace_name:None, git_sync_choice: None,link_entry_id:None,link_parent_id:None,link_index:None,
      };
      let prepared=graph_source.prepare(Uuid::nil(), Uuid::nil(), &request,vec![]).await.unwrap();
      let reference=prepared.input.references.iter().find(|r|r.relation=="database_document_references").expect("native capture source discovery");
      assert_eq!(reference.target.resource_id(),source_key);
      assert_eq!(reference.target.workspace_id(),source_workspace);
      assert!(reference.target_exists,"non-UUID editor key resolves through its immutable Doc UUID");
      WorkspaceContentGraphBuilder.build(prepared.input).expect("native source reference remains a classified graph edge");
      // Move only the Task's Database: retained origin identity must stay
      // unavailable in the new containing scope, even for this owner of both.
      sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1").bind(database).bind(target_workspace).execute(&pool).await.unwrap();
      let stationary_database=Uuid::new_v4();
      sqlx::query("INSERT INTO workspace_databases(id,workspace_id,title,created_by,updated_by) VALUES($1,$2,'Stationary discovery root',$3,$3)")
        .bind(stationary_database).bind(source_workspace).bind(actor).execute(&pool).await.unwrap();
      let old_scope_request=WorkspaceContentOperationRequest {
        selection:WorkspaceContentOperationSelection::Resources {resources:vec![resource(source_workspace,WorkspaceContentResourceKind::Database,stationary_database.to_string())]},
        ..request.clone()
      };
      let stale_old_scope=graph_source.prepare(Uuid::nil(), Uuid::nil(), &old_scope_request,vec![]).await.unwrap();
      assert!(!stale_old_scope.input.references.iter().any(|r|r.relation=="database_document_references"&&r.source.resource_id()==database.to_string()),
        "old-scope discovery must reject stale TaskSource ownership before index refresh");
      database_repo.refresh_document_references_for_row(row).await.unwrap();
      let moved_database_request=WorkspaceContentOperationRequest {
        source_workspace_id:target_workspace,target_workspace_id:source_workspace,
        selection:WorkspaceContentOperationSelection::Resources {resources:vec![resource(target_workspace,WorkspaceContentResourceKind::Database,database.to_string())]},
        ..request.clone()
      };
      let moved_database=graph_source.prepare(Uuid::nil(), Uuid::nil(), &moved_database_request,vec![]).await.unwrap();
      let moved_database_ref=moved_database.input.references.iter().find(|r|r.relation=="database_document_references").expect("retained moved Task source association");
      assert!(!moved_database_ref.target_exists,"Task move cannot admit its foreign origin into the new containing workspace");
      assert_eq!(moved_database_ref.target.workspace_id(),source_workspace);
      assert_eq!(moved_database_ref.target.resource_id(),source.to_string());
      let moved_database_graph=WorkspaceContentGraphBuilder.build(moved_database.input).unwrap();
      assert!(moved_database_graph.references.iter().any(|r|r.relation=="database_document_references" && r.placement==myoxus_application::workspace_content_operation::preflight::WorkspaceContentReferencePlacement::Broken));
      sqlx::query("UPDATE workspace_databases SET workspace_id=$2 WHERE id=$1").bind(database).bind(source_workspace).execute(&pool).await.unwrap();
      database_repo.refresh_document_references_for_row(row).await.unwrap();
      let api_source=graph_source_projection(&app,session,source_workspace).await;
      assert_eq!(api_source["targetDocId"],source_key);
      // Keep the derived UUID stale while changing only the current route key.
      sqlx::query("UPDATE docs SET external_id='renamed-origin-key' WHERE id=$1").bind(source).execute(&pool).await.unwrap();
      let renamed=graph_source_projection(&app,session,source_workspace).await;
      assert!(renamed["targetDocId"].is_null(),"captured origin must retain the preview's immutable scoped identity");
      sqlx::query("UPDATE docs SET external_id=$2 WHERE id=$1").bind(source).bind(source_key).execute(&pool).await.unwrap();
      sqlx::query("UPDATE docs SET blocked=true WHERE id=$1").bind(source).execute(&pool).await.unwrap();
      let blocked=graph_source.prepare(Uuid::nil(), Uuid::nil(), &request,vec![]).await.unwrap();
      let blocked=blocked.input.references.iter().find(|r|r.relation=="database_document_references").unwrap();
      assert!(!blocked.target_exists,"blocked origin is neutral even while its derived UUID is retained");
      assert_eq!(blocked.target.resource_id(),source.to_string());
      sqlx::query("UPDATE docs SET blocked=false,workspace_id=$2 WHERE id=$1").bind(source).bind(target_workspace).execute(&pool).await.unwrap();
      // A committed native transfer is deliberately insufficient for TaskSource:
      // normal document links may follow it, while capture retains its origin.
      let hash="a".repeat(64);let operation_id=Uuid::new_v4();
      let mut moved_operation=operation(operation_id,Uuid::new_v4(),actor,source_workspace,target_workspace,&hash);
      moved_operation.kind=WorkspaceContentOperationKind::Move;
      PgWorkspaceContentOperationRepository::new(pool.clone(), crate::helpers::database_starter_catalog()).create_or_get(moved_operation).await.unwrap();
      sqlx::query("INSERT INTO workspace_content_move_revision_manifests(operation_id,manifest,manifest_hash) VALUES($1,$2,$3)")
        .bind(operation_id).bind(serde_json::json!({"documents":[{"doc_id":source}]})).bind(&hash).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO workspace_content_publications(kind, operation_id,source_workspace_id,target_workspace_id,manifest_hash,resource_count,diagnostic_instance_id) VALUES ('move', $1,$2,$3,$4,1,'capture-source-test')")
        .bind(operation_id).bind(source_workspace).bind(target_workspace).bind(&hash).execute(&pool).await.unwrap();
      assert!(DocService::new(Arc::new(SqlxDocStore::new(pool.clone()))).has_committed_transfer_from(source,source_workspace).await.unwrap());
      let moved_api=graph_source_projection(&app,session,source_workspace).await;
      assert!(moved_api["targetDocId"].is_null(),"TaskSource never follows a committed transfer, even for an actor owning both workspaces");
      assert_eq!(moved_api["targetWorkspaceId"],source_workspace.to_string());
      database_repo.refresh_document_references_for_row(row).await.unwrap();
      let moved=graph_source.prepare(Uuid::nil(), Uuid::nil(), &request,vec![]).await.unwrap();
      let moved_ref=moved.input.references.iter().find(|r|r.relation=="database_document_references").unwrap();
      assert!(!moved_ref.target_exists,"foreign moved identity cannot resolve through a same-named local key");
      assert_eq!(moved_ref.target.resource_id(),source.to_string());
      let moved_graph=WorkspaceContentGraphBuilder.build(moved.input).unwrap();
      assert!(moved_graph.references.iter().any(|r|r.relation=="database_document_references" && r.placement==myoxus_application::workspace_content_operation::preflight::WorkspaceContentReferencePlacement::Broken));
      sqlx::query("DELETE FROM docs WHERE id=$1").bind(source).execute(&pool).await.unwrap();
      sqlx::query("INSERT INTO docs(id,workspace_id,external_id,title,created_by,updated_by) VALUES($1,$2,$3,'Reused editor key',$4,$4)")
        .bind(Uuid::new_v4()).bind(source_workspace).bind(source_key).bind(actor).execute(&pool).await.unwrap();
      database_repo.refresh_document_references_for_row(row).await.unwrap();
      let reused=graph_source.prepare(Uuid::nil(), Uuid::nil(), &request,vec![]).await.unwrap();
      let reused=reused.input.references.iter().find(|r|r.relation=="database_document_references").unwrap();
      assert!(!reused.target_exists);assert_eq!(reused.target.resource_id(),source.to_string());
    }).catch_unwind().await;
    sqlx::query("DELETE FROM workspace_content_operations WHERE source_workspace_id=$1")
      .bind(source_workspace)
      .execute(&pool)
      .await
      .expect("remove fixture-owned transfer evidence");
    helpers::cleanup_workspaces(&pool, &[source_workspace, target_workspace]).await;
    helpers::cleanup_users(&pool, &[actor]).await;
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  });
}
