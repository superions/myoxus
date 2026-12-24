// SPDX-License-Identifier: AGPL-3.0-or-later

use std::io::{Cursor, Write};
use std::path::{Path, PathBuf};
use std::sync::{
  Arc, Mutex,
  atomic::{AtomicBool, Ordering},
};

use async_trait::async_trait;
use bytes::Bytes;
use futures_util::FutureExt;
use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::database::{DatabaseLimits, DatabaseServices};
use myoxus_application::doc::{DocService, DocSpaceKind};
use myoxus_application::organizer::{OrganizerService, OrganizerSnapshotNode};
use myoxus_application::permission::PermissionService;
use myoxus_application::ports::BlobStoragePort;
use myoxus_application::ports::blob_service::BlobService;
use myoxus_application::worker::WorkQueuePort;
use myoxus_application::workspace::tasks::WorkspaceTasksInitializer;
use myoxus_application::workspace::{WorkspaceName, WorkspaceStore};
use myoxus_application::workspace_export::WorkspaceExportProvenancePort;
use myoxus_application::workspace_import::{
  WorkspaceImportPolicy, WorkspaceImportPolicyProvider, WorkspaceImportRepository, WorkspaceImportService,
  WorkspaceImportWorkerEnvelope,
};
use myoxus_domain::database::{DatabaseEditPrecondition, DatabaseEditingRepository, DatabaseRowKind};
use myoxus_domain::ids::{UserId, WorkspaceImportId};
use myoxus_domain::workspace_import::{
  WorkspaceImportCompensationKind, WorkspaceImportOperation, WorkspaceImportProgressStage, WorkspaceImportStatus,
};
use myoxus_domain::workspace_tags::WorkspaceTagRepository;
use myoxus_infrastructure::auth::SqlxAuthStore;
use myoxus_infrastructure::blob::SqlxBlobStore;
use myoxus_infrastructure::doc::SqlxDocStore;
use myoxus_infrastructure::storage::StorageAdapter;
use myoxus_infrastructure::workspace::SqlxWorkspaceStore;
use myoxus_infrastructure::workspace_database::PgDatabaseRepository;
use myoxus_infrastructure::workspace_import::PgWorkspaceImportRepository;
use myoxus_infrastructure::workspace_tags::PgWorkspaceTagRepository;
use myoxus_workspace_import::WorkspaceImportLimits;
use myoxus_workspace_import::{DecodedDocumentContent, WorkspaceDecoder};
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use sqlx::postgres::PgPoolOptions;
use uuid::Uuid;
use yrs::updates::decoder::Decode;
use yrs::{Array, Doc, Map, ReadTxn, Text, Transact, Update};
use zip::write::SimpleFileOptions;

#[derive(Default)]
struct ImportedEditorProjection {
  pages: usize,
  surfaces: usize,
  paragraphs: usize,
  linked_documents: usize,
  database_references: usize,
  images: usize,
  image_sources: Vec<String>,
  attachments: usize,
  mermaid: usize,
  annotations: Vec<String>,
  callouts: Vec<(String, String, String, bool, bool)>,
  footnotes: Vec<(String, String, Vec<String>)>,
  local_markers: Vec<(String, String)>,
}

fn inspect_imported_editor_projection(update: &[u8]) -> ImportedEditorProjection {
  let doc = Doc::new();
  let blocks = doc.get_or_insert_map("blocks");
  {
    let mut txn = doc.transact_mut();
    txn
      .apply_update(Update::decode_v1(update).expect("decode imported Yjs state"))
      .expect("apply imported Yjs state");
  }
  let txn = doc.transact();
  let mut projection = ImportedEditorProjection::default();
  for (block_id, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      panic!("imported block {block_id:?} must be a Y.Map");
    };
    assert_eq!(
      block.get(&txn, "sys:id").map(|value| value.to_string(&txn)).as_deref(),
      Some(block_id),
      "imported block {block_id:?} must retain its canonical editor id"
    );
    assert!(
      matches!(block.get(&txn, "sys:children"), Some(yrs::Out::YArray(_))),
      "imported block {block_id:?} must expose collaborative children"
    );
    let raw_flavour = match block.get(&txn, "sys:flavour") {
      Some(yrs::Out::Any(yrs::Any::String(flavour))) => flavour.to_string(),
      other => panic!("imported block {block_id:?} has no string flavour: {other:?}"),
    };
    match yjs::resolve_flavour(&raw_flavour) {
      "myoxus:footnote-definition" => {
        let Some(yrs::Out::Any(yrs::Any::String(label))) = block.get(&txn, "prop:label") else {
          panic!("native definition label");
        };
        let Some(yrs::Out::YArray(children)) = block.get(&txn, "sys:children") else {
          panic!("normal definition children");
        };
        let flavours = children
          .iter(&txn)
          .map(|child| {
            let Some(yrs::Out::YMap(child)) = blocks.get(&txn, child.to_string(&txn).as_str()) else {
              panic!("complete definition child");
            };
            child.get(&txn, "sys:flavour").expect("child flavour").to_string(&txn)
          })
          .collect();
        projection
          .footnotes
          .push((block_id.to_string(), label.to_string(), flavours));
      }
      "myoxus:callout" => {
        let Some(yrs::Out::Any(yrs::Any::String(kind))) = block.get(&txn, "prop:type") else {
          panic!("callout kind must be an authored semantic string");
        };
        let Some(yrs::Out::Any(yrs::Any::Bool(foldable))) = block.get(&txn, "prop:foldable") else {
          panic!("callout foldability must be persisted");
        };
        let Some(yrs::Out::Any(yrs::Any::Bool(default_open))) = block.get(&txn, "prop:defaultOpen") else {
          panic!("callout default-open state must be persisted");
        };
        let Some(yrs::Out::YText(title)) = block.get(&txn, "prop:title") else {
          panic!("callout title must be canonical Y.Text");
        };
        let Some(yrs::Out::YText(body)) = block.get(&txn, "prop:text") else {
          panic!("callout body must be canonical Y.Text");
        };
        projection.callouts.push((
          kind.to_string(),
          yrs::GetString::get_string(&title, &txn),
          yrs::GetString::get_string(&body, &txn),
          foldable,
          default_open,
        ));
      }
      "myoxus:annotation" => {
        let Some(yrs::Out::YText(text)) = block.get(&txn, "prop:text") else {
          panic!("annotation body must be collaborative Y.Text");
        };
        projection.annotations.push(yrs::GetString::get_string(&text, &txn));
      }
      "myoxus:page" => {
        projection.pages += 1;
        assert!(
          matches!(block.get(&txn, "prop:title"), Some(yrs::Out::YText(_))),
          "imported page {block_id:?} title must be a collaborative Y.Text"
        );
      }
      "myoxus:surface" => {
        projection.surfaces += 1;
      }
      "myoxus:paragraph" => {
        projection.paragraphs += 1;
        assert!(
          matches!(block.get(&txn, "prop:text"), Some(yrs::Out::YText(_))),
          "imported paragraph {block_id:?} text must be a collaborative Y.Text"
        );
      }
      "myoxus:embed-linked-doc" => {
        projection.linked_documents += 1;
        assert!(
          matches!(block.get(&txn, "prop:pageId"), Some(yrs::Out::Any(yrs::Any::String(_)))),
          "imported linked document {block_id:?} must retain a rewritten target"
        );
      }
      "myoxus:database" => {
        projection.database_references += 1;
        assert!(
          matches!(
            block.get(&txn, "prop:serverDatabaseId"),
            Some(yrs::Out::Any(yrs::Any::String(_)))
          ),
          "imported Database block {block_id:?} must be reference-only"
        );
        for removed in [
          "prop:databaseId",
          "prop:title",
          "prop:columns",
          "prop:views",
          "prop:cells",
        ] {
          assert!(
            block.get(&txn, removed).is_none(),
            "imported Database block {block_id:?} retained {removed}"
          );
        }
      }
      "myoxus:image" => {
        projection.images += 1;
        let source = match block.get(&txn, "prop:sourceId") {
          Some(yrs::Out::Any(yrs::Any::String(source))) => source.to_string(),
          other => panic!("imported image {block_id:?} has no string sourceId: {other:?}"),
        };
        projection.image_sources.push(source);
      }
      "myoxus:attachment" => projection.attachments += 1,
      "myoxus:mermaid" => projection.mermaid += 1,
      _ => {}
    }
    for (_, value) in block.iter(&txn) {
      if let yrs::Out::YText(text) = value {
        for part in text.diff(&txn, yrs::types::text::YChange::identity) {
          if let Some(yrs::Any::Map(footnote)) = part.attributes.as_deref().and_then(|attrs| attrs.get("footnote"))
            && let (Some(yrs::Any::String(label)), Some(yrs::Any::String(id))) =
              (footnote.get("label"), footnote.get("definitionId"))
          {
            projection.local_markers.push((label.to_string(), id.to_string()));
          }
        }
      }
    }
  }
  projection
}

fn organizer_nodes<'a>(nodes: &'a [OrganizerSnapshotNode], flattened: &mut Vec<&'a OrganizerSnapshotNode>) {
  for node in nodes {
    flattened.push(node);
    organizer_nodes(&node.children, flattened);
  }
}

#[derive(Default)]
struct RecordingQueue {
  jobs: Mutex<Vec<serde_json::Value>>,
  fail_next: AtomicBool,
}

#[async_trait]
impl WorkQueuePort for RecordingQueue {
  async fn add_job(
    &self,
    _queue: &str,
    _job_name: &str,
    data: serde_json::Value,
    _max_attempts: Option<u32>,
    _delay_ms: Option<i64>,
  ) -> AuthResult<String> {
    if self.fail_next.swap(false, Ordering::SeqCst) {
      return Err(AuthError::Storage("intentional queue failure".to_string()));
    }
    self.jobs.lock().expect("queue lock").push(data);
    Ok(Uuid::new_v4().to_string())
  }
}

struct StaticPolicy(WorkspaceImportPolicy);

#[async_trait]
impl WorkspaceImportPolicyProvider for StaticPolicy {
  async fn current_policy(&self) -> WorkspaceImportPolicy {
    self.0.clone()
  }
}

fn default_test_mime_policy() -> myoxus_application::mime_policy::MimePolicyConfig {
  myoxus_application::mime_policy::MimePolicyConfig {
    allowlist: Vec::new(),
    blocklist: Vec::new(),
    mode: myoxus_application::mime_policy::MimeValidationMode::Warn,
  }
}

struct TestImportService {
  service: Arc<WorkspaceImportService>,
  queue: Arc<RecordingQueue>,
  _storage_root: tempfile::TempDir,
}

fn fixture(name: &str) -> PathBuf {
  Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../workspace_import/tests/fixtures")
    .join(name)
}

async fn setup_pool() -> PgPool {
  let database_url = std::env::var("TEST_DATABASE_URL")
    .or_else(|_| std::env::var("DATABASE_URL"))
    .expect("TEST_DATABASE_URL must target the isolated test database");
  let pool = PgPoolOptions::new()
    .max_connections(5)
    .connect(&database_url)
    .await
    .expect("connect isolated workspace import database");
  myoxus_infrastructure::migrations::run(&pool)
    .await
    .expect("workspace import migrations");
  pool
}

async fn create_user(pool: &PgPool, suffix: &str) -> Uuid {
  let id = Uuid::new_v4();
  sqlx::query("INSERT INTO users (id, email, name, is_admin, email_verified_at) VALUES ($1, $2, $3, false, now())")
    .bind(id)
    .bind(format!("{suffix}_{id}@example.test"))
    .bind(suffix)
    .execute(pool)
    .await
    .expect("insert workspace import actor");
  id
}

async fn create_workspace(pool: &PgPool, owner_id: Uuid) -> Uuid {
  let workspace_id = Uuid::new_v4();
  sqlx::query("INSERT INTO workspaces (id, owner_user_id, name) VALUES ($1, $2, 'Workspace import test')")
    .bind(workspace_id)
    .bind(owner_id)
    .execute(pool)
    .await
    .expect("insert workspace");
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(workspace_id)
  .bind(owner_id)
  .execute(pool)
  .await
  .expect("insert workspace owner");
  workspace_id
}

#[test]
fn workspace_import_cannot_bypass_the_normal_document_update_service() {
  let workspace_apply = include_str!("../../application/src/workspace_import/mod.rs");
  let persisted_migration = include_str!("../../application/src/database/import_export/legacy_migration.rs");

  for source in [workspace_apply, persisted_migration] {
    assert!(
      source.contains(".push_update_raw("),
      "Database migration must append through DocService"
    );
    assert!(
      !source.contains("doc_snapshots"),
      "Database migration must not write the snapshot table directly"
    );
    assert!(
      !source.contains("save_snapshot"),
      "Database migration must not invoke DocSnapshotStore"
    );
  }
}

fn build_service(pool: &PgPool) -> TestImportService {
  let storage_root = tempfile::tempdir().expect("workspace import storage root");
  let storage: Arc<dyn BlobStoragePort> = Arc::new(
    StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path")).expect("storage adapter"),
  );
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let documents = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let database_repository = Arc::new(PgDatabaseRepository::new(
    pool.clone(),
    std::sync::Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  ));
  let databases = Arc::new(DatabaseServices::new(
    database_repository,
    documents.clone(),
    Arc::new(PermissionService::new(auth_store)),
    DatabaseLimits::default(),
    Arc::new(SqlxWorkspaceStore::new(
      pool.clone(),
      std::sync::Arc::new(
        myoxus_infrastructure::database_templates::load_database_template_catalog(
          &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
        )
        .expect("database catalog fixture"),
      ),
    )),
    Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("shipped Database catalog"),
    ),
    myoxus_application::database::DatabaseServiceDependencies::disabled(),
  ));
  let blobs = Arc::new(BlobService::new(
    Arc::new(SqlxBlobStore::new(pool.clone())),
    storage.clone(),
    "http://localhost:3001".to_string(),
  ));
  let queue = Arc::new(RecordingQueue::default());
  let repository: Arc<dyn WorkspaceImportRepository> = Arc::new(PgWorkspaceImportRepository::new(pool.clone()));
  let service = Arc::new(WorkspaceImportService::new(
    repository,
    storage,
    blobs,
    Arc::new(SqlxWorkspaceStore::new(
      pool.clone(),
      std::sync::Arc::new(
        myoxus_infrastructure::database_templates::load_database_template_catalog(
          &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
        )
        .expect("database catalog fixture"),
      ),
    )),
    documents,
    databases.import_export.clone(),
    queue.clone(),
    Arc::new(StaticPolicy(WorkspaceImportPolicy {
      limits: WorkspaceImportLimits::default(),
      staging_retention_hours: 24,
      job_timeout_seconds: 120,
      mime_policy: default_test_mime_policy(),
    })),
  ));
  TestImportService {
    service,
    queue,
    _storage_root: storage_root,
  }
}

async fn stage_fixture(service: &WorkspaceImportService, actor: UserId, name: &str) -> WorkspaceImportId {
  let source = std::fs::read(fixture(name)).expect("fixture bytes");
  stage_bytes(service, actor, source, None).await
}

async fn stage_bytes(
  service: &WorkspaceImportService,
  actor: UserId,
  source: Vec<u8>,
  selected_format: Option<myoxus_workspace_import::WorkspaceImportFormat>,
) -> WorkspaceImportId {
  let upload = service
    .create_upload_as(actor, selected_format)
    .await
    .expect("create upload");
  let hash = hex::encode(Sha256::digest(&source));
  service
    .upload_part(actor, upload.import_id, 1, &hash, Bytes::from(source.clone()))
    .await
    .expect("stage part");
  service
    .complete_upload(actor, upload.import_id, source.len() as i64, &hash)
    .await
    .expect("complete upload");
  upload.import_id
}

fn obsidian_vault_zip() -> Vec<u8> {
  let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
  let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Stored);
  writer.add_directory("Empty folder/", options).expect("empty folder");
  writer.add_directory("People/", options).expect("people folder");
  writer.add_directory("Projects/", options).expect("projects folder");
  writer.add_directory("media/", options).expect("media folder");
  writer.add_directory("copies/", options).expect("copies folder");
  writer
    .start_file("People/Shared.md", options)
    .expect("first vault note");
  writer
    .write_all(b"# Person\n\nTarget note.\n")
    .expect("first note bytes");
  writer
    .start_file("Projects/Shared.md", options)
    .expect("second vault note");
  writer
    .write_all(
      br#"---
title: Project overview
aliases: [Overview]
tags: [project, active]
custom:
  nested: true
---
# Project

[[/People/Shared|Person]]

![[/People/Shared|Live person]]

==highlight==

```mermaid
flowchart LR
  A --> B
```

![[../media/pixel.svg]]

![Relative image](../media/pixel.svg)

![[../media/brief.pdf]]

Missing: ![[missing.png|200]]

%%private recovery note%%

Before %%literal [[Missing]] ![image](missing.png)
second line%% after.

> [!note] Current approval
> **Review** before release.
>
> [[/People/Shared|Open person]]

> [!warning]- Release gate
> Approve deployment.
>
> > [!TIP]+ Recovery
> > Keep rollback ready.
> >
> > ```text
> > %%literal comment%% and [!danger]- remain code
> > ```
>
> Closing instruction.

> [!Research_Review]-
> Unknown identifier remains authored.
"#,
    )
    .expect("second note bytes");
  writer
    .write_all(
      include_str!("../../../../build/fixtures/markdown/obsidian-vault/Structured footnotes.md")
        .replace("(media/pixel.svg)", "(../media/pixel.svg)")
        .replace("https://example.org/reference", "../People/Shared.md#Person")
        .as_bytes(),
    )
    .expect("complete parent-local footnote source");
  let svg = br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1"/></svg>"#;
  writer.start_file("media/pixel.svg", options).expect("primary asset");
  writer.write_all(svg).expect("primary asset bytes");
  writer.start_file("copies/pixel.svg", options).expect("duplicate asset");
  writer.write_all(svg).expect("duplicate asset bytes");
  writer.start_file("media/brief.pdf", options).expect("PDF attachment");
  writer.write_all(b"%PDF-1.4\n%%EOF\n").expect("PDF attachment bytes");
  writer
    .start_file(".obsidian/app.json", options)
    .expect("excluded config");
  writer.write_all(b"{}").expect("config bytes");
  writer.finish().expect("finish vault ZIP").into_inner()
}

async fn run_preview(service: &WorkspaceImportService, actor: UserId, import_id: WorkspaceImportId) {
  service.queue_preview(actor, import_id).await.expect("queue preview");
  let result = service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Preview,
    })
    .await
    .expect("run preview");
  assert_eq!(result.status, WorkspaceImportStatus::Previewed);
}

#[tokio::test]
async fn obsidian_vault_materializes_native_documents_metadata_and_organizer_once() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "workspace_import_obsidian_preview").await;
  let harness = build_service(&pool);
  let colliding_workspace = SqlxWorkspaceStore::new(
    pool.clone(),
    std::sync::Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  )
  .create_workspace(actor, WorkspaceName::parse("Obsidian vault").unwrap())
  .await
  .expect("create existing same-name vault workspace");
  let import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    obsidian_vault_zip(),
    Some(myoxus_workspace_import::WorkspaceImportFormat::ObsidianZip),
  )
  .await;

  run_preview(harness.service.as_ref(), actor, import_id).await;
  let previewed = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status");
  assert_eq!(previewed.selected_format, "obsidian_zip");
  let preview = previewed.preview.expect("durable preview");
  assert_eq!(preview["detectedFormat"], "obsidian_zip");
  assert_eq!(preview["sourceRoot"], "archive_root");
  assert_eq!(preview["counts"]["documents"], 2);
  assert_eq!(preview["counts"]["assets"], 3);
  assert_eq!(preview["omittedCounts"]["excludedEntries"], 1);
  assert_eq!(preview["applyAllowed"], true);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE owner_user_id = $1")
      .bind(actor)
      .fetch_one(&pool)
      .await
      .expect("workspace count after preview"),
    1
  );

  let target_workspace_id =
    Uuid::parse_str(preview["targetPlan"]["workspaceId"].as_str().expect("workspace id")).expect("workspace UUID");
  let vault = &preview["targetPlan"]["vault"];
  let project = vault["documents"]
    .as_array()
    .expect("vault documents")
    .iter()
    .find(|document| document["sourcePath"] == "Projects/Shared.md")
    .expect("project plan");
  let project_id = Uuid::parse_str(project["targetDocumentId"].as_str().expect("project id")).expect("project UUID");
  assert!(
    vault["classifications"]
      .as_array()
      .expect("vault classifications")
      .iter()
      .any(|classification| classification["code"] == "VAULT_ANNOTATION_NATIVE")
  );
  assert!(
    vault["classifications"]
      .as_array()
      .expect("vault classifications")
      .iter()
      .any(
        |classification| classification["code"] == "VAULT_EMBED_NATIVE" && classification["preservation"] == "native"
      )
  );
  let current_fingerprint = harness
    .service
    .status(actor, import_id)
    .await
    .expect("preview status")
    .config_fingerprint;
  sqlx::query("UPDATE workspace_imports SET config_fingerprint = 'old-source-only-conversion' WHERE id = $1")
    .bind(import_id)
    .execute(&pool)
    .await
    .expect("stage prior conversion fingerprint");
  assert!(
    matches!(harness.service.queue_apply(actor, import_id).await, Err(AuthError::InvalidInput(message)) if message.contains("configuration changed"))
  );
  assert!(
    matches!(harness.service.queue_preview(actor, import_id).await, Err(AuthError::InvalidInput(message)) if message.contains("configuration changed"))
  );
  assert_eq!(
    harness
      .service
      .status(actor, import_id)
      .await
      .expect("old preview remains readable")
      .status,
    WorkspaceImportStatus::Previewed
  );
  sqlx::query("UPDATE workspace_imports SET config_fingerprint = $1 WHERE id = $2")
    .bind(current_fingerprint)
    .bind(import_id)
    .execute(&pool)
    .await
    .expect("restore current confirmation policy");
  let source_asset_targets = vault["assets"].as_array().expect("vault assets").iter();
  let primary_image_target = source_asset_targets
    .clone()
    .find(|asset| asset["sourcePath"] == "media/pixel.svg")
    .and_then(|asset| asset["targetAssetId"].as_str())
    .expect("primary image target");
  let duplicate_image_target = source_asset_targets
    .clone()
    .find(|asset| asset["sourcePath"] == "copies/pixel.svg")
    .and_then(|asset| asset["targetAssetId"].as_str())
    .expect("duplicate image target");
  assert_eq!(
    primary_image_target, duplicate_image_target,
    "duplicate bytes share one blob"
  );
  assert!(
    preview["diagnostics"]
      .as_array()
      .expect("diagnostics")
      .iter()
      .any(|diagnostic| diagnostic["message"]
        .as_str()
        .is_some_and(|message| message.contains("attachment embed"))),
    "the missing attachment must remain an explicit recovery diagnostic"
  );

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue Obsidian apply");
  let envelope = WorkspaceImportWorkerEnvelope {
    import_id,
    actor_id: actor,
    operation: WorkspaceImportOperation::Apply,
  };
  let applied = harness
    .service
    .run_worker_operation(envelope.clone())
    .await
    .expect("apply Obsidian vault");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded, "{applied:?}");
  assert_eq!(applied.target_workspace_id, Some(target_workspace_id));
  assert_one_workspace_tasks(&pool, target_workspace_id).await;
  let imported_workspace_and_root_name: (String, String) =
    sqlx::query_as("SELECT w.name, d.title FROM workspaces w JOIN docs d ON d.id = w.id WHERE w.id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("imported workspace and root name");
  assert_eq!(
    imported_workspace_and_root_name,
    ("Obsidian vault (2)".to_string(), "Obsidian vault (2)".to_string()),
    "a same-name vault import receives one consistent server-owned suffix"
  );

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let project_update = doc_service
    .load_full_doc(target_workspace_id, project_id)
    .await
    .expect("stored project document");
  let project_text = yjs::extract_text_from_yjs(&project_update).expect("extract stored project");
  assert_eq!(project_text.title.as_deref(), Some("Project overview"));
  assert!(project_text.markdown.contains("==highlight=="));
  assert!(project_text.markdown.contains("```mermaid"));
  let projection = inspect_imported_editor_projection(&project_update);
  assert_eq!(projection.annotations, ["private recovery note"]);
  let mut callouts = projection.callouts.clone();
  callouts.sort();
  assert_eq!(
    callouts,
    [
      (
        "Research_Review".into(),
        "".into(),
        "Unknown identifier remains authored.".into(),
        true,
        false
      ),
      (
        "TIP".into(),
        "Recovery".into(),
        "Keep rollback ready.".into(),
        true,
        true
      ),
      (
        "note".into(),
        "Current approval".into(),
        "Review before release.".into(),
        false,
        true
      ),
      (
        "warning".into(),
        "Release gate".into(),
        "Approve deployment.".into(),
        true,
        false
      ),
    ]
  );
  for source in [
    "> [!warning]- Release gate",
    "> > [!TIP]+ Recovery",
    "> [!Research_Review]-",
    "%%literal comment%% and [!danger]- remain code",
    "> Closing instruction.",
  ] {
    assert!(
      project_text.markdown.contains(source),
      "persisted vault lost callout source: {source}"
    );
  }
  assert!(
    vault["classifications"]
      .as_array()
      .expect("classifications")
      .iter()
      .any(|item| item["code"] == "VAULT_CALLOUT_NATIVE")
  );
  assert!(
    project_text
      .markdown
      .contains("Before %%literal [[Missing]] ![image](missing.png)\nsecond line%% after."),
    "inline bodies remain literal through vault preparation and the native writer"
  );
  assert_eq!(
    projection.images, 3,
    "wiki, relative Markdown and definition images are native"
  );
  let research = projection
    .footnotes
    .iter()
    .find(|definition| definition.1 == "Research")
    .expect("native Research body");
  assert_eq!(
    research.2,
    [
      "myoxus:paragraph",
      "myoxus:paragraph",
      "myoxus:paragraph",
      "myoxus:list",
      "myoxus:paragraph",
      "myoxus:code",
      "myoxus:image",
      "myoxus:table"
    ]
  );
  let numeric = projection
    .footnotes
    .iter()
    .find(|definition| definition.1 == "2")
    .expect("native numeric body");
  assert_eq!(numeric.2, ["myoxus:paragraph"]);
  assert_eq!(projection.footnotes.len(), 2);
  assert_eq!(
    projection
      .local_markers
      .iter()
      .filter(|(_, id)| id == &research.0)
      .count(),
    2
  );
  assert_eq!(
    projection
      .local_markers
      .iter()
      .filter(|(_, id)| id == &numeric.0)
      .count(),
    1
  );
  assert!(
    vault["classifications"]
      .as_array()
      .unwrap()
      .iter()
      .any(|finding| finding["code"] == "VAULT_FOOTNOTE_NATIVE")
  );
  assert_eq!(project_text.markdown.matches("[^Research]:").count(), 1);
  assert!(
    projection
      .image_sources
      .iter()
      .all(|source| source == primary_image_target),
    "every source-relative image must resolve to the deduplicated workspace blob"
  );
  assert_eq!(
    projection.attachments, 1,
    "supported file embed uses the attachment schema"
  );
  assert_eq!(projection.mermaid, 1, "Mermaid is stored as the native diagram model");
  let references = yjs::extract_document_references_from_yjs(&project_update).expect("stored project references");
  assert_eq!(
    references.occurrences.len(),
    4,
    "ordinary/callout/definition links and the live document embed are native"
  );
  assert!(
    references
      .occurrences
      .iter()
      .all(|reference| reference.raw_target_doc_id == references.occurrences[0].raw_target_doc_id)
  );
  assert_eq!(
    references
      .occurrences
      .iter()
      .filter(|reference| reference.link_kind == yjs::DocumentReferenceLinkKind::EmbedSyncedDoc)
      .count(),
    1
  );
  assert_eq!(
    references.occurrences[0].raw_target_doc_id, references.occurrences[1].raw_target_doc_id,
    "callout resolution reuses the same batch target"
  );

  let metadata: serde_json::Value = sqlx::query_scalar("SELECT meta FROM docs WHERE id = $1")
    .bind(project_id)
    .fetch_one(&pool)
    .await
    .expect("project metadata");
  assert_eq!(metadata["obsidian"]["sourcePath"], "Projects/Shared.md");
  assert_eq!(metadata["obsidian"]["aliases"][0], "Overview");
  assert_eq!(metadata["obsidian"]["properties"]["custom"]["nested"], true);
  assert!(metadata["obsidian"]["recoverySourceKey"].is_string());

  let labels: Vec<String> = sqlx::query_scalar("SELECT name FROM workspace_tags WHERE workspace_id = $1 ORDER BY name")
    .bind(target_workspace_id)
    .fetch_all(&pool)
    .await
    .expect("vault labels");
  assert_eq!(labels, ["active", "project"]);
  let assignments: i64 =
    sqlx::query_scalar("SELECT count(*) FROM workspace_tag_document_assignments WHERE workspace_id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("vault label assignments");
  assert_eq!(assignments, 2);

  let provenance = PgWorkspaceImportRepository::new(pool.clone())
    .latest_obsidian_provenance(target_workspace_id)
    .await
    .expect("load Obsidian export provenance");
  assert!(
    provenance.iter().any(|entry| {
      entry.kind == "document" && entry.source_path == "Projects/Shared.md" && entry.target_id == project_id.to_string()
    }),
    "the persisted UUID mapping must remain available to the exporter"
  );

  let organizer = OrganizerService::new(doc_service);
  let organizer_snapshot = organizer.snapshot(target_workspace_id).await.expect("vault organizer");
  let mut organizer_rows = Vec::new();
  organizer_nodes(&organizer_snapshot.roots, &mut organizer_rows);
  for folder in ["Empty folder", "People", "Projects", "media", "copies"] {
    assert!(
      organizer_rows
        .iter()
        .any(|node| node.row.row_type == "folder" && node.row.data == folder),
      "missing imported folder {folder}"
    );
  }
  assert_eq!(
    organizer_rows.iter().filter(|node| node.row.row_type == "doc").count(),
    2
  );
  assert_eq!(
    sqlx::query_scalar::<_, i64>(
      "SELECT count(*) FROM docs WHERE workspace_id = $1 AND id <> $1 AND external_id NOT LIKE 'db$%'",
    )
    .bind(target_workspace_id)
    .fetch_one(&pool)
    .await
    .expect("source parent row count"),
    2,
    "multiple footnotes add neither persisted documents nor root pages"
  );
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM docs WHERE workspace_id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("all document rows"),
    4,
    "only the existing workspace root and organizer database accompany the two source parents"
  );
  let storage = StorageAdapter::new_fs(harness._storage_root.path().to_str().unwrap()).unwrap();
  let bytes = storage
    .read_blob(&format!("{target_workspace_id}/{primary_image_target}"))
    .await
    .expect("actual definition image bytes");
  let expected_sanitized_svg = myoxus_application::svg_sanitizer::sanitize_svg(
    br#"<svg xmlns="http://www.w3.org/2000/svg" viewBox="0 0 1 1"><rect width="1" height="1"/></svg>"#,
  )
  .expect("sanitize expected pixel.svg")
  .bytes;
  assert_eq!(bytes.data.as_ref(), expected_sanitized_svg.as_slice());

  let blob_count: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs WHERE workspace_id = $1")
    .bind(target_workspace_id)
    .fetch_one(&pool)
    .await
    .expect("vault blob count");
  assert_eq!(
    blob_count, 3,
    "one deduplicated SVG, one PDF attachment and one recovery source"
  );

  let retry = harness
    .service
    .run_worker_operation(envelope)
    .await
    .expect("terminal Obsidian retry");
  assert_eq!(retry.status, WorkspaceImportStatus::Succeeded);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("workspace count after retry"),
    1
  );
  assert_one_workspace_tasks(&pool, target_workspace_id).await;
  cleanup_case(&pool, import_id, actor, &[target_workspace_id, colliding_workspace.id]).await;
}

async fn assert_one_workspace_tasks(pool: &PgPool, workspace_id: Uuid) {
  let count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM workspace_databases WHERE workspace_id = $1 AND system_role = 'workspace_tasks' AND deleted_at IS NULL"
  ).bind(workspace_id).fetch_one(pool).await.expect("published default inventory");
  assert_eq!(count, 1, "every published imported workspace has one canonical default");
}

async fn cleanup_case(pool: &PgPool, import_id: WorkspaceImportId, actor: UserId, workspace_ids: &[Uuid]) {
  // Outbox rows have no workspace FK and survive compensation/deletion. Include
  // this import's planned target even when compensation already removed it.
  sqlx::query(
    "DELETE FROM outbox_events WHERE event_type = 'workspace_doc_broadcast' AND (
       payload->>'workspaceId' IN (SELECT unnest($1::uuid[])::text)
       OR payload->>'actorUserId' = $2
       OR payload->>'workspaceId' = (
         SELECT preview->'targetPlan'->>'workspaceId' FROM workspace_imports WHERE id = $3
       ))",
  )
  .bind(workspace_ids)
  .bind(actor.to_string())
  .bind(import_id)
  .execute(pool)
  .await
  .expect("delete this import fixture's document broadcast outbox rows");
  for workspace_id in workspace_ids {
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(workspace_id)
      .execute(pool)
      .await
      .expect("delete imported workspace during test cleanup");
  }
  sqlx::query("DELETE FROM workspace_imports WHERE id = $1")
    .bind(import_id)
    .execute(pool)
    .await
    .expect("delete workspace import during test cleanup");
  sqlx::query("DELETE FROM users WHERE id = $1")
    .bind(actor)
    .execute(pool)
    .await
    .expect("delete workspace import actor during test cleanup");
}

#[tokio::test]
async fn both_supported_workspace_fixtures_apply_once_and_terminal_retry_is_idempotent() {
  let pool = setup_pool().await;
  for fixture_name in ["workspace-sqlite-v1-valid.myoxus", "workspace-snapshot-valid.zip"] {
    let actor = create_user(&pool, "workspace_import_success").await;
    let harness = build_service(&pool);
    let import_id = stage_fixture(harness.service.as_ref(), actor, fixture_name).await;
    let outcome = std::panic::AssertUnwindSafe(async {
      run_preview(harness.service.as_ref(), actor, import_id).await;
      harness
        .service
        .queue_apply(actor, import_id)
        .await
        .expect("queue apply");
      assert_eq!(harness.queue.jobs.lock().expect("queue lock").len(), 2);
      if fixture_name == "workspace-sqlite-v1-valid.myoxus" {
        let repository = PgWorkspaceImportRepository::new(pool.clone());
        let running = repository
          .claim_operation(import_id, WorkspaceImportOperation::Apply)
          .await
          .expect("claim interrupted apply");
        repository
          .update_progress(import_id, WorkspaceImportProgressStage::TargetCreation, 1, 2)
          .await
          .expect("persist interrupted progress");
        let target_workspace_id = running
          .preview
          .as_ref()
          .and_then(|preview| preview["targetPlan"]["workspaceId"].as_str())
          .map(|id| Uuid::parse_str(id).expect("planned workspace id must be a UUID"))
          .expect("planned workspace id must exist");
        repository
          .append_compensation(
            import_id,
            0,
            WorkspaceImportCompensationKind::Workspace,
            &target_workspace_id.to_string(),
          )
          .await
          .expect("persist interrupted compensation");
        sqlx::query(
          "INSERT INTO workspaces (
             id, owner_user_id, name, lifecycle_state,
             lifecycle_owner_kind, lifecycle_owner_id
           ) VALUES ($1, $2, 'Interrupted import', 'importing', 'import', $3)",
        )
        .bind(target_workspace_id)
        .bind(actor)
        .bind(import_id)
        .execute(&pool)
        .await
        .expect("partial hidden workspace");
      }
      let envelope = WorkspaceImportWorkerEnvelope {
        import_id,
        actor_id: actor,
        operation: WorkspaceImportOperation::Apply,
      };
      let result = harness
        .service
        .run_worker_operation(envelope.clone())
        .await
        .expect("run apply");
      assert_eq!(result.status, WorkspaceImportStatus::Succeeded);
      let workspace_id = result.target_workspace_id.expect("published target workspace");
      let catalog = Arc::new(myoxus_infrastructure::database_templates::load_database_template_catalog(
        &Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases")
      ).expect("immutable catalog fixture"));
      let repository = Arc::new(PgDatabaseRepository::new(pool.clone(), catalog.clone()));
      assert_one_workspace_tasks(&pool, workspace_id).await;
      let initializer = WorkspaceTasksInitializer::new(catalog, repository.clone(), std::sync::Arc::new(myoxus_application::database::DatabaseProjectionService::new(repository.clone(), repository.clone(), repository.clone(), repository.clone(), myoxus_application::database::DatabaseLimits::default())));
      let default = initializer.ensure(workspace_id, None).await.expect("verify imported default");
      let retained_task = repository.create_row(
        default.database.id, Uuid::new_v4(), DatabaseRowKind::Task,
        "Task created after workspace publication".into(), actor, Vec::new(),
        DatabaseEditPrecondition::new(None, true).in_workspace(workspace_id).in_database(default.database.id),
      ).await.expect("native Task after import");
      let retained_task = repository.get_row(retained_task.row.id).await
        .expect("read persisted Task before retry").expect("created Task is persisted");


      let labels: Vec<(String, String, Option<String>, bool)> = sqlx::query_as(
        "SELECT name, color_role, description, archived_at IS NOT NULL FROM workspace_tags WHERE workspace_id = $1 ORDER BY archived_at NULLS FIRST"
      ).bind(workspace_id).fetch_all(&pool).await.expect("canonical imported label catalog");
      assert_eq!(
        labels,
        vec![
          (
            "Priority".into(),
            "tag.blue".into(),
            Some("Active portable label".into()),
            false
          ),
          (
            "Priority".into(),
            "tag.grey".into(),
            Some("Archived portable label".into()),
            true
          ),
        ]
      );
      let assigned: Vec<(String, bool)> = sqlx::query_as(
        "SELECT tag.description, tag.archived_at IS NOT NULL FROM workspace_tag_document_assignments assignment JOIN workspace_tags tag ON tag.id = assignment.tag_id WHERE assignment.workspace_id = $1 ORDER BY assignment.position"
      ).bind(workspace_id).fetch_all(&pool).await.expect("ordered imported label references");
      assert_eq!(
        assigned,
        vec![
          ("Archived portable label".into(), true),
          ("Active portable label".into(), false)
        ]
      );
      // A live imported workspace has one label authority; portable Yjs fields
      // belong only to detached exports after the coordinated client cutover.
      let root = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())))
        .load_full_doc_with_meta(workspace_id, workspace_id)
        .await
        .expect("load imported live root");
      assert!(root.has_real_content);
      let metadata = yjs::extract_workspace_root_metadata(&root.payload)
        .expect("decode imported live root");
      assert_eq!(metadata.workspace_tags, serde_json::json!([]));
      assert!(!metadata.pages.is_empty());
      assert!(metadata.pages.iter().all(|page| !page.tags_present));

      let counts: (i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"
        SELECT
          (SELECT count(*) FROM docs WHERE workspace_id = $1),
          (SELECT count(*) FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL),
          (SELECT count(*) FROM workspace_database_fields WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL)),
          (SELECT count(*) FROM workspace_database_rows WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL)),
          (SELECT count(*) FROM workspace_database_views WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL))
        "#,
      )
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("imported product counts");
      assert_eq!(counts, (3, 2, 18, 3, 3));
      let workspace_state: String = sqlx::query_scalar("SELECT lifecycle_state FROM workspaces WHERE id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("workspace state");
      assert_eq!(workspace_state, "active");
      let update_count: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("normal imported document updates");
      assert_eq!(
        update_count, counts.0,
        "every imported document must use the normal update path"
      );
      let snapshot_count: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_snapshots WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_one(&pool)
        .await
        .expect("import snapshot bypass count");
      assert_eq!(
        snapshot_count, 0,
        "initial import must not bypass DocService via snapshots"
      );
      let imported_database_ids: Vec<Uuid> =
        sqlx::query_scalar("SELECT id FROM workspace_databases WHERE workspace_id = $1")
          .bind(workspace_id)
          .fetch_all(&pool)
          .await
          .expect("imported Database ids");
      let imported_updates: Vec<Vec<u8>> = sqlx::query_scalar("SELECT payload FROM doc_updates WHERE workspace_id = $1")
        .bind(workspace_id)
        .fetch_all(&pool)
        .await
        .expect("imported document states");
      let mut editor_projection = ImportedEditorProjection::default();
      for update in imported_updates {
        let inspected = inspect_imported_editor_projection(&update);
        editor_projection.pages += inspected.pages;
        editor_projection.surfaces += inspected.surfaces;
        editor_projection.paragraphs += inspected.paragraphs;
        editor_projection.linked_documents += inspected.linked_documents;
        editor_projection.database_references += inspected.database_references;
        for block in yjs::extract_legacy_database_blocks(&update).expect("read imported Database blocks") {
          assert!(
            block.is_reference_only(),
            "imported document retained editor-local Database data"
          );
          let database_id = Uuid::parse_str(block.server_database_id.as_deref().expect("server Database reference"))
            .expect("server Database UUID");
          assert!(
            imported_database_ids.contains(&database_id),
            "imported reference points outside the fresh workspace"
          );
        }
      }
      assert_eq!(editor_projection.pages, 2, "both imported documents need a root page");
      assert_eq!(
        editor_projection.surfaces, 2,
        "both imported documents must remain switchable to Edgeless"
      );
      assert_eq!(
        editor_projection.paragraphs, 2,
        "Database-owned row blocks must be removed while document paragraphs remain"
      );
      assert_eq!(
        editor_projection.linked_documents, 2,
        "both imported documents need a resolvable internal link"
      );
      assert_eq!(
        editor_projection.database_references, 3,
        "all repeated Database embeds must remain as references"
      );

      let before_retry = counts;
      let retry = harness
        .service
        .run_worker_operation(envelope)
        .await
        .expect("terminal worker retry");
      assert_eq!(retry.status, WorkspaceImportStatus::Succeeded);
      let after_retry: (i64, i64, i64, i64, i64) = sqlx::query_as(
        r#"
        SELECT
          (SELECT count(*) FROM docs WHERE workspace_id = $1),
          (SELECT count(*) FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL),
          (SELECT count(*) FROM workspace_database_fields WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL)),
          (SELECT count(*) FROM workspace_database_rows WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL)),
          (SELECT count(*) FROM workspace_database_views WHERE database_id IN (SELECT id FROM workspace_databases WHERE workspace_id = $1 AND system_role IS NULL))
        "#,
      )
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("post-retry counts");
      assert_eq!(after_retry, before_retry);
      assert_one_workspace_tasks(&pool, workspace_id).await;
      for _ in 0..2 {
        let ensured = initializer.ensure(workspace_id, None).await.expect("idempotent imported workspace initialization");
        assert_eq!(ensured.database.id, default.database.id);
        assert_eq!(serde_json::to_value(&ensured.database.managed_installation).unwrap(), serde_json::to_value(&default.database.managed_installation).unwrap());
        let retained = repository.get_row(retained_task.row.id).await.expect("read retained Task").expect("Task remains after retry");
        assert_eq!(serde_json::to_value(retained).unwrap(), serde_json::to_value(&retained_task).unwrap());
      }
      let label_repo = PgWorkspaceTagRepository::new(pool.clone(), std::sync::Arc::new(myoxus_infrastructure::database_templates::load_database_template_catalog(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases")).expect("catalog fixture")));
      let original_tags = label_repo.list_tags(workspace_id, true).await.expect("imported labels");
      sqlx::query("UPDATE workspace_tags SET description = 'Canonical edit after import' WHERE id = $1")
        .bind(original_tags[0].id)
        .execute(&pool)
        .await
        .expect("edit canonical imported label");
      let replayed = label_repo
        .import_tags(workspace_id, actor, &original_tags, &[])
        .await
        .expect("replay explicit catalog transfer");
      assert_eq!(replayed.len(), 2);
      assert_eq!(replayed[0].description.as_deref(), Some("Canonical edit after import"));
      assert_eq!(label_repo.list_tags(workspace_id, true).await.unwrap().len(), 2);

      // Hold the actual catalog row until the importing connection is waiting;
      // retirement commits between the first ledger read and the row-lock result.
      let retired = original_tags
        .iter()
        .find(|tag| tag.archived_at.is_some())
        .unwrap()
        .clone();
      let writer_pool = PgPoolOptions::new()
        .max_connections(1)
        .connect(&std::env::var("TEST_DATABASE_URL").expect("isolated test URL"))
        .await
        .unwrap();
      let writer_pid: i32 = sqlx::query_scalar("SELECT pg_backend_pid()")
        .fetch_one(&writer_pool)
        .await
        .unwrap();
      let mut deletion = pool.begin().await.unwrap();
      sqlx::query("SELECT id FROM workspace_tags WHERE id = $1 FOR UPDATE")
        .bind(retired.id)
        .fetch_one(&mut *deletion)
        .await
        .unwrap();
      sqlx::query(
        "INSERT INTO workspace_tag_identities (workspace_id, external_id, retired_at) VALUES ($1, $2, now())",
      )
      .bind(workspace_id)
      .bind(retired.id.to_string())
      .execute(&mut *deletion)
      .await
      .unwrap();
      sqlx::query("DELETE FROM workspace_tag_document_assignments WHERE tag_id = $1")
        .bind(retired.id)
        .execute(&mut *deletion)
        .await
        .unwrap();
      sqlx::query("DELETE FROM workspace_tags WHERE id = $1")
        .bind(retired.id)
        .execute(&mut *deletion)
        .await
        .unwrap();
      let mut writers = tokio::task::JoinSet::new();
      writers.spawn(async move {
        let result = PgWorkspaceTagRepository::new(writer_pool.clone(), std::sync::Arc::new(myoxus_infrastructure::database_templates::load_database_template_catalog(&std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases")).expect("catalog fixture")))
          .import_tags(workspace_id, actor, &[retired], &[])
          .await;
        writer_pool.close().await;
        result
      });
      let deadline = tokio::time::Instant::now() + std::time::Duration::from_secs(10);
      loop {
        let waiting: bool =
          sqlx::query_scalar("SELECT COALESCE(wait_event_type = 'Lock', false) FROM pg_stat_activity WHERE pid = $1")
            .bind(writer_pid)
            .fetch_one(&pool)
            .await
            .unwrap();
        if waiting {
          break;
        }
        assert!(
          tokio::time::Instant::now() < deadline,
          "import must wait on the retiring catalog row"
        );
        tokio::time::sleep(std::time::Duration::from_millis(20)).await;
      }
      deletion.commit().await.unwrap();
      assert!(
        writers.join_next().await.unwrap().unwrap().is_err(),
        "retirement must never be resurrected by a transfer retry"
      );
      assert_eq!(label_repo.list_tags(workspace_id, true).await.unwrap().len(), 1);
    })
    .catch_unwind()
    .await;
    // This actor belongs only to this case, including a partially created hidden
    // workspace. Assertion failures must clean up before their panic is resumed.
    let workspace_ids = sqlx::query_scalar("SELECT id FROM workspaces WHERE owner_user_id = $1")
      .bind(actor)
      .fetch_all(&pool)
      .await
      .expect("find owned test workspaces for cleanup");
    cleanup_case(&pool, import_id, actor, &workspace_ids).await;
    if let Err(panic) = outcome {
      std::panic::resume_unwind(panic);
    }
  }
}

#[tokio::test]
async fn queue_failure_restores_previewable_state_without_duplicate_dispatch() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "workspace_import_queue_recovery").await;
  let harness = build_service(&pool);
  let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
  harness.queue.fail_next.store(true, Ordering::SeqCst);
  let error = harness
    .service
    .queue_preview(actor, import_id)
    .await
    .expect_err("intentional dispatch failure");
  assert!(matches!(error, AuthError::Storage(_)));
  assert_eq!(
    harness
      .service
      .operator_status(import_id)
      .await
      .expect("restored import")
      .status,
    WorkspaceImportStatus::Staged
  );
  harness
    .service
    .queue_preview(actor, import_id)
    .await
    .expect("retry preview dispatch");
  assert_eq!(harness.queue.jobs.lock().expect("queue lock").len(), 1);
  cleanup_case(&pool, import_id, actor, &[]).await;
}

#[tokio::test]
async fn cancellation_is_terminal_before_writes_and_after_partial_target_creation() {
  let pool = setup_pool().await;

  // A queued operation may still exist in Redis when the account cancels it.
  // Its eventual delivery must observe the durable terminal state as a no-op,
  // rather than burn retries or create a target after cancellation.
  let actor = create_user(&pool, "workspace_import_cancel_queued").await;
  let harness = build_service(&pool);
  let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
  run_preview(harness.service.as_ref(), actor, import_id).await;
  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue apply before cancellation");
  let cancelled = harness
    .service
    .cancel(actor, import_id)
    .await
    .expect("cancel queued import");
  assert_eq!(cancelled.status, WorkspaceImportStatus::Cancelled);
  let stale_delivery = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("stale apply delivery is terminal and idempotent");
  assert_eq!(stale_delivery.status, WorkspaceImportStatus::Cancelled);
  assert_eq!(
    sqlx::query_scalar::<_, i64>(
      "SELECT count(*) FROM workspaces WHERE owner_user_id = $1 AND lifecycle_state = 'importing'"
    )
    .bind(actor)
    .fetch_one(&pool)
    .await
    .expect("hidden target count after queued cancellation"),
    0
  );
  cleanup_case(&pool, import_id, actor, &[]).await;

  // Simulate a worker process stopping immediately after durable target
  // creation. The replay must compensate that target before it observes the
  // cancellation and finishes without duplicate product state.
  let actor = create_user(&pool, "workspace_import_cancel_running").await;
  let harness = build_service(&pool);
  let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
  run_preview(harness.service.as_ref(), actor, import_id).await;
  let preview = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status")
    .preview
    .expect("durable preview");
  let target_workspace_id = Uuid::parse_str(
    preview["targetPlan"]["workspaceId"]
      .as_str()
      .expect("planned workspace id"),
  )
  .expect("planned workspace UUID");
  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue running apply");
  let repository = PgWorkspaceImportRepository::new(pool.clone());
  repository
    .claim_operation(import_id, WorkspaceImportOperation::Apply)
    .await
    .expect("claim interrupted apply");
  repository
    .append_compensation(
      import_id,
      0,
      WorkspaceImportCompensationKind::Workspace,
      &target_workspace_id.to_string(),
    )
    .await
    .expect("persist target compensation");
  SqlxWorkspaceStore::new(
    pool.clone(),
    std::sync::Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  )
  .create_importing_workspace(
    import_id,
    actor,
    target_workspace_id,
    myoxus_application::workspace::WorkspaceName::parse("Cancelled import").unwrap(),
  )
  .await
  .expect("create partial hidden target");
  repository
    .update_progress(import_id, WorkspaceImportProgressStage::TargetCreation, 1, 1)
    .await
    .expect("persist interrupted target stage");
  let running = harness
    .service
    .cancel(actor, import_id)
    .await
    .expect("request cancellation during apply");
  assert_eq!(running.status, WorkspaceImportStatus::Running);
  assert!(running.cancel_requested);

  let cancelled = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("replay compensates and finishes cancellation");
  assert_eq!(cancelled.status, WorkspaceImportStatus::Cancelled);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("partial target count after cancellation"),
    0
  );
  assert!(
    repository
      .pending_compensations(import_id)
      .await
      .expect("pending cancellation compensations")
      .is_empty()
  );
  cleanup_case(&pool, import_id, actor, &[]).await;
}

async fn install_apply_failure_trigger(pool: &PgPool, import_id: WorkspaceImportId, predicate: &str) {
  sqlx::query("DROP TRIGGER IF EXISTS pdb36_workspace_import_failpoint_trigger ON workspace_imports")
    .execute(pool)
    .await
    .expect("drop stale workspace import failure trigger");
  let function = format!(
    r#"
    CREATE OR REPLACE FUNCTION pdb36_workspace_import_failpoint()
    RETURNS trigger LANGUAGE plpgsql AS $$
    BEGIN
      IF NEW.id = '{import_id}'::uuid AND ({predicate}) THEN
        RAISE EXCEPTION 'P-DB-36 injected durable transition failure';
      END IF;
      RETURN NEW;
    END;
    $$
    "#,
  );
  sqlx::query(sqlx::AssertSqlSafe(function.as_str()))
    .execute(pool)
    .await
    .expect("install workspace import failure function");
  sqlx::query(
    "CREATE TRIGGER pdb36_workspace_import_failpoint_trigger BEFORE UPDATE ON workspace_imports \
     FOR EACH ROW EXECUTE FUNCTION pdb36_workspace_import_failpoint()",
  )
  .execute(pool)
  .await
  .expect("install workspace import failure trigger");
}

async fn remove_apply_failure_trigger(pool: &PgPool) {
  sqlx::query("DROP TRIGGER IF EXISTS pdb36_workspace_import_failpoint_trigger ON workspace_imports")
    .execute(pool)
    .await
    .expect("remove workspace import failure trigger");
  sqlx::query("DROP FUNCTION IF EXISTS pdb36_workspace_import_failpoint()")
    .execute(pool)
    .await
    .expect("remove workspace import failure function");
}

#[tokio::test]
async fn every_apply_materialization_boundary_compensates_without_product_leaks() {
  let pool = setup_pool().await;
  for (name, predicate) in [
    (
      "workspace",
      "NEW.progress_stage = 'target_creation' AND NEW.progress_current = 1",
    ),
    (
      "asset",
      "NEW.progress_stage = 'target_creation' AND NEW.progress_current = 2",
    ),
    (
      "document",
      "NEW.progress_stage = 'document_materialization' AND NEW.progress_current = 1",
    ),
    (
      "database",
      "NEW.progress_stage = 'database_materialization' AND NEW.progress_current = 1",
    ),
    ("publication", "NEW.status = 'succeeded'"),
  ] {
    let actor = create_user(&pool, &format!("workspace_import_failure_{name}")).await;
    let harness = build_service(&pool);
    let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
    run_preview(harness.service.as_ref(), actor, import_id).await;
    let target_workspace_id = harness
      .service
      .operator_status(import_id)
      .await
      .expect("preview status")
      .preview
      .as_ref()
      .and_then(|preview| preview["targetPlan"]["workspaceId"].as_str())
      .map(|id| Uuid::parse_str(id).expect("planned workspace UUID"))
      .expect("planned workspace id");
    harness
      .service
      .queue_apply(actor, import_id)
      .await
      .expect("queue apply for failure boundary");
    install_apply_failure_trigger(&pool, import_id, predicate).await;

    let failure = harness
      .service
      .run_worker_operation(WorkspaceImportWorkerEnvelope {
        import_id,
        actor_id: actor,
        operation: WorkspaceImportOperation::Apply,
      })
      .await
      .expect_err("injected durable transition must fail the worker attempt");
    assert!(matches!(failure, AuthError::Storage(_)), "{name}: {failure:?}");
    remove_apply_failure_trigger(&pool).await;

    let terminal = harness
      .service
      .finalize_retry_exhaustion(import_id)
      .await
      .expect("retry exhaustion compensates the partial target");
    assert_eq!(terminal.status, WorkspaceImportStatus::Failed, "{name}");
    assert_eq!(
      sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
        .bind(target_workspace_id)
        .fetch_one(&pool)
        .await
        .expect("target workspace count"),
      0,
      "{name}: hidden workspace leaked"
    );
    for (label, query) in [
      ("documents", "SELECT count(*) FROM docs WHERE workspace_id = $1"),
      (
        "Databases",
        "SELECT count(*) FROM workspace_databases WHERE workspace_id = $1",
      ),
      ("assets", "SELECT count(*) FROM blobs WHERE workspace_id = $1"),
      (
        "memberships",
        "SELECT count(*) FROM workspace_memberships WHERE workspace_id = $1",
      ),
    ] {
      assert_eq!(
        sqlx::query_scalar::<_, i64>(query)
          .bind(target_workspace_id)
          .fetch_one(&pool)
          .await
          .unwrap_or_else(|error| panic!("{name}: count {label}: {error}")),
        0,
        "{name}: {label} leaked"
      );
    }
    assert!(
      PgWorkspaceImportRepository::new(pool.clone())
        .pending_compensations(import_id)
        .await
        .expect("pending compensations after failure")
        .is_empty(),
      "{name}: compensation ledger remains pending"
    );
    cleanup_case(&pool, import_id, actor, &[]).await;
  }
  remove_apply_failure_trigger(&pool).await;
}

#[tokio::test]
async fn unsafe_compensation_enters_cleanup_required_and_operator_retry_finishes_once() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "workspace_import_cleanup_retry").await;
  let harness = build_service(&pool);
  let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
  run_preview(harness.service.as_ref(), actor, import_id).await;
  let preview = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status")
    .preview
    .expect("durable preview");
  let target_workspace_id = Uuid::parse_str(
    preview["targetPlan"]["workspaceId"]
      .as_str()
      .expect("planned workspace id"),
  )
  .expect("planned workspace UUID");
  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue apply before interrupted cleanup");
  let repository = PgWorkspaceImportRepository::new(pool.clone());
  repository
    .claim_operation(import_id, WorkspaceImportOperation::Apply)
    .await
    .expect("claim interrupted apply");
  repository
    .append_compensation(
      import_id,
      0,
      WorkspaceImportCompensationKind::Workspace,
      &target_workspace_id.to_string(),
    )
    .await
    .expect("persist workspace compensation");
  SqlxWorkspaceStore::new(
    pool.clone(),
    std::sync::Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("database catalog fixture"),
    ),
  )
  .create_importing_workspace(
    import_id,
    actor,
    target_workspace_id,
    myoxus_application::workspace::WorkspaceName::parse("Cleanup recovery").unwrap(),
  )
  .await
  .expect("create hidden target");
  repository
    .update_progress(import_id, WorkspaceImportProgressStage::TargetCreation, 1, 1)
    .await
    .expect("persist interrupted target stage");

  // A membership makes hard deletion unsafe. This uses the real repository
  // safety predicate and therefore proves cleanup_required without a fake
  // service or a status-only fixture.
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status, joined_at) VALUES ($1, $2, 'Owner', 'Accepted', now())",
  )
  .bind(target_workspace_id)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("make compensation target unsafe");
  let cleanup_required = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("failed compensation projects durable recovery state");
  assert_eq!(cleanup_required.status, WorkspaceImportStatus::CleanupRequired);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("protected target count"),
    1,
    "the compensation safety gate must never delete a target with membership"
  );

  sqlx::query("DELETE FROM workspace_memberships WHERE workspace_id = $1")
    .bind(target_workspace_id)
    .execute(&pool)
    .await
    .expect("resolve operator cleanup blocker");
  harness
    .service
    .retry_cleanup(import_id)
    .await
    .expect("queue operator cleanup retry");
  let cleanup_envelope = WorkspaceImportWorkerEnvelope {
    import_id,
    actor_id: actor,
    operation: WorkspaceImportOperation::Cleanup,
  };
  let recovered = harness
    .service
    .run_worker_operation(cleanup_envelope.clone())
    .await
    .expect("operator cleanup completes");
  assert_eq!(recovered.status, WorkspaceImportStatus::Failed);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("recovered target count"),
    0
  );
  assert!(
    repository
      .pending_compensations(import_id)
      .await
      .expect("pending recovery compensations")
      .is_empty()
  );
  let terminal_retry = harness
    .service
    .run_worker_operation(cleanup_envelope)
    .await
    .expect("terminal cleanup delivery is idempotent");
  assert_eq!(terminal_retry.status, WorkspaceImportStatus::Failed);
  let operator_retry = harness
    .service
    .retry_cleanup(import_id)
    .await
    .expect("terminal operator cleanup action is idempotent");
  assert_eq!(operator_retry.status, WorkspaceImportStatus::Failed);
  cleanup_case(&pool, import_id, actor, &[]).await;
}

#[tokio::test]
async fn persisted_document_migration_appends_once_without_snapshot_bypass() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "workspace_import_persisted").await;
  let workspace_id = create_workspace(&pool, actor).await;
  let document_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, created_by, updated_by) \
     VALUES ($1, $1::text, $2, 'Legacy Database', false, $3, $3)",
  )
  .bind(document_id)
  .bind(workspace_id)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("persisted migration source document");

  let decoded = WorkspaceDecoder::new(WorkspaceImportLimits::default())
    .decode_path(fixture("workspace-sqlite-v1-valid.myoxus"))
    .expect("decode persisted migration fixture");
  let source_document = decoded
    .documents
    .into_iter()
    .find(|document| {
      let update = match &document.content {
        DecodedDocumentContent::YjsV1(update) => update.clone(),
        DecodedDocumentContent::SnapshotBlocks(blocks) => yjs::snapshot_blocks_to_yjs(blocks).unwrap(),
        DecodedDocumentContent::MarkdownUtf8(_)
        | DecodedDocumentContent::HtmlUtf8(_)
        | DecodedDocumentContent::CsvUtf8(_)
        | DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => return false,
      };
      yjs::extract_legacy_database_blocks(&update)
        .map(|blocks| blocks.iter().any(|block| !block.is_reference_only()))
        .unwrap_or(false)
    })
    .expect("legacy Database fixture document");
  let source_update = match source_document.content {
    DecodedDocumentContent::YjsV1(update) => update,
    DecodedDocumentContent::SnapshotBlocks(blocks) => {
      yjs::snapshot_blocks_to_yjs(&blocks).expect("snapshot fixture Yjs state")
    }
    DecodedDocumentContent::MarkdownUtf8(_)
    | DecodedDocumentContent::HtmlUtf8(_)
    | DecodedDocumentContent::CsvUtf8(_)
    | DecodedDocumentContent::ConfluenceXhtmlUtf8(_) => {
      unreachable!("SQLite fixture cannot contain unprepared text source")
    }
  };
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let documents = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  documents
    .push_update_raw(workspace_id, document_id, source_update, DocSpaceKind::Workspace)
    .await
    .expect("persist legacy document state");
  let databases = DatabaseServices::new(
    Arc::new(PgDatabaseRepository::new(
      pool.clone(),
      std::sync::Arc::new(
        myoxus_infrastructure::database_templates::load_database_template_catalog(
          &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
        )
        .expect("database catalog fixture"),
      ),
    )),
    documents,
    Arc::new(PermissionService::new(auth_store)),
    DatabaseLimits::default(),
    Arc::new(SqlxWorkspaceStore::new(
      pool.clone(),
      std::sync::Arc::new(
        myoxus_infrastructure::database_templates::load_database_template_catalog(
          &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
        )
        .expect("database catalog fixture"),
      ),
    )),
    Arc::new(
      myoxus_infrastructure::database_templates::load_database_template_catalog(
        &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
      )
      .expect("shipped Database catalog"),
    ),
    myoxus_application::database::DatabaseServiceDependencies::disabled(),
  );
  let updates_before: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
    .bind(document_id)
    .fetch_one(&pool)
    .await
    .expect("source update count");
  let first = databases
    .import_export
    .apply_legacy_database_migration(actor, workspace_id, &[document_id], WorkspaceImportLimits::default())
    .await
    .expect("apply persisted migration");
  assert!(first.plan.apply_allowed);
  assert!(first.migrated_block_count > 0);
  let updates_after: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_updates WHERE doc_id = $1")
    .bind(document_id)
    .fetch_one(&pool)
    .await
    .expect("migration update count");
  assert_eq!(
    updates_after,
    updates_before + 1,
    "migration must append one server-authored update"
  );
  let snapshots: i64 = sqlx::query_scalar("SELECT count(*) FROM doc_snapshots WHERE doc_id = $1")
    .bind(document_id)
    .fetch_one(&pool)
    .await
    .expect("migration snapshot count");
  assert_eq!(snapshots, 0, "migration must not write a snapshot directly");
  let database_count = first.created_database_ids.len() as i64;

  let retry = databases
    .import_export
    .apply_legacy_database_migration(actor, workspace_id, &[document_id], WorkspaceImportLimits::default())
    .await
    .expect("retry persisted migration");
  assert_eq!(retry.migrated_block_count, 0);
  assert!(retry.created_database_ids.is_empty());
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_databases WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("idempotent Database count"),
    database_count
  );
  cleanup_case(&pool, Uuid::new_v4(), actor, &[workspace_id]).await;
}

#[tokio::test]
async fn apply_failure_compensates_partial_target_without_deleting_a_colliding_database() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "workspace_import_compensation").await;
  let collision_workspace = create_workspace(&pool, actor).await;
  let harness = build_service(&pool);
  let import_id = stage_fixture(harness.service.as_ref(), actor, "workspace-snapshot-valid.zip").await;
  run_preview(harness.service.as_ref(), actor, import_id).await;
  let preview = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status")
    .preview
    .expect("durable preview");
  let target_workspace_id =
    Uuid::parse_str(preview["targetPlan"]["workspaceId"].as_str().expect("workspace id")).expect("workspace uuid");
  let colliding_database_id =
    Uuid::parse_str(preview["targetPlan"]["databaseIds"][0].as_str().expect("database id")).expect("database uuid");
  sqlx::query(
    "INSERT INTO workspace_databases (id, workspace_id, title, created_by, updated_by) VALUES ($1, $2, 'Collision', $3, $3)",
  )
  .bind(colliding_database_id)
  .bind(collision_workspace)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("insert collision");

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue apply");
  let result = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("deterministic failure is projected as terminal status");
  assert_eq!(result.status, WorkspaceImportStatus::Failed);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE id = $1")
      .bind(target_workspace_id)
      .fetch_one(&pool)
      .await
      .expect("target workspace count"),
    0,
    "partial target must remain unpublished and be compensated"
  );
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_databases WHERE id = $1 AND workspace_id = $2")
      .bind(colliding_database_id)
      .bind(collision_workspace)
      .fetch_one(&pool)
      .await
      .expect("collision count"),
    1,
    "compensation must not delete another workspace's Database"
  );
  cleanup_case(&pool, import_id, actor, &[collision_workspace]).await;
}

fn build_okf_service(pool: &PgPool, default_quota_mb: u64) -> (Arc<WorkspaceImportService>, tempfile::TempDir) {
  build_okf_service_with_mime_policy(pool, default_quota_mb, default_test_mime_policy())
}

fn build_okf_service_with_mime_policy(
  pool: &PgPool,
  default_quota_mb: u64,
  mime_policy: myoxus_application::mime_policy::MimePolicyConfig,
) -> (Arc<WorkspaceImportService>, tempfile::TempDir) {
  let storage_root = tempfile::tempdir().expect("okf import storage root");
  let storage: Arc<dyn BlobStoragePort> = Arc::new(
    StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path")).expect("storage adapter"),
  );
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let permissions = Arc::new(PermissionService::new(auth_store));
  let documents = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let catalog = Arc::new(
    myoxus_infrastructure::database_templates::load_database_template_catalog(
      &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
    )
    .expect("database catalog fixture"),
  );
  let workspaces = Arc::new(SqlxWorkspaceStore::new(pool.clone(), catalog.clone()));
  let databases = Arc::new(DatabaseServices::new(
    Arc::new(PgDatabaseRepository::new(pool.clone(), catalog.clone())),
    documents.clone(),
    permissions.clone(),
    DatabaseLimits::default(),
    workspaces.clone(),
    catalog.clone(),
    myoxus_application::database::DatabaseServiceDependencies::disabled(),
  ));
  let blobs = Arc::new(BlobService::new(
    Arc::new(SqlxBlobStore::new(pool.clone())),
    storage.clone(),
    "http://localhost:3001".to_string(),
  ));
  let queue = Arc::new(RecordingQueue::default());
  let repository: Arc<dyn WorkspaceImportRepository> =
    Arc::new(PgWorkspaceImportRepository::new(pool.clone()).with_quota_config(default_quota_mb));
  let tags = Arc::new(myoxus_application::workspace_tags::WorkspaceTagService::new(
    Arc::new(PgWorkspaceTagRepository::new(pool.clone(), catalog)),
    permissions.clone(),
  ));
  let service = Arc::new(
    WorkspaceImportService::new(
      repository,
      storage,
      blobs,
      workspaces,
      documents,
      databases.import_export.clone(),
      queue,
      Arc::new(StaticPolicy(WorkspaceImportPolicy {
        limits: WorkspaceImportLimits::default(),
        staging_retention_hours: 24,
        job_timeout_seconds: 120,
        mime_policy,
      })),
    )
    .with_permissions(permissions)
    .with_tags(tags),
  );
  (service, storage_root)
}

fn minimal_valid_png() -> Vec<u8> {
  // 1x1 transparent PNG
  vec![
    0x89, 0x50, 0x4E, 0x47, 0x0D, 0x0A, 0x1A, 0x0A, 0x00, 0x00, 0x00, 0x0D, 0x49, 0x48, 0x44, 0x52, 0x00, 0x00, 0x00,
    0x01, 0x00, 0x00, 0x00, 0x01, 0x08, 0x06, 0x00, 0x00, 0x00, 0x1F, 0x15, 0xC4, 0x89, 0x00, 0x00, 0x00, 0x0A, 0x49,
    0x44, 0x41, 0x54, 0x78, 0x9C, 0x63, 0x00, 0x01, 0x00, 0x00, 0x05, 0x00, 0x01, 0x0D, 0x0A, 0x2D, 0xB4, 0x00, 0x00,
    0x00, 0x00, 0x49, 0x45, 0x4E, 0x44, 0xAE, 0x42, 0x60, 0x82,
  ]
}

fn build_okf_bundle_entries(linked_external_uri: Option<&str>) -> Vec<(String, Vec<u8>)> {
  let root_index = concat!(
    "---\n",
    "okf_version: \"0.3\"\n",
    "title: Engineering Handbook\n",
    "description: Shared architecture and runbooks\n",
    "---\n",
    "# Engineering Handbook\n\n",
    "Welcome to the handbook root overview prose.\n\n",
    "<!-- myoxus:generated-index:start -->\n",
    "- [Operations](ops/index.md)\n",
    "- [Overview Note](overview-note.md)\n",
    "<!-- myoxus:generated-index:end -->\n"
  );
  let ops_index = concat!(
    "# Operations\n\n",
    "Operational runbook guidance lives here.\n\n",
    "<!-- myoxus:generated-index:start -->\n",
    "- [Incident Runbook](runbook.md)\n",
    "<!-- myoxus:generated-index:end -->\n"
  );
  let myoxus_link_line = linked_external_uri
    .map(|uri| format!("\nSee live doc: [Live Target]({uri})\n"))
    .unwrap_or_default();
  let runbook = format!(
    concat!(
      "---\n",
      "title: Incident Runbook\n",
      "status: stable\n",
      "stale_after: \"2027-01-15\"\n",
      "tags:\n",
      "  - Architecture\n",
      "  - Ops\n",
      "sources:\n",
      "  - id: \"1\"\n",
      "    title: System Diagram\n",
      "    resource: \"../assets/diagram.png\"\n",
      "x-myoxus-document-number: \"SOP-42\"\n",
      "x-myoxus-journal-date: \"2026-12-01\"\n",
      "---\n",
      "# Incident Runbook\n\n",
      "Always consult the diagram[^1] and [Overview Note](../overview-note.md).\n",
      "{myoxus_link_line}\n",
      "![Architecture Diagram](../assets/diagram.png)\n"
    ),
    myoxus_link_line = myoxus_link_line
  );
  let overview_note = concat!(
    "---\n",
    "title: Overview Note\n",
    "tags:\n",
    "  - architecture\n",
    "---\n",
    "# Overview Note\n\n",
    "Cross-reference back to [Runbook](ops/runbook.md).\n"
  );
  vec![
    ("index.md".to_string(), root_index.as_bytes().to_vec()),
    ("log.md".to_string(), b"# Changelog\n\n- 2026-12-01 initial\n".to_vec()),
    ("ops/index.md".to_string(), ops_index.as_bytes().to_vec()),
    ("ops/log.md".to_string(), b"# Ops log\n".to_vec()),
    ("ops/runbook.md".to_string(), runbook.into_bytes()),
    ("overview-note.md".to_string(), overview_note.as_bytes().to_vec()),
    ("assets/diagram.png".to_string(), minimal_valid_png()),
  ]
}

fn pack_zip(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
  let mut writer = zip::ZipWriter::new(Cursor::new(Vec::new()));
  let options = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
  for (path, bytes) in entries {
    writer.start_file(path, options).expect("zip file");
    writer.write_all(bytes).expect("zip bytes");
  }
  writer.finish().expect("finish zip").into_inner()
}

fn pack_tar_gz(entries: &[(String, Vec<u8>)]) -> Vec<u8> {
  let encoder = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
  let mut builder = tar::Builder::new(encoder);
  for (path, bytes) in entries {
    let mut header = tar::Header::new_gnu();
    header.set_entry_type(tar::EntryType::Regular);
    header.set_size(bytes.len() as u64);
    header.set_mode(0o644);
    header.set_cksum();
    builder
      .append_data(&mut header, path, Cursor::new(bytes))
      .expect("tar file");
  }
  builder.into_inner().expect("finish tar").finish().expect("finish gzip")
}

async fn stage_okf_upload(
  service: &WorkspaceImportService,
  actor: UserId,
  bytes: Vec<u8>,
  options: myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions,
) -> WorkspaceImportId {
  let upload = service
    .create_upload_with_options(actor, options)
    .await
    .expect("create okf upload");
  let hash = hex::encode(Sha256::digest(&bytes));
  service
    .upload_part(actor, upload.import_id, 1, &hash, Bytes::from(bytes.clone()))
    .await
    .expect("upload okf part");
  service
    .complete_upload(actor, upload.import_id, bytes.len() as i64, &hash)
    .await
    .expect("complete okf upload");
  upload.import_id
}

async fn cleanup_okf_case(pool: &PgPool, import_ids: &[WorkspaceImportId], actors: &[UserId], workspace_ids: &[Uuid]) {
  sqlx::query(
    "DELETE FROM outbox_events WHERE payload->>'workspaceId' IN (SELECT unnest($1::uuid[])::text)
       OR payload->>'actorUserId' IN (SELECT unnest($2::uuid[])::text)",
  )
  .bind(workspace_ids)
  .bind(actors)
  .execute(pool)
  .await
  .expect("cleanup okf outbox");
  for ws in workspace_ids {
    sqlx::query("DELETE FROM blobs WHERE workspace_id = $1")
      .bind(ws)
      .execute(pool)
      .await
      .expect("cleanup blobs");
    sqlx::query("DELETE FROM workspace_storage_stats WHERE workspace_id = $1")
      .bind(ws)
      .execute(pool)
      .await
      .expect("cleanup storage stats");
    sqlx::query("DELETE FROM workspaces WHERE id = $1")
      .bind(ws)
      .execute(pool)
      .await
      .expect("cleanup workspace");
  }
  for id in import_ids {
    sqlx::query("DELETE FROM workspace_imports WHERE id = $1")
      .bind(id)
      .execute(pool)
      .await
      .expect("cleanup import");
  }
  for actor in actors {
    sqlx::query("DELETE FROM users WHERE id = $1")
      .bind(actor)
      .execute(pool)
      .await
      .expect("cleanup user");
  }
}

#[tokio::test]
async fn okf_bundle_zip_and_tar_gz_roundtrip_modes_a_and_c() {
  use myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions;
  use myoxus_domain::workspace_import::{WorkspaceImportPlacementMode, WorkspaceImportTargetMode};
  use myoxus_workspace_import::WorkspaceImportFormat;

  let pool = setup_pool().await;
  let actor = create_user(&pool, "okf_roundtrip").await;
  let (service, _storage_root) = build_okf_service(&pool, 512);

  // ---- Mode (c): Import `.tar.gz` OKF bundle as a brand-new workspace ----
  let mode_c_entries = build_okf_bundle_entries(None);
  let mode_c_tgz = pack_tar_gz(&mode_c_entries);
  let mode_c_import_id = stage_okf_upload(
    service.as_ref(),
    actor,
    mode_c_tgz,
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::NewWorkspace,
      target_workspace_id: None,
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  run_preview(service.as_ref(), actor, mode_c_import_id).await;
  let preview_record = service.operator_status(mode_c_import_id).await.expect("mode c preview");
  let preview = preview_record.preview.expect("durable preview");
  assert_eq!(preview["applyAllowed"], serde_json::json!(true));
  assert_eq!(preview["targetPlan"]["okf"]["conceptCount"], serde_json::json!(2));
  assert_eq!(preview["targetPlan"]["okf"]["overviewCount"], serde_json::json!(2));
  assert_eq!(preview["targetPlan"]["okf"]["skippedLogCount"], serde_json::json!(2));

  service
    .queue_apply(actor, mode_c_import_id)
    .await
    .expect("queue mode c apply");
  let applied_c = service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: mode_c_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("run mode c apply");
  assert_eq!(applied_c.status, WorkspaceImportStatus::Succeeded, "{applied_c:?}");
  let ws_c = applied_c.target_workspace_id.expect("created workspace id");

  // Verify Mode (c) docs, doc_kind, overviews, native metadata, rewritten OKF meta, tags, Organizer, root projection.
  let docs_c: Vec<(Uuid, String, String, serde_json::Value)> = sqlx::query_as(
    "SELECT id, title, doc_kind, meta FROM docs WHERE workspace_id = $1 AND NOT is_workspace_root AND doc_kind <> 'system' ORDER BY doc_kind, title",
  )
  .bind(ws_c)
  .fetch_all(&pool)
  .await
  .expect("list mode c docs");
  assert_eq!(
    docs_c.len(),
    4,
    "expected 2 content + 2 overview docs (log.md skipped): {docs_c:?}"
  );
  assert_eq!(docs_c.iter().filter(|d| d.2 == "content").count(), 2);
  assert_eq!(docs_c.iter().filter(|d| d.2 == "overview").count(), 2);
  let runbook_c = docs_c
    .iter()
    .find(|d| d.1 == "Incident Runbook" && d.2 == "content")
    .expect("runbook doc");
  let okf_source_uri = runbook_c.3["okf"]["sources"][0]["resource"]
    .as_str()
    .expect("rewritten okf source resource");
  assert!(
    okf_source_uri.starts_with(&format!("myoxus://{ws_c}/blob/")),
    "OKF path field must rewrite to myoxus:// blob URI, got {okf_source_uri}"
  );
  let native_meta_c: (Option<String>, Option<chrono::NaiveDate>, bool) = sqlx::query_as(
    "SELECT document_number, journal_date, review_due_at IS NOT NULL FROM docs WHERE workspace_id = $1 AND id = $2",
  )
  .bind(ws_c)
  .bind(runbook_c.0)
  .fetch_one(&pool)
  .await
  .expect("runbook native metadata");
  assert_eq!(native_meta_c.0.as_deref(), Some("SOP-42"));
  assert_eq!(
    native_meta_c.1,
    Some(chrono::NaiveDate::from_ymd_opt(2026, 12, 1).unwrap())
  );
  assert!(native_meta_c.2, "stale_after must map to review_due_at");

  let overviews_c: Vec<(Option<String>, Uuid)> = sqlx::query_as(
    "SELECT folder_id, doc_id FROM workspace_overview_documents WHERE workspace_id = $1 AND folder_deleted_at IS NULL",
  )
  .bind(ws_c)
  .fetch_all(&pool)
  .await
  .expect("mode c overviews");
  assert_eq!(overviews_c.len(), 2, "root + ops folder overview bindings");
  assert!(overviews_c.iter().any(|(fid, _)| fid.is_none()));
  assert!(overviews_c.iter().any(|(fid, _)| fid.is_some()));

  let doc_service = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let root_state_c = doc_service.load_full_doc(ws_c, ws_c).await.expect("load mode c root");
  let root_doc_c = Doc::new();
  root_doc_c
    .transact_mut()
    .apply_update(Update::decode_v1(&root_state_c).expect("decode root"))
    .expect("apply root");
  {
    let txn = root_doc_c.transact();
    let meta = txn.get_map("meta").expect("root meta map");
    assert!(
      meta.get(&txn, "rootOverviewDocId").is_some(),
      "rootOverviewDocId projected"
    );
    assert!(
      meta.get(&txn, "docKindProjectionVersion").is_some(),
      "docKindProjectionVersion projected"
    );
  }
  let overview_note_c = docs_c
    .iter()
    .find(|d| d.1 == "Overview Note" && d.2 == "content")
    .expect("overview note doc");
  let runbook_yjs_c = doc_service
    .load_full_doc(ws_c, runbook_c.0)
    .await
    .expect("load runbook yjs");
  let proj_c = inspect_imported_editor_projection(&runbook_yjs_c);
  assert!(proj_c.images >= 1, "embedded diagram image materialized");
  assert!(!proj_c.footnotes.is_empty(), "synthesized OKF footnote materialized");
  let refs_c = yjs::extract_document_references_from_yjs(&runbook_yjs_c).expect("extract mode c refs");
  assert!(
    refs_c
      .occurrences
      .iter()
      .any(|r| r.raw_target_doc_id == overview_note_c.0.to_string()),
    "internal relative doc link must resolve to overview-note target doc: {refs_c:?}"
  );

  let tags_c: Vec<String> = sqlx::query_scalar(
    "SELECT name FROM workspace_tags WHERE workspace_id = $1 AND archived_at IS NULL ORDER BY lower(name)",
  )
  .bind(ws_c)
  .fetch_all(&pool)
  .await
  .expect("mode c tags");
  assert_eq!(tags_c.len(), 2, "case-insensitive deduped tags: {tags_c:?}");

  // ---- Mode (a): Import `.zip` OKF bundle into an EXISTING active workspace ----
  let ws_a = create_workspace(&pool, actor).await;
  // Real active workspaces always own a workspace root document (`id = workspace_id`).
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, default_role, created_by, updated_by)
     VALUES ($1, $2, $1, 'Existing Active Workspace', true, 'system', 'viewer', $3, $3)",
  )
  .bind(ws_a)
  .bind(ws_a.to_string())
  .bind(actor)
  .execute(&pool)
  .await
  .expect("seed ws_a root doc");
  doc_service
    .push_update_raw(
      ws_a,
      ws_a,
      yjs::create_initial_workspace_doc("Existing Active Workspace"),
      DocSpaceKind::Workspace,
    )
    .await
    .expect("seed ws_a root yjs");
  // Seed one existing authorized doc (referenced by myoxus:// URI), one existing
  // lowercase tag ("architecture") to verify merge-by-lower(name), and one
  // existing root overview to verify non-overwrite guard in Direct placement.
  let existing_target_doc_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, default_role, created_by, updated_by)
     VALUES ($1, $2, $3, 'Live Target', false, 'content', 'viewer', $4, $4)",
  )
  .bind(existing_target_doc_id)
  .bind(existing_target_doc_id.to_string())
  .bind(ws_a)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("seed existing doc");
  sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Owner')")
    .bind(actor)
    .bind(existing_target_doc_id)
    .execute(&pool)
    .await
    .expect("seed existing doc owner");
  let existing_yjs = yjs::markdown::markdown_to_yjs("Live Target", "Existing content").expect("existing yjs");
  doc_service
    .push_update_raw(ws_a, existing_target_doc_id, existing_yjs, DocSpaceKind::Workspace)
    .await
    .expect("push existing doc");

  let existing_tag_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO workspace_tags (id, workspace_id, name, slug, color_role, created_by, updated_by)
     VALUES ($1, $2, 'architecture', 'architecture', 'tag.blue', $3, $3)",
  )
  .bind(existing_tag_id)
  .bind(ws_a)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("seed existing workspace tag");

  let existing_root_overview_id = Uuid::new_v4();
  sqlx::query(
    "INSERT INTO docs (id, external_id, workspace_id, title, is_workspace_root, doc_kind, default_role, created_by, updated_by)
     VALUES ($1, $2, $3, 'Original Root Overview', false, 'overview', 'viewer', $4, $4)",
  )
  .bind(existing_root_overview_id)
  .bind(existing_root_overview_id.to_string())
  .bind(ws_a)
  .bind(actor)
  .execute(&pool)
  .await
  .expect("seed existing root overview");
  sqlx::query("INSERT INTO doc_user_permissions (user_id, doc_id, role) VALUES ($1, $2, 'Owner')")
    .bind(actor)
    .bind(existing_root_overview_id)
    .execute(&pool)
    .await
    .expect("seed existing overview owner");
  sqlx::query(
    "INSERT INTO workspace_overview_documents (workspace_id, folder_id, doc_id, doc_kind)
     VALUES ($1, NULL, $2, 'overview')",
  )
  .bind(ws_a)
  .bind(existing_root_overview_id)
  .execute(&pool)
  .await
  .expect("bind existing root overview");

  let myoxus_uri = format!("myoxus://{ws_a}/{existing_target_doc_id}");
  let mode_a_zip = pack_zip(&build_okf_bundle_entries(Some(&myoxus_uri)));

  // Subtest A1: placement = NewSubfolder (default)
  let mode_a1_import_id = stage_okf_upload(
    service.as_ref(),
    actor,
    mode_a_zip.clone(),
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(ws_a),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  run_preview(service.as_ref(), actor, mode_a1_import_id).await;
  service
    .queue_apply(actor, mode_a1_import_id)
    .await
    .expect("queue mode a1 apply");
  let applied_a1 = service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: mode_a1_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("run mode a1 apply");
  assert_eq!(applied_a1.status, WorkspaceImportStatus::Succeeded, "{applied_a1:?}");

  // Lifecycle state and memberships must remain untouched.
  let lifecycle: String = sqlx::query_scalar("SELECT lifecycle_state FROM workspaces WHERE id = $1")
    .bind(ws_a)
    .fetch_one(&pool)
    .await
    .expect("ws_a lifecycle");
  assert_eq!(lifecycle, "active");

  // Existing tag "architecture" must be reused (merged by lower(name)), not duplicated.
  let arch_tags: Vec<Uuid> = sqlx::query_scalar(
    "SELECT id FROM workspace_tags WHERE workspace_id = $1 AND lower(name) = 'architecture' AND archived_at IS NULL",
  )
  .bind(ws_a)
  .fetch_all(&pool)
  .await
  .expect("arch tags");
  assert_eq!(arch_tags, vec![existing_tag_id], "Mode a must merge into existing tag");

  // Verify runbook imported into ws_a resolved BOTH internal link AND myoxus:// link,
  // wrote page_registration_evidence, document_graph_index_state ('stale'), and outbox events.
  let runbook_a_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Incident Runbook' AND doc_kind = 'content'",
  )
  .bind(ws_a)
  .fetch_one(&pool)
  .await
  .expect("mode a runbook");
  let runbook_yjs_a = doc_service
    .load_full_doc(ws_a, runbook_a_id)
    .await
    .expect("runbook a yjs");
  let refs_a = yjs::extract_document_references_from_yjs(&runbook_yjs_a).expect("extract refs");
  assert!(
    refs_a
      .occurrences
      .iter()
      .any(|r| r.raw_target_doc_id == existing_target_doc_id.to_string()),
    "same-workspace myoxus:// URI must resolve to native LinkedDoc ref: {refs_a:?}"
  );
  let reg_state: String =
    sqlx::query_scalar("SELECT state FROM page_registration_evidence WHERE workspace_id = $1 AND doc_id = $2")
      .bind(ws_a)
      .bind(runbook_a_id)
      .fetch_one(&pool)
      .await
      .expect("page registration evidence");
  assert_eq!(reg_state, "registered");
  let graph_state: String =
    sqlx::query_scalar("SELECT stale_state FROM document_graph_index_state WHERE workspace_id = $1 AND doc_id = $2")
      .bind(ws_a)
      .bind(runbook_a_id)
      .fetch_one(&pool)
      .await
      .expect("graph index state");
  assert_eq!(graph_state, "stale");
  let broadcast_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM outbox_events WHERE event_type = 'workspace_doc_broadcast' AND payload->>'workspaceId' = $1",
  )
  .bind(ws_a.to_string())
  .fetch_one(&pool)
  .await
  .expect("broadcast outbox");
  assert!(broadcast_count >= 1, "Mode a must emit workspace_doc_broadcast outbox");

  // Subtest A2: placement = Direct with existing root overview -> non-overwrite guard skips root overview.
  let mode_a2_import_id = stage_okf_upload(
    service.as_ref(),
    actor,
    mode_a_zip,
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(ws_a),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::Direct,
    },
  )
  .await;
  run_preview(service.as_ref(), actor, mode_a2_import_id).await;
  let a2_preview = service
    .operator_status(mode_a2_import_id)
    .await
    .expect("a2 preview")
    .preview
    .expect("a2 preview json");
  assert_eq!(
    a2_preview["targetPlan"]["okf"]["targetOverviewPreservedExisting"],
    serde_json::json!(true),
    "Direct placement must preserve existing root overview"
  );
  service
    .queue_apply(actor, mode_a2_import_id)
    .await
    .expect("queue a2 apply");
  let applied_a2 = service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: mode_a2_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("run a2 apply");
  assert_eq!(applied_a2.status, WorkspaceImportStatus::Succeeded, "{applied_a2:?}");
  let live_root_ov: Uuid = sqlx::query_scalar(
    "SELECT doc_id FROM workspace_overview_documents WHERE workspace_id = $1 AND folder_id IS NULL AND folder_deleted_at IS NULL",
  )
  .bind(ws_a)
  .fetch_one(&pool)
  .await
  .expect("root overview still intact");
  assert_eq!(
    live_root_ov, existing_root_overview_id,
    "Direct placement must never overwrite an existing root overview"
  );

  cleanup_okf_case(
    &pool,
    &[mode_c_import_id, mode_a1_import_id, mode_a2_import_id],
    &[actor],
    &[ws_c, ws_a],
  )
  .await;
}

#[tokio::test]
async fn okf_mode_a_enforces_acl_quota_and_atomic_rollback_with_blob_cleanup() {
  use myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions;
  use myoxus_domain::workspace_import::{WorkspaceImportPlacementMode, WorkspaceImportTargetMode};
  use myoxus_workspace_import::WorkspaceImportFormat;

  let pool = setup_pool().await;
  let owner = create_user(&pool, "okf_owner").await;
  let reader = create_user(&pool, "okf_reader").await;
  let ws = create_workspace(&pool, owner).await;

  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status) VALUES ($1, $2, 'Reader', 'Accepted')",
  )
  .bind(ws)
  .bind(reader)
  .execute(&pool)
  .await
  .expect("add reader membership");

  // 1. Reader is rejected up front on Mode (a) upload creation (ACL).
  let (normal_service, _normal_storage) = build_okf_service(&pool, 512);
  let denied = normal_service
    .create_upload_with_options(
      reader,
      CreateWorkspaceImportUploadOptions {
        selected_format: Some(WorkspaceImportFormat::OkfBundle),
        target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
        target_workspace_id: Some(ws),
        target_folder_id: None,
        placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      },
    )
    .await;
  assert!(
    matches!(denied, Err(AuthError::ActionForbidden)),
    "Reader must be denied Mode (a) OKF upload creation: {denied:?}"
  );

  // 2. Quota failure during single-TX Mode (a) commit rolls back ALL SQL writes
  //    AND compensates (deletes) every pre-uploaded uncommitted blob object.
  let (zero_quota_service, zero_quota_storage) = build_okf_service(&pool, 0);
  // Set a 1-byte workspace storage quota so the 67-byte PNG asset exceeds quota.
  sqlx::query("UPDATE workspaces SET storage_quota_bytes = 1 WHERE id = $1")
    .bind(ws)
    .execute(&pool)
    .await
    .expect("set 1-byte workspace quota");
  let zip_bytes = pack_zip(&build_okf_bundle_entries(None));
  let quota_import_id = stage_okf_upload(
    zero_quota_service.as_ref(),
    owner,
    zip_bytes.clone(),
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(ws),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  run_preview(zero_quota_service.as_ref(), owner, quota_import_id).await;
  zero_quota_service
    .queue_apply(owner, quota_import_id)
    .await
    .expect("queue quota apply");
  let quota_result = zero_quota_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: quota_import_id,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("quota failure projects terminal status");
  assert_eq!(quota_result.status, WorkspaceImportStatus::Failed, "{quota_result:?}");

  // Verify 0 docs, 0 overviews, 0 blobs committed in PostgreSQL AND 0 leaked blob files in storage root!
  let leaked_docs: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM docs WHERE workspace_id = $1 AND NOT is_workspace_root AND doc_kind <> 'system'",
  )
  .bind(ws)
  .fetch_one(&pool)
  .await
  .expect("count docs after quota rollback");
  assert_eq!(leaked_docs, 0, "quota failure must roll back all docs atomically");
  let leaked_blobs: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs WHERE workspace_id = $1")
    .bind(ws)
    .fetch_one(&pool)
    .await
    .expect("count blobs after quota rollback");
  assert_eq!(leaked_blobs, 0, "quota failure must not publish any blob rows");
  let ws_blob_dir = zero_quota_storage.path().join(ws.to_string());
  let remaining_blob_files = if ws_blob_dir.exists() {
    std::fs::read_dir(&ws_blob_dir).expect("read ws blob dir").count()
  } else {
    0
  };
  assert_eq!(
    remaining_blob_files, 0,
    "compensation must delete every pre-uploaded uncommitted blob object after TX rollback"
  );
  let pending_comp: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM workspace_import_compensations WHERE import_id = $1 AND completed_at IS NULL",
  )
  .bind(quota_import_id)
  .fetch_one(&pool)
  .await
  .expect("pending compensations");
  assert_eq!(pending_comp, 0, "all asset compensations must be completed");

  // 3. Doc-only OKF bundle (zero assets) must ALSO enforce workspace storage
  //    quota against Yjs document payload bytes.
  let doc_only_zip = pack_zip(&[
    (
      "index.md".to_string(),
      b"---\nokf_version: \"0.3\"\ndescription: \"Doc-only quota check\"\n---\n\n# Doc Only\n".to_vec(),
    ),
    (
      "note.md".to_string(),
      b"---\ntitle: \"Quota Note\"\ntype: concept\nstatus: active\n---\n\n# Quota Note\n\nBody exceeding 1 byte quota.\n"
        .to_vec(),
    ),
  ]);
  let doc_quota_import_id = stage_okf_upload(
    zero_quota_service.as_ref(),
    owner,
    doc_only_zip.clone(),
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(ws),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  run_preview(zero_quota_service.as_ref(), owner, doc_quota_import_id).await;
  zero_quota_service
    .queue_apply(owner, doc_quota_import_id)
    .await
    .expect("queue doc-only quota apply");
  let doc_quota_result = zero_quota_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: doc_quota_import_id,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("doc-only quota failure projects terminal status");
  assert_eq!(
    doc_quota_result.status,
    WorkspaceImportStatus::Failed,
    "doc-only OKF bundle exceeding storage quota must fail: {doc_quota_result:?}"
  );

  // 4. Disabled users must be denied Mode (a) upload/commit even if their
  //    workspace_effective_roles row still grants Owner.
  let disabled_owner = create_user(&pool, "okf_disabled_owner").await;
  sqlx::query(
    "INSERT INTO workspace_memberships (workspace_id, user_id, role, status) VALUES ($1, $2, 'Owner', 'Accepted')",
  )
  .bind(ws)
  .bind(disabled_owner)
  .execute(&pool)
  .await
  .expect("add disabled owner membership");
  sqlx::query("UPDATE users SET status = 'disabled' WHERE id = $1")
    .bind(disabled_owner)
    .execute(&pool)
    .await
    .expect("disable user");
  let disabled_denied = normal_service
    .create_upload_with_options(
      disabled_owner,
      CreateWorkspaceImportUploadOptions {
        selected_format: Some(WorkspaceImportFormat::OkfBundle),
        target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
        target_workspace_id: Some(ws),
        target_folder_id: None,
        placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      },
    )
    .await;
  assert!(
    matches!(disabled_denied, Err(AuthError::ActionForbidden)),
    "disabled user must be denied Mode (a) upload: {disabled_denied:?}"
  );

  // 5. Hard-deleting a target workspace preserves `cleanup_required` rows and
  //    flags `running` rows with `cancel_requested = true` (passing the CHECK
  //    constraint) so uncommitted blob compensation still finishes cleanly.
  let disposable_ws = create_workspace(&pool, owner).await;
  let cleanup_import_id = stage_okf_upload(
    normal_service.as_ref(),
    owner,
    doc_only_zip.clone(),
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(disposable_ws),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  let running_import_id = stage_okf_upload(
    normal_service.as_ref(),
    owner,
    doc_only_zip,
    CreateWorkspaceImportUploadOptions {
      selected_format: Some(WorkspaceImportFormat::OkfBundle),
      target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
      target_workspace_id: Some(disposable_ws),
      target_folder_id: None,
      placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
    },
  )
  .await;
  sqlx::query("UPDATE workspace_imports SET status = 'cleanup_required' WHERE id = $1")
    .bind(cleanup_import_id)
    .execute(&pool)
    .await
    .expect("mark cleanup_required");
  sqlx::query("UPDATE workspace_imports SET status = 'running', cancel_requested = false WHERE id = $1")
    .bind(running_import_id)
    .execute(&pool)
    .await
    .expect("mark running");
  sqlx::query("DELETE FROM workspaces WHERE id = $1")
    .bind(disposable_ws)
    .execute(&pool)
    .await
    .expect("hard-delete disposable target workspace must succeed");
  let (cleanup_status, cleanup_target): (String, Option<Uuid>) =
    sqlx::query_as("SELECT status, target_workspace_id FROM workspace_imports WHERE id = $1")
      .bind(cleanup_import_id)
      .fetch_one(&pool)
      .await
      .expect("cleanup row after workspace delete");
  assert_eq!(cleanup_status, "cleanup_required");
  assert_eq!(cleanup_target, None);
  let (running_status, running_cancel, running_target): (String, bool, Option<Uuid>) =
    sqlx::query_as("SELECT status, cancel_requested, target_workspace_id FROM workspace_imports WHERE id = $1")
      .bind(running_import_id)
      .fetch_one(&pool)
      .await
      .expect("running row after workspace delete");
  assert_eq!(running_status, "running");
  assert!(running_cancel);
  assert_eq!(running_target, None);

  // Operator retry_cleanup must still queue and run cleanup after `target_workspace_id` is NULL.
  let retried_cleanup = normal_service
    .retry_cleanup(cleanup_import_id)
    .await
    .expect("retry_cleanup must succeed after target workspace deletion");
  assert_eq!(retried_cleanup.status, WorkspaceImportStatus::Queued);
  assert_eq!(
    retried_cleanup.queued_operation,
    Some(WorkspaceImportOperation::Cleanup)
  );
  let finished_cleanup = normal_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: cleanup_import_id,
      actor_id: owner,
      operation: WorkspaceImportOperation::Cleanup,
    })
    .await
    .expect("cleanup worker must finish after target workspace deletion");
  assert_eq!(finished_cleanup.status, WorkspaceImportStatus::Failed);

  cleanup_okf_case(
    &pool,
    &[
      quota_import_id,
      doc_quota_import_id,
      cleanup_import_id,
      running_import_id,
    ],
    &[owner, reader, disabled_owner],
    &[ws],
  )
  .await;
}

#[tokio::test]
async fn apply_rejects_blocked_mime_and_malicious_svg_with_clean_rollback_across_new_and_existing_modes() {
  use myoxus_application::mime_policy::{MimePolicyConfig, MimeValidationMode};
  use myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions;
  use myoxus_domain::workspace_import::{WorkspaceImportPlacementMode, WorkspaceImportTargetMode};

  let pool = setup_pool().await;
  let owner = create_user(&pool, "workspace_import_mime_svg_guard").await;
  let existing_ws = create_workspace(&pool, owner).await;

  let strict_no_png = MimePolicyConfig {
    allowlist: vec!["image/svg+xml".to_string()],
    blocklist: vec!["image/png".to_string()],
    mode: MimeValidationMode::Strict,
  };
  let warn_allow_all = MimePolicyConfig {
    allowlist: Vec::new(),
    blocklist: Vec::new(),
    mode: MimeValidationMode::Warn,
  };
  let (strict_service, _strict_root) = build_okf_service_with_mime_policy(&pool, 100, strict_no_png);
  let (warn_service, _warn_root) = build_okf_service_with_mime_policy(&pool, 100, warn_allow_all);

  // 1. New-workspace OKF apply with strict MIME policy blocking `image/png` fails closed & compensates.
  let blocked_mime_zip = pack_zip(&build_okf_bundle_entries(None));
  let import_new_mime = stage_bytes(
    strict_service.as_ref(),
    owner,
    blocked_mime_zip.clone(),
    Some(myoxus_workspace_import::WorkspaceImportFormat::OkfBundle),
  )
  .await;
  run_preview(strict_service.as_ref(), owner, import_new_mime).await;
  strict_service
    .queue_apply(owner, import_new_mime)
    .await
    .expect("queue new-ws strict mime apply");
  let res_new_mime = strict_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: import_new_mime,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("new-ws strict mime apply returns failed record");
  assert_eq!(res_new_mime.status, WorkspaceImportStatus::Failed);
  assert_eq!(res_new_mime.target_workspace_id, None);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE owner_user_id = $1")
      .bind(owner)
      .fetch_one(&pool)
      .await
      .expect("owner workspace count after new-ws mime denial"),
    1,
    "failed new-workspace import must compensate hidden workspace cleanly"
  );

  // 2. Existing-workspace Mode (a) OKF apply with strict MIME policy blocking `image/png` fails closed & leaves zero blobs/docs.
  let upload_existing_mime = strict_service
    .create_upload_with_options(
      owner,
      CreateWorkspaceImportUploadOptions {
        selected_format: Some(myoxus_workspace_import::WorkspaceImportFormat::OkfBundle),
        target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
        target_workspace_id: Some(existing_ws),
        target_folder_id: None,
        placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      },
    )
    .await
    .expect("create existing-ws strict mime upload");
  let hash_mime = hex::encode(Sha256::digest(&blocked_mime_zip));
  let blocked_mime_len = blocked_mime_zip.len() as i64;
  strict_service
    .upload_part(
      owner,
      upload_existing_mime.import_id,
      1,
      &hash_mime,
      Bytes::from(blocked_mime_zip),
    )
    .await
    .expect("upload existing-ws strict mime part");
  strict_service
    .complete_upload(owner, upload_existing_mime.import_id, blocked_mime_len, &hash_mime)
    .await
    .expect("complete existing-ws strict mime upload");
  run_preview(strict_service.as_ref(), owner, upload_existing_mime.import_id).await;
  strict_service
    .queue_apply(owner, upload_existing_mime.import_id)
    .await
    .expect("queue existing-ws strict mime apply");
  let res_existing_mime = strict_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: upload_existing_mime.import_id,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("existing-ws strict mime apply returns failed record");
  assert_eq!(res_existing_mime.status, WorkspaceImportStatus::Failed);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM blobs WHERE workspace_id = $1")
      .bind(existing_ws)
      .fetch_one(&pool)
      .await
      .expect("existing workspace blobs after mime denial"),
    0
  );

  // 3. Malicious SVG (nested `data:image/svg+xml` bomb) fails closed EVEN under Warn mode
  // across BOTH new-workspace and existing-workspace Mode (a) apply paths.
  let mut bad_svg_entries = build_okf_bundle_entries(None);
  bad_svg_entries.retain(|(name, _)| name != "assets/diagram.png");
  for (name, bytes) in &mut bad_svg_entries {
    if name == "ops/runbook.md" {
      let text = String::from_utf8(bytes.clone())
        .unwrap()
        .replace("diagram.png", "bomb.svg");
      *bytes = text.into_bytes();
    }
  }
  bad_svg_entries.push((
    "assets/bomb.svg".to_string(),
    br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="/></svg>"#
      .to_vec(),
  ));
  let bad_svg_zip = pack_zip(&bad_svg_entries);

  let import_new_svg = stage_bytes(
    warn_service.as_ref(),
    owner,
    bad_svg_zip.clone(),
    Some(myoxus_workspace_import::WorkspaceImportFormat::OkfBundle),
  )
  .await;
  run_preview(warn_service.as_ref(), owner, import_new_svg).await;
  warn_service
    .queue_apply(owner, import_new_svg)
    .await
    .expect("queue new-ws bad svg apply");
  let res_new_svg = warn_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: import_new_svg,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("new-ws bad svg apply returns failed record");
  assert_eq!(res_new_svg.status, WorkspaceImportStatus::Failed);

  let upload_existing_svg = warn_service
    .create_upload_with_options(
      owner,
      CreateWorkspaceImportUploadOptions {
        selected_format: Some(myoxus_workspace_import::WorkspaceImportFormat::OkfBundle),
        target_mode: WorkspaceImportTargetMode::ExistingWorkspace,
        target_workspace_id: Some(existing_ws),
        target_folder_id: None,
        placement_mode: WorkspaceImportPlacementMode::NewSubfolder,
      },
    )
    .await
    .expect("create existing-ws bad svg upload");
  let bad_svg_hash = hex::encode(Sha256::digest(&bad_svg_zip));
  let bad_svg_len = bad_svg_zip.len() as i64;
  warn_service
    .upload_part(
      owner,
      upload_existing_svg.import_id,
      1,
      &bad_svg_hash,
      Bytes::from(bad_svg_zip),
    )
    .await
    .expect("upload existing-ws bad svg part");
  warn_service
    .complete_upload(owner, upload_existing_svg.import_id, bad_svg_len, &bad_svg_hash)
    .await
    .expect("complete existing-ws bad svg upload");
  run_preview(warn_service.as_ref(), owner, upload_existing_svg.import_id).await;
  warn_service
    .queue_apply(owner, upload_existing_svg.import_id)
    .await
    .expect("queue existing-ws bad svg apply");
  let res_existing_svg = warn_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: upload_existing_svg.import_id,
      actor_id: owner,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("existing-ws bad svg apply returns failed record");
  assert_eq!(res_existing_svg.status, WorkspaceImportStatus::Failed);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE owner_user_id = $1")
      .bind(owner)
      .fetch_one(&pool)
      .await
      .expect("owner workspace count after all denials"),
    1
  );
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM blobs WHERE workspace_id = $1")
      .bind(existing_ws)
      .fetch_one(&pool)
      .await
      .expect("existing workspace blobs after svg denial"),
    0
  );

  cleanup_okf_case(
    &pool,
    &[
      import_new_mime,
      upload_existing_mime.import_id,
      import_new_svg,
      upload_existing_svg.import_id,
    ],
    &[owner],
    &[existing_ws],
  )
  .await;
}

/// Build an import service with `DocumentGraphService` hooked onto `DocService`
/// and a `SearchService` sharing the same PostgreSQL pool so integration tests
/// verify persisted Document Graph edges and full-text search hits end to end.
async fn build_notion_integration_harness(
  pool: &PgPool,
) -> (
  TestImportService,
  Arc<myoxus_application::document_graph::DocumentGraphService>,
  Arc<myoxus_application::search::SearchIndexerService>,
  DocService,
  Arc<PgDatabaseRepository>,
) {
  build_integration_harness_with_mime_policy(pool, default_test_mime_policy()).await
}

async fn build_integration_harness_with_mime_policy(
  pool: &PgPool,
  mime_policy: myoxus_application::mime_policy::MimePolicyConfig,
) -> (
  TestImportService,
  Arc<myoxus_application::document_graph::DocumentGraphService>,
  Arc<myoxus_application::search::SearchIndexerService>,
  DocService,
  Arc<PgDatabaseRepository>,
) {
  let storage_root = tempfile::tempdir().expect("notion import storage root");
  let storage: Arc<dyn BlobStoragePort> = Arc::new(
    StorageAdapter::new_fs(storage_root.path().to_str().expect("UTF-8 storage path")).expect("storage adapter"),
  );
  let auth_store = Arc::new(SqlxAuthStore::from_pool(pool.clone()));
  let permissions = Arc::new(PermissionService::new(auth_store));
  let documents = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));
  let catalog = Arc::new(
    myoxus_infrastructure::database_templates::load_database_template_catalog(
      &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../templates/databases"),
    )
    .expect("database catalog fixture"),
  );
  let database_repository = Arc::new(PgDatabaseRepository::new(pool.clone(), catalog.clone()));
  let workspace_store = Arc::new(SqlxWorkspaceStore::new(pool.clone(), catalog.clone()));
  let queue = Arc::new(RecordingQueue::default());

  let metadata_repo =
    Arc::new(myoxus_infrastructure::document_metadata::PgDocumentMetadataRepository::new(pool.clone()));
  let metadata_service = Arc::new(myoxus_application::document_metadata::DocumentMetadataService::new(
    metadata_repo,
  ));
  let graph_repo: Arc<dyn myoxus_domain::repositories::DocumentGraphRepository> = Arc::new(
    myoxus_infrastructure::document_graph::PgDocumentGraphRepository::new(pool.clone()),
  );
  let graph_service = Arc::new(myoxus_application::document_graph::DocumentGraphService::new(
    graph_repo,
    Arc::new(documents.clone()),
    permissions.clone(),
    metadata_service,
    Some(database_repository.clone()),
    Some(database_repository.clone()),
    Some(queue.clone()),
    myoxus_application::document_graph::DocumentGraphLimits::default(),
  ));
  documents.set_document_graph_index_hook(graph_service.clone()).await;

  let search_repo = Arc::new(myoxus_infrastructure::search::SqlxSearchRepository::new(pool.clone()));
  let search_service = Arc::new(myoxus_application::search::SearchIndexerService::new(
    queue.clone(),
    search_repo,
    Arc::new(documents.clone()),
  ));

  let databases = Arc::new(DatabaseServices::new(
    database_repository.clone(),
    documents.clone(),
    permissions,
    DatabaseLimits::default(),
    workspace_store.clone(),
    catalog,
    myoxus_application::database::DatabaseServiceDependencies::disabled(),
  ));
  let blobs = Arc::new(BlobService::new(
    Arc::new(SqlxBlobStore::new(pool.clone())),
    storage.clone(),
    "http://localhost:3001".to_string(),
  ));
  let repository: Arc<dyn WorkspaceImportRepository> = Arc::new(PgWorkspaceImportRepository::new(pool.clone()));
  let service = Arc::new(WorkspaceImportService::new(
    repository,
    storage,
    blobs,
    workspace_store,
    documents.clone(),
    databases.import_export.clone(),
    queue.clone(),
    Arc::new(StaticPolicy(WorkspaceImportPolicy {
      limits: WorkspaceImportLimits::default(),
      staging_retention_hours: 24,
      job_timeout_seconds: 120,
      mime_policy,
    })),
  ));

  (
    TestImportService {
      service,
      queue,
      _storage_root: storage_root,
    },
    graph_service,
    search_service,
    documents,
    database_repository,
  )
}

async fn drain_search_and_graph_for_workspace(
  pool: &PgPool,
  workspace_id: Uuid,
  documents: &DocService,
  graph_service: &myoxus_application::document_graph::DocumentGraphService,
  search_service: &myoxus_application::search::SearchIndexerService,
) {
  let doc_rows: Vec<(Uuid, String)> = sqlx::query_as(
    "SELECT id, COALESCE(title, '') FROM docs WHERE workspace_id = $1 AND is_workspace_root = false AND deleted_at IS NULL ORDER BY id",
  )
  .bind(workspace_id)
  .fetch_all(pool)
  .await
  .expect("list imported workspace docs for indexing");

  for (doc_id, title) in doc_rows {
    graph_service
      .reindex_document_now(workspace_id, doc_id)
      .await
      .expect("reindex imported doc into Document Graph");
    let update = documents
      .load_full_doc(workspace_id, doc_id)
      .await
      .expect("load imported doc Yjs state for FTS indexing");
    let plain_text = yjs::extract_text_from_yjs(&update)
      .map(|extracted| extracted.markdown)
      .unwrap_or_default();
    search_service
      .process_payload(myoxus_application::search::SearchIndexJobPayload::Snapshot {
        workspace_id,
        doc_id,
        title,
        plain_text,
      })
      .await
      .expect("index imported doc into search_content");
  }
}

#[tokio::test]
async fn notion_html_workspace_preview_apply_readback_with_organizer_embeds_relations_search_and_graph() {
  use myoxus_domain::database::{
    DatabaseCellValueData, DatabaseDefinitionRepository, DatabaseFieldConfig, DatabaseFieldType, DatabaseViewRepository,
  };
  use myoxus_domain::repositories::PageRequest;

  let pool = setup_pool().await;
  let actor = create_user(&pool, "notion_html_ws_import").await;
  let (harness, graph_service, search_service, documents, db_repo) = build_notion_integration_harness(&pool).await;

  let bytes = std::fs::read(fixture("notion-workspace-html-valid.zip")).expect("read notion html fixture");
  let import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    bytes,
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, import_id).await;

  let preview_record = harness.service.status(actor, import_id).await.expect("preview status");
  let preview_json = preview_record.preview.as_ref().expect("stored preview");
  assert_eq!(preview_json["detectedFormat"], "notion_zip");
  assert_eq!(preview_json["applyAllowed"], true);
  assert_eq!(preview_json["counts"]["documents"], 6);
  assert_eq!(preview_json["counts"]["databases"], 2);
  assert_eq!(preview_json["counts"]["rows"], 4);
  assert_eq!(preview_json["counts"]["assets"], 2);
  let preview_text = preview_json.to_string();
  for secret in [
    "Product Handbook",
    "Architecture Overview",
    "Roadmap Tasks",
    "Teams",
    "diagram.png",
    "spec.pdf",
    "Ship Importer",
  ] {
    assert!(
      !preview_text.contains(secret),
      "persisted Notion preview JSON must redact '{secret}'"
    );
  }

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue apply");
  let applied = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("run apply");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded);
  let workspace_id = applied.target_workspace_id.expect("published workspace id");

  // 1. Verify Organizer folder hierarchy (`Product Handbook` -> `Architecture Overview`).
  let organizer = OrganizerService::new(documents.clone())
    .snapshot(workspace_id)
    .await
    .expect("organizer snapshot");
  let mut flat_nodes = Vec::new();
  organizer_nodes(&organizer.roots, &mut flat_nodes);
  assert!(
    flat_nodes
      .iter()
      .any(|n| n.row.row_type == "folder" && n.row.data == "Product Handbook"),
    "Organizer must preserve nested Notion folder"
  );

  // 2. Verify Product Handbook blocks: callout, foldable toggle, rewritten image blob, native links.
  let handbook_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Product Handbook' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Product Handbook doc");
  let handbook_yjs = documents
    .load_full_doc(workspace_id, handbook_id)
    .await
    .expect("load Product Handbook Yjs");
  let handbook_proj = inspect_imported_editor_projection(&handbook_yjs);
  assert_eq!(handbook_proj.callouts.len(), 2, "expected callout + foldable toggle");
  assert!(
    handbook_proj.callouts.iter().any(|(_, _, _, foldable, _)| !foldable),
    "expected standard callout"
  );
  assert!(
    handbook_proj
      .callouts
      .iter()
      .any(|(_, title, _, foldable, default_open)| *foldable && !*default_open && title == "Release Checklist"),
    "expected foldable Release Checklist toggle"
  );
  assert_eq!(handbook_proj.images, 1, "expected rewritten diagram.png image");
  let diagram_blob_key = &handbook_proj.image_sources[0];
  let blob_count: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
    .bind(workspace_id)
    .bind(diagram_blob_key)
    .fetch_one(&pool)
    .await
    .expect("diagram blob lookup");
  assert_eq!(
    blob_count, 1,
    "image sourceId must resolve to an uploaded workspace blob"
  );

  // 3. Verify reference-only `myoxus:database` embeds in host pages and real cross-DB relations.
  let dbs = db_repo
    .list_databases(
      workspace_id,
      PageRequest { offset: 0, limit: 20 },
      myoxus_domain::database::DatabaseInventoryFilter::default(),
    )
    .await
    .expect("list imported databases");
  assert_eq!(dbs.len(), 2, "expected Teams and Roadmap Tasks databases");
  let teams_summary = dbs.iter().find(|d| d.title == "Teams").expect("Teams DB");
  let roadmap_summary = dbs
    .iter()
    .find(|d| d.title == "Roadmap Tasks")
    .expect("Roadmap Tasks DB");

  for (host_title, expected_db_id) in [("Teams", teams_summary.id), ("Roadmap Tasks", roadmap_summary.id)] {
    let host_doc_id: Uuid =
      sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND title = $2 AND doc_kind = 'content'")
        .bind(workspace_id)
        .bind(host_title)
        .fetch_one(&pool)
        .await
        .expect("database host page");
    let host_yjs = documents
      .load_full_doc(workspace_id, host_doc_id)
      .await
      .expect("load host page");
    let proj = inspect_imported_editor_projection(&host_yjs);
    assert_eq!(
      proj.database_references, 1,
      "{host_title} host page must contain 1 reference-only myoxus:database block"
    );
    let embedded_blocks = yjs::extract_legacy_database_blocks(&host_yjs).expect("extract database blocks");
    assert_eq!(embedded_blocks.len(), 1);
    assert!(embedded_blocks[0].is_reference_only());
    assert_eq!(
      embedded_blocks[0].server_database_id.as_deref(),
      Some(expected_db_id.to_string().as_str()),
      "{host_title} embed must point at its exact target database_id"
    );
    assert!(
      embedded_blocks[0].server_view_id.is_some(),
      "{host_title} embed must carry its default Table view_id"
    );
  }

  let roadmap_rec = db_repo
    .get_database(roadmap_summary.id)
    .await
    .expect("get roadmap db")
    .expect("roadmap record");
  let team_field = roadmap_rec
    .fields
    .iter()
    .find(|f| f.name == "Team")
    .expect("Roadmap Tasks Team field");
  assert_eq!(team_field.field_type, DatabaseFieldType::Relation);
  assert!(
    matches!(&team_field.config, DatabaseFieldConfig::Relation(cfg) if cfg.target_database_id == teams_summary.id),
    "Roadmap Tasks.Team must target Teams database"
  );

  let teams_rows = db_repo
    .list_rows(teams_summary.id, PageRequest { offset: 0, limit: 20 })
    .await
    .expect("list teams rows");
  let platform_row = teams_rows
    .iter()
    .find(|r| r.row.title == "Platform")
    .expect("Platform row");
  assert!(platform_row.row.owns_content_doc);
  assert!(platform_row.row.content_document_id.is_some());

  let roadmap_rows = db_repo
    .list_rows(roadmap_summary.id, PageRequest { offset: 0, limit: 20 })
    .await
    .expect("list roadmap rows");
  let ship_row = roadmap_rows
    .iter()
    .find(|r| r.row.title == "Ship Importer")
    .expect("Ship Importer row");
  assert!(ship_row.row.owns_content_doc);
  let ship_doc_id = ship_row.row.content_document_id.expect("Ship Importer row doc");
  let ship_doc_kind: String = sqlx::query_scalar("SELECT doc_kind FROM docs WHERE id = $1")
    .bind(ship_doc_id)
    .fetch_one(&pool)
    .await
    .expect("Ship Importer doc kind");
  assert_eq!(ship_doc_kind, "database_row");

  // Cross-DB relation cell & relation edge index point to Teams.Platform!
  let rel_cell = ship_row
    .cells
    .iter()
    .find(|c| c.field_id == team_field.id)
    .expect("Team relation cell on Ship Importer");
  assert_eq!(
    rel_cell.value,
    DatabaseCellValueData::Relation(vec![platform_row.row.id])
  );
  let edge_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM workspace_database_relation_edges WHERE source_database_id = $1 AND source_row_id = $2 AND target_database_id = $3 AND target_row_id = $4",
  )
  .bind(roadmap_summary.id)
  .bind(ship_row.row.id)
  .bind(teams_summary.id)
  .bind(platform_row.row.id)
  .fetch_one(&pool)
  .await
  .expect("relation edge query");
  assert_eq!(edge_count, 1, "cross-DB relation edge must be persisted in index");

  // Files cell on Ship Importer points to uploaded `spec.pdf` workspace blob!
  let files_field = roadmap_rec
    .fields
    .iter()
    .find(|f| f.field_type == DatabaseFieldType::Files)
    .expect("Files field");
  let files_cell = ship_row
    .cells
    .iter()
    .find(|c| c.field_id == files_field.id)
    .expect("Files cell");
  let DatabaseCellValueData::Files(files_val) = &files_cell.value else {
    panic!("expected Files value");
  };
  assert_eq!(files_val.files.len(), 1);
  let spec_blob_exists: i64 = sqlx::query_scalar("SELECT count(*) FROM blobs WHERE workspace_id = $1 AND key = $2")
    .bind(workspace_id)
    .bind(&files_val.files[0].blob_key)
    .fetch_one(&pool)
    .await
    .expect("spec.pdf blob check");
  assert_eq!(
    spec_blob_exists, 1,
    "Files cell blob_key must point to uploaded spec.pdf blob"
  );

  // 4. Verify outbox emission, Document Graph edges, and full-text Search hits!
  let outbox_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM outbox_events WHERE event_type = 'workspace_doc_broadcast' AND payload->>'workspaceId' = $1",
  )
  .bind(workspace_id.to_string())
  .fetch_one(&pool)
  .await
  .expect("outbox count");
  assert!(outbox_count >= 6, "expected outbox broadcasts for all imported docs");

  drain_search_and_graph_for_workspace(&pool, workspace_id, &documents, &graph_service, &search_service).await;

  let arch_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Architecture Overview' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Architecture Overview doc");
  let graph_edge_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM document_graph_occurrences WHERE workspace_id = $1 AND source_doc_id = $2 AND target_doc_id = $3",
  )
  .bind(workspace_id)
  .bind(handbook_id)
  .bind(arch_id)
  .fetch_one(&pool)
  .await
  .expect("graph edge Product Handbook -> Architecture Overview");
  assert_eq!(
    graph_edge_count, 1,
    "HTML internal Notion link must materialize as a Document Graph edge"
  );

  let search_hits: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM search_content WHERE workspace_id = $1 AND plain_text ILIKE '%streaming asset bounds%'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("search hit on row body");
  assert_eq!(search_hits, 1, "imported row body text must be searchable via FTS");

  let handbook_search: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM search_content WHERE workspace_id = $1 AND plain_text ILIKE '%synthetic workspace handbook%'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("search hit on standalone page");
  assert_eq!(handbook_search, 1, "imported page text must be searchable via FTS");

  cleanup_okf_case(&pool, &[import_id], &[actor], &[workspace_id]).await;
}

#[tokio::test]
async fn notion_markdown_csv_workspace_preview_apply_readback_with_dedup_csv_links_relations_and_row_bodies() {
  use myoxus_domain::database::{
    DatabaseCellValueData, DatabaseDefinitionRepository, DatabaseFieldConfig, DatabaseFieldType, DatabaseViewRepository,
  };
  use myoxus_domain::repositories::PageRequest;

  let pool = setup_pool().await;
  let actor = create_user(&pool, "notion_md_csv_ws_import").await;
  let (harness, graph_service, search_service, documents, db_repo) = build_notion_integration_harness(&pool).await;

  let bytes =
    std::fs::read(fixture("notion-workspace-markdown-csv-valid.zip")).expect("read notion markdown+csv fixture");
  let import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    bytes,
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, import_id).await;

  let preview_record = harness.service.status(actor, import_id).await.expect("preview status");
  let preview_json = preview_record.preview.as_ref().expect("stored preview");
  assert_eq!(preview_json["detectedFormat"], "notion_zip");
  assert_eq!(preview_json["applyAllowed"], true);
  assert_eq!(preview_json["counts"]["documents"], 6);
  assert_eq!(preview_json["counts"]["databases"], 2);
  assert_eq!(preview_json["counts"]["rows"], 4);
  assert_eq!(preview_json["counts"]["assets"], 1);
  assert_eq!(preview_json["omittedCounts"]["excludedEntries"], 2);

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue apply");
  let applied = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("run apply");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded);
  let workspace_id = applied.target_workspace_id.expect("published workspace id");

  // 1. Verify Organizer folder (`Engineering Wiki`) & image asset rewrite.
  let organizer = OrganizerService::new(documents.clone())
    .snapshot(workspace_id)
    .await
    .expect("organizer snapshot");
  let mut flat_nodes = Vec::new();
  organizer_nodes(&organizer.roots, &mut flat_nodes);
  assert!(
    flat_nodes
      .iter()
      .any(|n| n.row.row_type == "folder" && n.row.data == "Engineering Wiki"),
    "Organizer must preserve Engineering Wiki folder"
  );

  // 2. Verify CSV databases (`Teams` and `Sprint Tracker`) + cross-DB relation `Sprint Tracker.Team -> Teams`.
  let dbs = db_repo
    .list_databases(
      workspace_id,
      PageRequest { offset: 0, limit: 20 },
      myoxus_domain::database::DatabaseInventoryFilter::default(),
    )
    .await
    .expect("list csv databases");
  assert_eq!(dbs.len(), 2);
  let teams_summary = dbs.iter().find(|d| d.title == "Teams").expect("Teams DB");
  let sprint_summary = dbs
    .iter()
    .find(|d| d.title == "Sprint Tracker")
    .expect("Sprint Tracker DB");
  let sprint_rec = db_repo
    .get_database(sprint_summary.id)
    .await
    .expect("get sprint db")
    .expect("sprint record");
  let team_field = sprint_rec
    .fields
    .iter()
    .find(|f| f.name == "Team")
    .expect("Sprint Tracker.Team field");
  assert_eq!(team_field.field_type, DatabaseFieldType::Relation);
  assert!(
    matches!(&team_field.config, DatabaseFieldConfig::Relation(cfg) if cfg.target_database_id == teams_summary.id)
  );

  let teams_rows = db_repo
    .list_rows(teams_summary.id, PageRequest { offset: 0, limit: 20 })
    .await
    .expect("teams rows");
  let core_team_row = teams_rows
    .iter()
    .find(|r| r.row.title == "Core Team")
    .expect("Core Team");
  assert!(core_team_row.row.owns_content_doc);

  let sprint_rows = db_repo
    .list_rows(sprint_summary.id, PageRequest { offset: 0, limit: 20 })
    .await
    .expect("sprint rows");
  let migrate_row = sprint_rows
    .iter()
    .find(|r| r.row.title == "Migrate Docs")
    .expect("Migrate Docs");
  assert!(migrate_row.row.owns_content_doc);
  let rel_cell = migrate_row
    .cells
    .iter()
    .find(|c| c.field_id == team_field.id)
    .expect("Team relation cell");
  assert_eq!(
    rel_cell.value,
    DatabaseCellValueData::Relation(vec![core_team_row.row.id])
  );

  // 3. Verify Document Graph edges including `.csv` database link `[Sprint Tracker](Sprint%20Tracker...csv)`!
  drain_search_and_graph_for_workspace(&pool, workspace_id, &documents, &graph_service, &search_service).await;
  let wiki_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Engineering Wiki' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Engineering Wiki doc");
  let sprint_host_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Sprint Tracker' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Sprint Tracker host page");
  let onboarding_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Onboarding Guide' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Onboarding Guide doc");

  for (label, target) in [("Onboarding Guide", onboarding_id), ("Sprint Tracker", sprint_host_id)] {
    let edges: i64 = sqlx::query_scalar(
      "SELECT count(*) FROM document_graph_occurrences WHERE workspace_id = $1 AND source_doc_id = $2 AND target_doc_id = $3",
    )
    .bind(workspace_id)
    .bind(wiki_id)
    .bind(target)
    .fetch_one(&pool)
    .await
    .expect("graph edge");
    assert_eq!(edges, 1, "Engineering Wiki must link to {label} in Document Graph");
  }

  let row_search_hits: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM search_content WHERE workspace_id = $1 AND plain_text ILIKE '%Verify preview counts%'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("row body search hit");
  assert_eq!(row_search_hits, 1, "Markdown row body must be searchable");

  cleanup_okf_case(&pool, &[import_id], &[actor], &[workspace_id]).await;
}

#[tokio::test]
async fn notion_cyclic_cross_db_relations_multi_db_people_tags_and_full_rollback_compensation() {
  use myoxus_domain::database::{
    DatabaseCellValueData, DatabaseDefinitionRepository, DatabaseFieldConfig, DatabaseFieldType, DatabaseViewConfig,
    DatabaseViewRepository,
  };
  use myoxus_domain::repositories::PageRequest;

  let pool = setup_pool().await;
  let actor = create_user(&pool, "Alex Reviewer").await;
  let (harness, _graph_service, _search_service, _documents, db_repo) = build_notion_integration_harness(&pool).await;

  // Build synthetic Notion HTML ZIP with cyclic A <-> B (`Projects <-> Tasks`)
  // cross-DB relations, People columns on BOTH DBs naming `Alex Reviewer`,
  // shared `Tags` columns, row bodies, and an asset.
  let projects_html = r#"<!doctype html><html><head><meta charset="utf-8"><title>Projects</title></head><body>
<article class="page sans"><div class="page-body">
<table class="collection-content"><thead><tr>
<th data-property-name="Name" data-property-type="title">Name</th>
<th data-property-name="Tasks" data-property-type="relation">Tasks</th>
<th data-property-name="Owner" data-property-type="person">Owner</th>
<th data-property-name="Tags" data-property-type="multi_select">Tags</th>
</tr></thead><tbody>
<tr>
<td><a href="Projects/Atlas%20aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html">Atlas</a></td>
<td><a href="Tasks/Build%20Engine%20bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.html">Build Engine</a></td>
<td>Alex Reviewer</td>
<td>core, v1</td>
</tr>
</tbody></table></div></article></body></html>"#;

  let tasks_html = r#"<!doctype html><html><head><meta charset="utf-8"><title>Tasks</title></head><body>
<article class="page sans"><div class="page-body">
<table class="collection-content"><thead><tr>
<th data-property-name="Name" data-property-type="title">Name</th>
<th data-property-name="Project" data-property-type="relation">Project</th>
<th data-property-name="Assignee" data-property-type="person">Assignee</th>
<th data-property-name="Tags" data-property-type="multi_select">Tags</th>
</tr></thead><tbody>
<tr>
<td><a href="Tasks/Build%20Engine%20bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.html">Build Engine</a></td>
<td><a href="Projects/Atlas%20aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html">Atlas</a></td>
<td>Alex Reviewer</td>
<td><span class="selected-value">core</span></td>
</tr>
</tbody></table></div></article></body></html>"#;

  let atlas_row_html = r#"<!doctype html><html><head><meta charset="utf-8"><title>Atlas</title></head><body>
<article class="page sans"><div class="page-body"><p>Atlas project specification.</p></div></article></body></html>"#;
  let task_row_html = r#"<!doctype html><html><head><meta charset="utf-8"><title>Build Engine</title></head><body>
<article class="page sans"><div class="page-body"><p>Engine task checklist.</p></div></article></body></html>"#;

  let cyclic_zip = pack_zip(&[
    (
      "Projects 11111111111111111111111111111111.html".to_string(),
      projects_html.as_bytes().to_vec(),
    ),
    (
      "Tasks 22222222222222222222222222222222.html".to_string(),
      tasks_html.as_bytes().to_vec(),
    ),
    (
      "Projects/Atlas aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa.html".to_string(),
      atlas_row_html.as_bytes().to_vec(),
    ),
    (
      "Tasks/Build Engine bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb.html".to_string(),
      task_row_html.as_bytes().to_vec(),
    ),
    (
      "assets/logo.png".to_string(),
      b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR\x00\x00\x00\x01\x00\x00\x00\x01\x08\x06\x00\x00\x00\x1f\x15\xc4\x89\x00\x00\x00\nIDATx\x9cc\x00\x01\x00\x00\x05\x00\x01\r\n-\xb4\x00\x00\x00\x00IEND\xaeB`\x82".to_vec(),
    ),
  ]);

  // Part A: Successful Preview -> Apply -> Readback of cyclic A <-> B relations & multi-DB People!
  let ok_import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    cyclic_zip.clone(),
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, ok_import_id).await;
  harness
    .service
    .queue_apply(actor, ok_import_id)
    .await
    .expect("queue cyclic apply");
  let applied = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: ok_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("apply cyclic notion zip");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded);
  let workspace_id = applied.target_workspace_id.expect("published workspace");

  let dbs = db_repo
    .list_databases(
      workspace_id,
      PageRequest { offset: 0, limit: 20 },
      myoxus_domain::database::DatabaseInventoryFilter::default(),
    )
    .await
    .expect("list cyclic databases");
  assert_eq!(dbs.len(), 2);
  let projects_db = db_repo
    .get_database(dbs.iter().find(|d| d.title == "Projects").unwrap().id)
    .await
    .unwrap()
    .unwrap();
  let tasks_db = db_repo
    .get_database(dbs.iter().find(|d| d.title == "Tasks").unwrap().id)
    .await
    .unwrap()
    .unwrap();

  let proj_tasks_field = projects_db
    .fields
    .iter()
    .find(|f| f.name == "Tasks")
    .expect("Projects.Tasks");
  let task_proj_field = tasks_db
    .fields
    .iter()
    .find(|f| f.name == "Project")
    .expect("Tasks.Project");
  assert_eq!(proj_tasks_field.field_type, DatabaseFieldType::Relation);
  assert_eq!(task_proj_field.field_type, DatabaseFieldType::Relation);
  assert!(matches!(
    &proj_tasks_field.config,
    DatabaseFieldConfig::Relation(cfg) if cfg.target_database_id == tasks_db.database.id
  ));
  assert!(matches!(
    &task_proj_field.config,
    DatabaseFieldConfig::Relation(cfg) if cfg.target_database_id == projects_db.database.id
  ));

  // Verify Table views of BOTH databases include their Pass 2 cross-DB relation fields in column order.
  for (label, db_rec, expected_field_id) in [
    ("Projects", &projects_db, proj_tasks_field.id),
    ("Tasks", &tasks_db, task_proj_field.id),
  ] {
    let DatabaseViewConfig::Table(table_cfg) = &db_rec.views[0].config else {
      panic!("{label} default view must be Table");
    };
    assert_eq!(
      table_cfg.visible_field_ids.get(1).copied(),
      Some(expected_field_id),
      "{label} Table view must preserve cross-DB relation field at original column index 1"
    );
  }

  let proj_rows = db_repo
    .list_rows(projects_db.database.id, PageRequest { offset: 0, limit: 10 })
    .await
    .expect("proj rows");
  let task_rows = db_repo
    .list_rows(tasks_db.database.id, PageRequest { offset: 0, limit: 10 })
    .await
    .expect("task rows");
  let atlas_row = &proj_rows[0];
  let build_row = &task_rows[0];

  // Both cyclic relation directions exist in cells AND in `workspace_database_relation_edges`!
  assert_eq!(
    atlas_row
      .cells
      .iter()
      .find(|c| c.field_id == proj_tasks_field.id)
      .map(|c| &c.value),
    Some(&DatabaseCellValueData::Relation(vec![build_row.row.id]))
  );
  assert_eq!(
    build_row
      .cells
      .iter()
      .find(|c| c.field_id == task_proj_field.id)
      .map(|c| &c.value),
    Some(&DatabaseCellValueData::Relation(vec![atlas_row.row.id]))
  );
  let cyclic_edges: i64 =
    sqlx::query_scalar("SELECT count(*) FROM workspace_database_relation_edges WHERE source_database_id IN ($1, $2)")
      .bind(projects_db.database.id)
      .bind(tasks_db.database.id)
      .fetch_one(&pool)
      .await
      .expect("cyclic relation edges");
  assert_eq!(cyclic_edges, 2, "both A->B and B->A relation index edges must persist");

  // Generalized post-publish People resolution resolved BOTH databases!
  let owner_field = projects_db
    .fields
    .iter()
    .find(|f| f.name == "Owner")
    .expect("Owner field");
  let assignee_field = tasks_db
    .fields
    .iter()
    .find(|f| f.name == "Assignee")
    .expect("Assignee field");
  assert_eq!(
    atlas_row
      .cells
      .iter()
      .find(|c| c.field_id == owner_field.id)
      .map(|c| &c.value),
    Some(&DatabaseCellValueData::Users(vec![actor])),
    "Projects.Owner People column must resolve to workspace owner"
  );
  assert_eq!(
    build_row
      .cells
      .iter()
      .find(|c| c.field_id == assignee_field.id)
      .map(|c| &c.value),
    Some(&DatabaseCellValueData::Users(vec![actor])),
    "Tasks.Assignee People column in secondary DB must ALSO resolve to workspace owner"
  );

  // Deduplicated fresh-workspace Tags created cleanly across both DBs (`core`, `v1`).
  let tag_count: i64 = sqlx::query_scalar("SELECT count(*) FROM workspace_tags WHERE workspace_id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("workspace tag count");
  assert_eq!(tag_count, 2, "shared 'core' tag must deduplicate across both DBs");

  // Part B: Full rollback compensation on injected failure AFTER Pass 1 + Pass 2 cyclic relations!
  let fail_import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    cyclic_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, fail_import_id).await;
  let failed_target_ws = harness
    .service
    .operator_status(fail_import_id)
    .await
    .expect("fail preview status")
    .preview
    .as_ref()
    .and_then(|preview| preview["targetPlan"]["workspaceId"].as_str())
    .map(|id| Uuid::parse_str(id).expect("planned ws uuid"))
    .expect("planned ws id");

  harness
    .service
    .queue_apply(actor, fail_import_id)
    .await
    .expect("queue fail apply");
  install_apply_failure_trigger(&pool, fail_import_id, "NEW.status = 'succeeded'").await;

  let err = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: fail_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect_err("injected publication failure must fail worker");
  assert!(matches!(err, AuthError::Storage(_)));
  remove_apply_failure_trigger(&pool).await;

  let terminal = harness
    .service
    .finalize_retry_exhaustion(fail_import_id)
    .await
    .expect("compensate cyclic Notion import");
  assert_eq!(terminal.status, WorkspaceImportStatus::Failed);

  for (label, query) in [
    ("workspaces", "SELECT count(*) FROM workspaces WHERE id = $1"),
    (
      "docs (pages + database_row)",
      "SELECT count(*) FROM docs WHERE workspace_id = $1",
    ),
    (
      "databases",
      "SELECT count(*) FROM workspace_databases WHERE workspace_id = $1",
    ),
    ("blobs", "SELECT count(*) FROM blobs WHERE workspace_id = $1"),
    (
      "workspace tags",
      "SELECT count(*) FROM workspace_tags WHERE workspace_id = $1",
    ),
  ] {
    assert_eq!(
      sqlx::query_scalar::<_, i64>(query)
        .bind(failed_target_ws)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|e| panic!("verify {label} zero: {e}")),
      0,
      "rollback compensation leaked {label} for cyclic Notion import"
    );
  }
  assert!(
    PgWorkspaceImportRepository::new(pool.clone())
      .pending_compensations(fail_import_id)
      .await
      .expect("pending compensations")
      .is_empty(),
    "all cyclic Notion compensations must complete cleanly"
  );

  // Part C: NotionZip live MIME-policy denial (using the committed ELF64
  // `invalid/blocked-mime-asset.zip` security fixture) & malicious-SVG fail-closed rollback!
  let strict_default_allowlist = myoxus_application::mime_policy::MimePolicyConfig {
    allowlist: vec![
      "image/png".to_string(),
      "image/svg+xml".to_string(),
      "application/pdf".to_string(),
    ],
    blocklist: vec!["application/x-executable".to_string()],
    mode: myoxus_application::mime_policy::MimeValidationMode::Strict,
  };
  let (strict_service, _strict_root) = build_okf_service_with_mime_policy(&pool, 100, strict_default_allowlist);
  let notion_mime_zip = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/invalid/blocked-mime-asset.zip"),
  )
  .expect("read invalid/blocked-mime-asset.zip");
  let blocked_mime_import = stage_bytes(
    strict_service.as_ref(),
    actor,
    notion_mime_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(strict_service.as_ref(), actor, blocked_mime_import).await;
  strict_service
    .queue_apply(actor, blocked_mime_import)
    .await
    .expect("queue notion mime deny");
  let blocked_mime_res = strict_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: blocked_mime_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("notion mime deny returns failed");
  assert_eq!(blocked_mime_res.status, WorkspaceImportStatus::Failed);
  assert_eq!(blocked_mime_res.target_workspace_id, None);

  let notion_bad_svg_zip = pack_zip(&[
    (
      "Page 22222222222222222222222222222222.html".to_string(),
      b"<!doctype html><html><head><title>Bad SVG</title></head><body><img src=\"assets/bomb.svg\"/></body></html>"
        .to_vec(),
    ),
    (
      "assets/bomb.svg".to_string(),
      br#"<svg xmlns="http://www.w3.org/2000/svg"><image href="data:image/svg+xml;base64,PHN2Zz48L3N2Zz4="/></svg>"#
        .to_vec(),
    ),
  ]);
  let bad_svg_import = stage_bytes(
    harness.service.as_ref(),
    actor,
    notion_bad_svg_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::NotionZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, bad_svg_import).await;
  harness
    .service
    .queue_apply(actor, bad_svg_import)
    .await
    .expect("queue notion bad svg");
  let bad_svg_res = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: bad_svg_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("notion bad svg returns failed");
  assert_eq!(bad_svg_res.status, WorkspaceImportStatus::Failed);
  assert_eq!(bad_svg_res.target_workspace_id, None);
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE owner_user_id = $1")
      .bind(actor)
      .fetch_one(&pool)
      .await
      .expect("only the single succeeded workspace should remain"),
    1
  );

  cleanup_okf_case(
    &pool,
    &[ok_import_id, fail_import_id, blocked_mime_import, bad_svg_import],
    &[actor],
    &[workspace_id, failed_target_ws],
  )
  .await;
}

fn inspect_confluence_blocks(
  yjs_bytes: &[u8],
) -> (
  std::collections::HashSet<String>,
  Vec<(String, Option<f64>)>,
  Vec<String>,
) {
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(yjs_bytes).expect("decode confluence yjs"))
    .expect("apply confluence yjs");
  let txn = doc.transact();
  let blocks = txn.get_map("blocks").expect("blocks map");
  let mut flavours = std::collections::HashSet::new();
  let mut attachments = Vec::new();
  let mut images = Vec::new();
  for (_, value) in blocks.iter(&txn) {
    let yrs::Out::YMap(block) = value else {
      continue;
    };
    let Some(yrs::Out::Any(yrs::Any::String(raw_flavour))) = block.get(&txn, "sys:flavour") else {
      continue;
    };
    let flavour = yjs::resolve_flavour(&raw_flavour).to_string();
    if flavour == "myoxus:attachment" {
      let source_id = match block.get(&txn, "prop:sourceId") {
        Some(yrs::Out::Any(yrs::Any::String(s))) => s.to_string(),
        _ => String::new(),
      };
      let size = match block.get(&txn, "prop:size") {
        Some(yrs::Out::Any(yrs::Any::Number(n))) => n.as_f64(),
        Some(yrs::Out::Any(yrs::Any::BigInt(n))) => Some(n as f64),
        _ => None,
      };
      attachments.push((source_id, size));
    } else if flavour == "myoxus:image"
      && let Some(yrs::Out::Any(yrs::Any::String(s))) = block.get(&txn, "prop:sourceId")
    {
      images.push(s.to_string());
    }
    flavours.insert(flavour);
  }
  (flavours, attachments, images)
}

fn inspect_workspace_root_overview(
  root_yjs: &[u8],
) -> (
  Option<String>,
  Option<i64>,
  std::collections::HashMap<String, Option<String>>,
) {
  let doc = Doc::new();
  doc
    .transact_mut()
    .apply_update(Update::decode_v1(root_yjs).expect("decode root yjs"))
    .expect("apply root yjs");
  let txn = doc.transact();
  let meta = txn.get_map("meta").expect("root meta map");
  let root_overview = match meta.get(&txn, "rootOverviewDocId") {
    Some(yrs::Out::Any(yrs::Any::String(id))) => Some(id.to_string()),
    _ => None,
  };
  let version = match meta.get(&txn, "docKindProjectionVersion") {
    Some(yrs::Out::Any(yrs::Any::BigInt(v))) => Some(v),
    Some(yrs::Out::Any(yrs::Any::Number(v))) => v.as_f64().map(|n| n as i64),
    _ => None,
  };
  let mut page_kinds = std::collections::HashMap::new();
  if let Some(yrs::Out::YArray(pages)) = meta.get(&txn, "pages") {
    for item in pages.iter(&txn) {
      if let yrs::Out::YMap(page) = item
        && let Some(yrs::Out::Any(yrs::Any::String(id))) = page.get(&txn, "id")
      {
        let kind = match page.get(&txn, "systemDocKind") {
          Some(yrs::Out::Any(yrs::Any::String(k))) => Some(k.to_string()),
          _ => None,
        };
        page_kinds.insert(id.to_string(), kind);
      }
    }
  }
  (root_overview, version, page_kinds)
}

#[tokio::test]
async fn confluence_html_space_fixture_end_to_end_preview_apply_overview_hierarchy_labels_graph_and_search() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "confluence_html_actor").await;
  let (harness, graph_service, search_service, documents, _db_repo) = build_notion_integration_harness(&pool).await;

  let fixture_bytes = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/confluence-space-html-valid.zip"),
  )
  .expect("read confluence-space-html-valid.zip");

  let import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    fixture_bytes,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, import_id).await;

  let preview_status = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status");
  let preview_json = preview_status.preview.expect("persisted preview JSON");
  assert_eq!(preview_json["detectedFormat"], "confluence_zip");
  assert_eq!(preview_json["sourceRoot"], "single_top_level_directory");
  assert_eq!(preview_json["counts"]["documents"], 4);
  assert_eq!(preview_json["counts"]["assets"], 2);
  assert_eq!(preview_json["omittedCounts"]["comments"], 2);
  assert!(preview_json["applyAllowed"].as_bool().unwrap_or(false));
  // Preview JSON must stay strictly redacted and emit zero spurious label-color diagnostics.
  let preview_str = serde_json::to_string(&preview_json).expect("serialize preview");
  assert!(!preview_str.contains("Engineering Home"));
  assert!(!preview_str.contains("Architecture-Overview_1002.html"));
  assert!(!preview_str.contains("attachments/1002/architecture.png"));
  assert!(!preview_str.contains("MIX_WORKSPACE_IMPORT_LABEL_COLOR_NORMALIZED"));

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue Confluence HTML apply");
  let applied = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("apply Confluence HTML fixture");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded);
  let workspace_id = applied.target_workspace_id.expect("published workspace id");

  // 1. Space homepage materialized as `DocKind::Overview`, bound in `workspace_overview_documents`
  //    with `folder_id IS NULL`, incremented `workspaces.overview_revision`, and projected in root CRDT.
  let overview_doc_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Engineering Home' AND doc_kind = 'overview'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Engineering Home overview doc");

  let bound_overview: Option<Uuid> = sqlx::query_scalar(
    "SELECT doc_id FROM workspace_overview_documents WHERE workspace_id = $1 AND folder_id IS NULL AND folder_deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_optional(&pool)
  .await
  .expect("workspace overview binding");
  assert_eq!(bound_overview, Some(overview_doc_id));

  let overview_rev: i64 = sqlx::query_scalar("SELECT overview_revision FROM workspaces WHERE id = $1")
    .bind(workspace_id)
    .fetch_one(&pool)
    .await
    .expect("overview_revision");
  assert!(
    overview_rev >= 1,
    "overview_revision must increment on homepage binding"
  );

  let root_yjs = documents
    .load_full_doc(workspace_id, workspace_id)
    .await
    .expect("load workspace root CRDT");
  let (root_ov_id, doc_kind_ver, page_kinds) = inspect_workspace_root_overview(&root_yjs);
  assert_eq!(root_ov_id.as_deref(), Some(overview_doc_id.to_string().as_str()));
  assert_eq!(doc_kind_ver, Some(1));
  assert_eq!(
    page_kinds.get(&overview_doc_id.to_string()).and_then(Option::as_deref),
    Some("overview")
  );

  // 2. Organizer folder hierarchy mirrors nested Confluence page tree (`Architecture Overview` -> `Storage Engine`).
  let organizer = myoxus_application::organizer::OrganizerService::new(documents.clone());
  let tree = organizer
    .snapshot(workspace_id)
    .await
    .expect("list Confluence HTML organizer tree");
  assert!(
    tree
      .roots
      .iter()
      .any(|n| n.row.row_type == "folder" && n.row.data == "Architecture Overview" && n.children.len() == 1),
    "Architecture Overview folder must contain Storage Engine child doc: {:?}",
    tree.roots
  );

  // 3. Confluence labels (`architecture`, `handbook`) transferred cleanly via workspace_tags.
  let tag_names: Vec<String> =
    sqlx::query_scalar("SELECT name FROM workspace_tags WHERE workspace_id = $1 ORDER BY name")
      .bind(workspace_id)
      .fetch_all(&pool)
      .await
      .expect("workspace tags");
  assert_eq!(tag_names, vec!["architecture", "handbook"]);
  let assignment_count: i64 =
    sqlx::query_scalar("SELECT count(*) FROM workspace_tag_document_assignments WHERE workspace_id = $1")
      .bind(workspace_id)
      .fetch_one(&pool)
      .await
      .expect("tag assignment count");
  assert_eq!(assignment_count, 4);

  // 4. Deduplicated assets (`architecture.png`, `spec.txt`) uploaded with exact MIME types.
  let blobs: Vec<(String, String)> =
    sqlx::query_as("SELECT key, mime FROM blobs WHERE workspace_id = $1 ORDER BY mime")
      .bind(workspace_id)
      .fetch_all(&pool)
      .await
      .expect("blobs with mime");
  assert_eq!(blobs.len(), 2);
  let blob_mimes: Vec<&str> = blobs.iter().map(|(_, m)| m.as_str()).collect();
  assert_eq!(blob_mimes, vec!["image/png", "text/plain"]);
  let blob_keys: std::collections::HashSet<String> = blobs.into_iter().map(|(k, _)| k).collect();

  // 5. Persisted Yjs blocks preserve macros, TOC, code, tables, callouts, images & attachments.
  let arch_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Architecture Overview' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Architecture Overview doc");
  let storage_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Storage Engine' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Storage Engine doc");

  let arch_yjs = documents
    .load_full_doc(workspace_id, arch_id)
    .await
    .expect("load Architecture Overview Yjs");
  let (arch_flavours, arch_attachments, arch_images) = inspect_confluence_blocks(&arch_yjs);
  for expected in [
    "myoxus:table-of-contents",
    "myoxus:code",
    "myoxus:table",
    "myoxus:image",
    "myoxus:attachment",
  ] {
    assert!(
      arch_flavours.contains(expected),
      "Architecture Overview missing {expected}: {arch_flavours:?}"
    );
  }
  assert_eq!(arch_images.len(), 1);
  assert!(
    blob_keys.contains(&arch_images[0]),
    "image sourceId must exist in blobs"
  );
  assert_eq!(arch_attachments.len(), 1);
  assert!(
    blob_keys.contains(&arch_attachments[0].0),
    "attachment sourceId must exist in blobs"
  );

  let storage_yjs = documents
    .load_full_doc(workspace_id, storage_id)
    .await
    .expect("load Storage Engine Yjs");
  let storage_proj = inspect_imported_editor_projection(&storage_yjs);
  assert!(
    storage_proj.callouts.len() >= 2,
    "Storage Engine must materialize warning + foldable expand callouts: {:?}",
    storage_proj.callouts
  );

  // 6. Document Graph edges & full-text search indexing work on published Confluence docs!
  drain_search_and_graph_for_workspace(&pool, workspace_id, &documents, &graph_service, &search_service).await;

  let home_yjs = documents
    .load_full_doc(workspace_id, overview_doc_id)
    .await
    .expect("load Engineering Home overview Yjs");
  let home_refs = yjs::extract_document_references_from_yjs(&home_yjs).expect("extract overview refs");
  assert!(
    home_refs
      .occurrences
      .iter()
      .any(|occ| occ.raw_target_doc_id == arch_id.to_string()),
    "Engineering Home overview Yjs must carry a native LinkedPage reference to Architecture Overview"
  );

  let storage_to_arch: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM document_graph_occurrences WHERE workspace_id = $1 AND source_doc_id = $2 AND target_doc_id = $3",
  )
  .bind(workspace_id)
  .bind(storage_id)
  .bind(arch_id)
  .fetch_one(&pool)
  .await
  .expect("Storage -> Arch Content graph edge");
  assert_eq!(storage_to_arch, 1);

  let search_hits: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM search_content WHERE workspace_id = $1 AND plain_text ILIKE '%Always verify backups before schema changes%'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Confluence HTML search hit");
  assert_eq!(search_hits, 1);

  cleanup_okf_case(&pool, &[import_id], &[actor], &[workspace_id]).await;
}

#[tokio::test]
async fn confluence_xml_space_fixture_end_to_end_preview_apply_overview_blogpost_attachments_labels_graph_and_search() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "confluence_xml_actor").await;
  // Exercise Confluence XML extensionless attachment paths (`attachments/2002/4001/2`,
  // `attachments/2002/4002`) under a STRICT production-style MIME allowlist that
  // explicitly excludes `application/octet-stream`.
  let strict_allowlist = myoxus_application::mime_policy::MimePolicyConfig {
    allowlist: vec!["image/png".to_string(), "text/plain".to_string()],
    blocklist: Vec::new(),
    mode: myoxus_application::mime_policy::MimeValidationMode::Strict,
  };
  let (harness, graph_service, search_service, documents, _db_repo) =
    build_integration_harness_with_mime_policy(&pool, strict_allowlist).await;

  let fixture_bytes = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/confluence-space-xml-valid.zip"),
  )
  .expect("read confluence-space-xml-valid.zip");

  let import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    fixture_bytes,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, import_id).await;

  let preview_status = harness
    .service
    .operator_status(import_id)
    .await
    .expect("preview status");
  let preview_json = preview_status.preview.expect("persisted preview JSON");
  assert_eq!(preview_json["detectedFormat"], "confluence_zip");
  assert_eq!(preview_json["counts"]["documents"], 4);
  assert_eq!(preview_json["counts"]["assets"], 2);
  assert_eq!(preview_json["omittedCounts"]["comments"], 1);
  assert_eq!(preview_json["omittedCounts"]["memberships"], 1);
  assert_eq!(preview_json["omittedCounts"]["sharingAndPublications"], 1);
  assert!(preview_json["applyAllowed"].as_bool().unwrap_or(false));
  let preview_str = serde_json::to_string(&preview_json).expect("serialize xml preview");
  assert!(!preview_str.contains("Operations Home"));
  assert!(!preview_str.contains("MIX_WORKSPACE_IMPORT_LABEL_COLOR_NORMALIZED"));

  harness
    .service
    .queue_apply(actor, import_id)
    .await
    .expect("queue Confluence XML apply");
  let applied = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("apply Confluence XML fixture");
  assert_eq!(applied.status, WorkspaceImportStatus::Succeeded);
  let workspace_id = applied.target_workspace_id.expect("published workspace id");

  // 1. Space homepage (`Operations Home`) bound as `DocKind::Overview` and projected in root CRDT.
  let home_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Operations Home' AND doc_kind = 'overview'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Operations Home overview");
  let bound_overview: Option<Uuid> = sqlx::query_scalar(
    "SELECT doc_id FROM workspace_overview_documents WHERE workspace_id = $1 AND folder_id IS NULL AND folder_deleted_at IS NULL",
  )
  .bind(workspace_id)
  .fetch_optional(&pool)
  .await
  .expect("overview binding");
  assert_eq!(bound_overview, Some(home_id));

  let root_yjs = documents
    .load_full_doc(workspace_id, workspace_id)
    .await
    .expect("load xml workspace root CRDT");
  let (root_ov_id, doc_kind_ver, page_kinds) = inspect_workspace_root_overview(&root_yjs);
  assert_eq!(root_ov_id.as_deref(), Some(home_id.to_string().as_str()));
  assert_eq!(doc_kind_ver, Some(1));
  assert_eq!(
    page_kinds.get(&home_id.to_string()).and_then(Option::as_deref),
    Some("overview")
  );

  // 2. Active current BlogPost imported; historical/draft/deleted omitted.
  let blog_count: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM docs WHERE workspace_id = $1 AND title = 'Q1 Reliability Update' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("blog post doc");
  assert_eq!(blog_count, 1);

  let omitted_pages: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM docs WHERE workspace_id = $1 AND title IN ('Incident Runbook (v1)', 'Unpublished Draft', 'Deleted Page')",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("omitted pages count");
  assert_eq!(omitted_pages, 0);

  // 3. Global labels (`reliability`, `runbook`) imported; personal `favourite` excluded.
  let tag_names: Vec<String> =
    sqlx::query_scalar("SELECT name FROM workspace_tags WHERE workspace_id = $1 ORDER BY name")
      .bind(workspace_id)
      .fetch_all(&pool)
      .await
      .expect("workspace tags");
  assert_eq!(tag_names, vec!["reliability", "runbook"]);

  // 4. Both Server/DC versioned (`topology.png`) and Cloud (`checklist.txt`) attachments uploaded
  //    under strict MIME allowlist with accurate `blobs.mime` (NOT `application/octet-stream`).
  let blobs: Vec<(String, String)> =
    sqlx::query_as("SELECT key, mime FROM blobs WHERE workspace_id = $1 ORDER BY mime")
      .bind(workspace_id)
      .fetch_all(&pool)
      .await
      .expect("xml blobs with mime");
  assert_eq!(blobs.len(), 2);
  let blob_mimes: Vec<&str> = blobs.iter().map(|(_, m)| m.as_str()).collect();
  assert_eq!(blob_mimes, vec!["image/png", "text/plain"]);
  let blob_keys: std::collections::HashSet<String> = blobs.into_iter().map(|(k, _)| k).collect();

  // 5. Organizer folder (`Incident Runbook`) holds child `Database Failover`.
  let organizer = myoxus_application::organizer::OrganizerService::new(documents.clone());
  let tree = organizer
    .snapshot(workspace_id)
    .await
    .expect("list Confluence XML organizer tree");
  assert!(
    tree
      .roots
      .iter()
      .any(|n| n.row.row_type == "folder" && n.row.data == "Incident Runbook" && n.children.len() == 1),
    "Incident Runbook folder must contain Database Failover child: {:?}",
    tree.roots
  );

  // 6. Verify persisted Yjs blocks across XML docs (TOC, callouts, mermaid, image & attachment blobs).
  let runbook_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Incident Runbook' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Incident Runbook doc");
  let failover_id: Uuid = sqlx::query_scalar(
    "SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Database Failover' AND doc_kind = 'content'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Database Failover doc");

  let runbook_yjs = documents
    .load_full_doc(workspace_id, runbook_id)
    .await
    .expect("load Incident Runbook Yjs");
  let (runbook_flavours, runbook_attachments, runbook_images) = inspect_confluence_blocks(&runbook_yjs);
  assert!(runbook_flavours.contains("myoxus:image"));
  assert!(runbook_flavours.contains("myoxus:attachment"));
  assert!(runbook_images.iter().all(|k| blob_keys.contains(k)));
  assert!(runbook_attachments.iter().all(|(k, _)| blob_keys.contains(k)));

  let failover_yjs = documents
    .load_full_doc(workspace_id, failover_id)
    .await
    .expect("load Database Failover Yjs");
  let (failover_flavours, _, _) = inspect_confluence_blocks(&failover_yjs);
  assert!(failover_flavours.contains("myoxus:callout"));
  assert!(failover_flavours.contains("myoxus:mermaid"));

  // 7. Document Graph & full-text search indexing verified.
  drain_search_and_graph_for_workspace(&pool, workspace_id, &documents, &graph_service, &search_service).await;

  let home_yjs = documents
    .load_full_doc(workspace_id, home_id)
    .await
    .expect("load Operations Home overview Yjs");
  let home_refs = yjs::extract_document_references_from_yjs(&home_yjs).expect("extract overview refs");
  assert!(
    home_refs
      .occurrences
      .iter()
      .any(|occ| occ.raw_target_doc_id == runbook_id.to_string()),
    "Operations Home overview Yjs must carry a native LinkedPage reference to Incident Runbook"
  );

  let edges: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM document_graph_occurrences WHERE workspace_id = $1 AND source_doc_id = $2 AND target_doc_id = $3",
  )
  .bind(workspace_id)
  .bind(failover_id)
  .bind(runbook_id)
  .fetch_one(&pool)
  .await
  .expect("Database Failover -> Incident Runbook Content graph edge");
  assert_eq!(edges, 1);

  let search_hits: i64 = sqlx::query_scalar(
    "SELECT count(*) FROM search_content WHERE workspace_id = $1 AND plain_text ILIKE '%Primary DB runs PostgreSQL 17%'",
  )
  .bind(workspace_id)
  .fetch_one(&pool)
  .await
  .expect("Confluence XML search hit");
  assert_eq!(search_hits, 1);

  cleanup_okf_case(&pool, &[import_id], &[actor], &[workspace_id]).await;
}

#[tokio::test]
async fn confluence_no_homepage_rollback_cleanup_required_and_mime_svg_fail_closed() {
  let pool = setup_pool().await;
  let actor = create_user(&pool, "confluence_resilience_actor").await;
  let harness = build_service(&pool);
  let documents = DocService::new(Arc::new(SqlxDocStore::new(pool.clone())));

  // Part A: Confluence XML export without declared homepage produces clean empty overview
  // AND `ConfluenceZip` rejects `ExistingWorkspace` target mode cleanly.
  let no_home_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<hibernate-generic>
  <object class="Space"><id name="id">1</id><property name="key">NOH</property><property name="name">No Home Space</property></object>
  <object class="Page"><id name="id">10</id><property name="title">Standalone Page</property><property name="contentStatus">current</property></object>
  <object class="BodyContent"><id name="id">20</id><property name="body"><![CDATA[<p>Clean empty overview space.</p>]]></property><property name="content" class="Page"><id name="id">10</id></property><property name="bodyType">2</property></object>
</hibernate-generic>"#;
  let no_home_zip = pack_zip(&[("entities.xml".to_string(), no_home_xml.as_bytes().to_vec())]);
  let no_home_import = stage_bytes(
    harness.service.as_ref(),
    actor,
    no_home_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, no_home_import).await;
  harness
    .service
    .queue_apply(actor, no_home_import)
    .await
    .expect("queue no-home apply");
  let no_home_res = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: no_home_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("apply no-home space");
  assert_eq!(no_home_res.status, WorkspaceImportStatus::Succeeded);
  let no_home_ws = no_home_res.target_workspace_id.expect("no-home ws id");

  let overview_rows: i64 =
    sqlx::query_scalar("SELECT count(*) FROM workspace_overview_documents WHERE workspace_id = $1")
      .bind(no_home_ws)
      .fetch_one(&pool)
      .await
      .expect("overview count");
  assert_eq!(
    overview_rows, 0,
    "space without homepage must leave clean empty overview"
  );
  let no_home_root_yjs = documents
    .load_full_doc(no_home_ws, no_home_ws)
    .await
    .expect("load no-home root yjs");
  let (no_home_root_ov, _, _) = inspect_workspace_root_overview(&no_home_root_yjs);
  assert_eq!(
    no_home_root_ov, None,
    "space without homepage must not project rootOverviewDocId"
  );

  let existing_err = harness
    .service
    .create_upload_with_options(
      actor,
      myoxus_application::workspace_import::CreateWorkspaceImportUploadOptions {
        selected_format: Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
        target_mode: myoxus_domain::workspace_import::WorkspaceImportTargetMode::ExistingWorkspace,
        target_workspace_id: Some(no_home_ws),
        target_folder_id: None,
        placement_mode: myoxus_domain::workspace_import::WorkspaceImportPlacementMode::NewSubfolder,
      },
    )
    .await
    .expect_err("ConfluenceZip must reject ExistingWorkspace target mode");
  assert!(matches!(existing_err, AuthError::InvalidInput(_)));

  // Part B: Full rollback compensation on injected publication failure AFTER overview binding!
  // Proves `unbind_importing_workspace_overview_doc` avoids `workspace_overview_documents_doc_fk` failure.
  let xml_fixture = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/confluence-space-xml-valid.zip"),
  )
  .expect("read confluence-space-xml-valid.zip");
  let fail_import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    xml_fixture.clone(),
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, fail_import_id).await;
  let failed_target_ws = harness
    .service
    .operator_status(fail_import_id)
    .await
    .expect("fail preview")
    .preview
    .as_ref()
    .and_then(|p| p["targetPlan"]["workspaceId"].as_str())
    .map(|id| Uuid::parse_str(id).expect("planned ws uuid"))
    .expect("planned ws id");

  harness
    .service
    .queue_apply(actor, fail_import_id)
    .await
    .expect("queue fail apply");
  install_apply_failure_trigger(&pool, fail_import_id, "NEW.status = 'succeeded'").await;

  let err = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: fail_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect_err("injected publication failure must fail worker");
  assert!(matches!(err, AuthError::Storage(_)));
  remove_apply_failure_trigger(&pool).await;

  let terminal = harness
    .service
    .finalize_retry_exhaustion(fail_import_id)
    .await
    .expect("compensate Confluence import with overview binding");
  assert_eq!(terminal.status, WorkspaceImportStatus::Failed);

  for (label, query) in [
    ("workspaces", "SELECT count(*) FROM workspaces WHERE id = $1"),
    (
      "workspace_overview_documents",
      "SELECT count(*) FROM workspace_overview_documents WHERE workspace_id = $1",
    ),
    ("docs", "SELECT count(*) FROM docs WHERE workspace_id = $1"),
    ("blobs", "SELECT count(*) FROM blobs WHERE workspace_id = $1"),
    (
      "workspace_tags",
      "SELECT count(*) FROM workspace_tags WHERE workspace_id = $1",
    ),
  ] {
    assert_eq!(
      sqlx::query_scalar::<_, i64>(query)
        .bind(failed_target_ws)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|e| panic!("verify {label}: {e}")),
      0,
      "rollback compensation leaked {label}"
    );
  }
  assert!(
    PgWorkspaceImportRepository::new(pool.clone())
      .pending_compensations(fail_import_id)
      .await
      .expect("pending compensations")
      .is_empty()
  );

  // Part C: Real partial-apply `cleanup_required` recovery!
  // Materialize a real importing Confluence workspace (with overview binding, docs & blobs),
  // fail at publication, inject one malformed compensation entry so initial compensation
  // halts in `cleanup_required`, fix it, and prove `retry_cleanup` + Cleanup finishes cleanly!
  let cleanup_import_id = stage_bytes(
    harness.service.as_ref(),
    actor,
    xml_fixture,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, cleanup_import_id).await;
  let cleanup_ws = harness
    .service
    .operator_status(cleanup_import_id)
    .await
    .expect("cleanup preview")
    .preview
    .as_ref()
    .and_then(|p| p["targetPlan"]["workspaceId"].as_str())
    .map(|id| Uuid::parse_str(id).expect("ws uuid"))
    .expect("ws id");
  harness
    .service
    .queue_apply(actor, cleanup_import_id)
    .await
    .expect("queue cleanup apply");
  install_apply_failure_trigger(&pool, cleanup_import_id, "NEW.status = 'succeeded'").await;
  let cleanup_apply_err = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: cleanup_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect_err("injected publication failure must leave real importing workspace");
  assert!(matches!(cleanup_apply_err, AuthError::Storage(_)));
  remove_apply_failure_trigger(&pool).await;

  // Confirm real importing workspace, overview binding, docs & blobs exist prior to cleanup.
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspace_overview_documents WHERE workspace_id = $1")
      .bind(cleanup_ws)
      .fetch_one(&pool)
      .await
      .expect("real overview before cleanup"),
    1
  );
  let repo = PgWorkspaceImportRepository::new(pool.clone());
  let broken_doc_comp = repo
    .append_compensation(
      cleanup_import_id,
      3_999_999_999,
      WorkspaceImportCompensationKind::Document,
      "malformed-pair-forces-cleanup-required",
    )
    .await
    .expect("append broken doc compensation");
  let entered = harness
    .service
    .finalize_retry_exhaustion(cleanup_import_id)
    .await
    .expect("enter cleanup_required");
  assert_eq!(entered.status, WorkspaceImportStatus::CleanupRequired);
  // Operator resolves the malformed compensation entry and triggers retry_cleanup -> Cleanup.
  sqlx::query("DELETE FROM workspace_import_compensations WHERE id = $1")
    .bind(broken_doc_comp.id)
    .execute(&pool)
    .await
    .expect("remove injected bad compensation");
  let queued_cleanup = harness
    .service
    .retry_cleanup(cleanup_import_id)
    .await
    .expect("retry_cleanup queues Cleanup operation");
  assert_eq!(queued_cleanup.status, WorkspaceImportStatus::Queued);
  let recovered = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: cleanup_import_id,
      actor_id: actor,
      operation: WorkspaceImportOperation::Cleanup,
    })
    .await
    .expect("worker executes Cleanup operation cleanly");
  assert_eq!(recovered.status, WorkspaceImportStatus::Failed);
  for (label, query) in [
    ("workspaces", "SELECT count(*) FROM workspaces WHERE id = $1"),
    (
      "workspace_overview_documents",
      "SELECT count(*) FROM workspace_overview_documents WHERE workspace_id = $1",
    ),
    ("docs", "SELECT count(*) FROM docs WHERE workspace_id = $1"),
    ("blobs", "SELECT count(*) FROM blobs WHERE workspace_id = $1"),
    (
      "workspace_tags",
      "SELECT count(*) FROM workspace_tags WHERE workspace_id = $1",
    ),
  ] {
    assert_eq!(
      sqlx::query_scalar::<_, i64>(query)
        .bind(cleanup_ws)
        .fetch_one(&pool)
        .await
        .unwrap_or_else(|e| panic!("verify cleanup {label}: {e}")),
      0,
      "cleanup_required recovery leaked {label}"
    );
  }
  assert!(
    repo
      .pending_compensations(cleanup_import_id)
      .await
      .expect("pending after retry")
      .is_empty()
  );

  // Part D: Confluence XML benign SVG sanitization updates `myoxus:attachment` `prop:size == blobs.size`,
  // while malicious extensionless SVG (caught via `alias_keys`) & blocked MIME fail closed!
  let benign_svg_xml = r#"<?xml version="1.0" encoding="UTF-8"?>
<hibernate-generic>
  <object class="Space"><id name="id">1</id><property name="key">BENS</property><property name="name">Benign SVG Space</property></object>
  <object class="Page"><id name="id">10</id><property name="title">Vector Page</property><property name="contentStatus">current</property></object>
  <object class="BodyContent"><id name="id">20</id><property name="body"><![CDATA[<p><ac:structured-macro ac:name="view-file"><ac:parameter ac:name="name"><ri:attachment ri:filename="icon.svg"/></ac:parameter></ac:structured-macro></p>]]></property><property name="content" class="Page"><id name="id">10</id></property><property name="bodyType">2</property></object>
  <object class="Attachment"><id name="id">51</id><property name="fileName">icon.svg</property><property name="version">1</property><property name="contentStatus">current</property><property name="containerContent" class="Page"><id name="id">10</id></property></object>
</hibernate-generic>"#;
  let raw_benign_svg = br##"<!-- comment stripped by usvg to change byte length --><svg xmlns="http://www.w3.org/2000/svg" width="16" height="16"><rect width="16" height="16" fill="#0052cc"/></svg>"##;
  let benign_svg_zip = pack_zip(&[
    ("entities.xml".to_string(), benign_svg_xml.as_bytes().to_vec()),
    ("attachments/10/51/1".to_string(), raw_benign_svg.to_vec()),
  ]);
  let benign_svg_import = stage_bytes(
    harness.service.as_ref(),
    actor,
    benign_svg_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, benign_svg_import).await;
  harness
    .service
    .queue_apply(actor, benign_svg_import)
    .await
    .expect("queue benign svg apply");
  let benign_svg_res = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: benign_svg_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("benign svg apply succeeds");
  assert_eq!(benign_svg_res.status, WorkspaceImportStatus::Succeeded);
  let benign_svg_ws = benign_svg_res.target_workspace_id.expect("benign svg ws");
  let (svg_blob_key, svg_blob_mime, svg_blob_size): (String, String, i64) =
    sqlx::query_as("SELECT key, mime, size FROM blobs WHERE workspace_id = $1")
      .bind(benign_svg_ws)
      .fetch_one(&pool)
      .await
      .expect("sanitized svg blob");
  assert_eq!(svg_blob_mime, "image/svg+xml");
  assert_ne!(
    svg_blob_size as usize,
    raw_benign_svg.len(),
    "usvg sanitization must rewrite SVG byte length so size-sync path is exercised"
  );
  let vector_doc_id: Uuid = sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id = $1 AND title = 'Vector Page'")
    .bind(benign_svg_ws)
    .fetch_one(&pool)
    .await
    .expect("vector doc");
  let vector_yjs = documents
    .load_full_doc(benign_svg_ws, vector_doc_id)
    .await
    .expect("load vector yjs");
  let (_, vector_attachments, _) = inspect_confluence_blocks(&vector_yjs);
  assert_eq!(vector_attachments.len(), 1);
  assert_eq!(vector_attachments[0].0, svg_blob_key);
  assert_eq!(
    vector_attachments[0].1,
    Some(svg_blob_size as f64),
    "myoxus:attachment prop:size must match sanitized blobs.size"
  );

  let bad_svg_zip = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/invalid/malicious-svg-asset.zip"),
  )
  .expect("read invalid/malicious-svg-asset.zip");
  let bad_svg_import = stage_bytes(
    harness.service.as_ref(),
    actor,
    bad_svg_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(harness.service.as_ref(), actor, bad_svg_import).await;
  harness
    .service
    .queue_apply(actor, bad_svg_import)
    .await
    .expect("queue bad svg apply");
  let bad_svg_res = harness
    .service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: bad_svg_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("malicious SVG returns failed cleanly");
  assert_eq!(bad_svg_res.status, WorkspaceImportStatus::Failed);
  assert_eq!(bad_svg_res.target_workspace_id, None);

  let strict_no_png = myoxus_application::mime_policy::MimePolicyConfig {
    allowlist: vec!["text/plain".to_string()],
    blocklist: vec!["image/png".to_string()],
    mode: myoxus_application::mime_policy::MimeValidationMode::Strict,
  };
  let (strict_service, _strict_root) = build_okf_service_with_mime_policy(&pool, 100, strict_no_png);
  let blocked_html_zip = std::fs::read(
    std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
      .join("../workspace_import/tests/fixtures/confluence-space-html-valid.zip"),
  )
  .expect("read confluence-space-html-valid.zip");
  let blocked_mime_import = stage_bytes(
    strict_service.as_ref(),
    actor,
    blocked_html_zip,
    Some(myoxus_workspace_import::WorkspaceImportFormat::ConfluenceZip),
  )
  .await;
  run_preview(strict_service.as_ref(), actor, blocked_mime_import).await;
  strict_service
    .queue_apply(actor, blocked_mime_import)
    .await
    .expect("queue blocked mime apply");
  let blocked_mime_res = strict_service
    .run_worker_operation(WorkspaceImportWorkerEnvelope {
      import_id: blocked_mime_import,
      actor_id: actor,
      operation: WorkspaceImportOperation::Apply,
    })
    .await
    .expect("blocked MIME returns failed cleanly");
  assert_eq!(blocked_mime_res.status, WorkspaceImportStatus::Failed);
  assert_eq!(blocked_mime_res.target_workspace_id, None);

  // Only the two succeeded workspaces (`no_home_ws` + `benign_svg_ws`) should exist for `actor`!
  assert_eq!(
    sqlx::query_scalar::<_, i64>("SELECT count(*) FROM workspaces WHERE owner_user_id = $1")
      .bind(actor)
      .fetch_one(&pool)
      .await
      .expect("actor workspace count"),
    2
  );

  cleanup_okf_case(
    &pool,
    &[
      no_home_import,
      fail_import_id,
      cleanup_import_id,
      benign_svg_import,
      bad_svg_import,
      blocked_mime_import,
    ],
    &[actor],
    &[no_home_ws, failed_target_ws, cleanup_ws, benign_svg_ws],
  )
  .await;
}
