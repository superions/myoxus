// SPDX-License-Identifier: AGPL-3.0-or-later
//! Page lifecycle commit transactions for [`SqlxDocStore`].

use sqlx::Row;
use tracing::instrument;
use uuid::Uuid;

use myoxus_application::auth::{AuthError, AuthResult};
use myoxus_application::doc::{PageLifecycleCommand, PageLifecycleCommit, lifecycle::InitialDocument};

use super::SqlxDocStore;

impl SqlxDocStore {
  #[instrument(skip_all)]
  pub(super) async fn commit_lifecycle_with_native_ack(
    &self,
    command: PageLifecycleCommand,
    ack: Option<myoxus_application::workspace::ProjectDocumentAck>,
    automation: Option<myoxus_domain::workspace_automation::AutomationEffectFence>,
  ) -> AuthResult<myoxus_application::doc::PageLifecycleResult> {
    let kind = command.kind();
    let (workspace_id, doc_id, actor_user_id, committed_at) = match &command {
      PageLifecycleCommand::Create {
        workspace_id,
        doc_id,
        actor_user_id,
        committed_at,
        ..
      } => (*workspace_id, *doc_id, *actor_user_id, *committed_at),
      PageLifecycleCommand::Rename {
        workspace_id,
        doc_id,
        actor_user_id,
        committed_at,
        ..
      }
      | PageLifecycleCommand::SetTrash {
        workspace_id,
        doc_id,
        actor_user_id,
        committed_at,
        ..
      } => (*workspace_id, *doc_id, Some(*actor_user_id), *committed_at),
    };
    if doc_id == workspace_id {
      return Err(AuthError::InvalidInput(
        "workspace root is not a normal page lifecycle target".to_string(),
      ));
    }

    let row_content = match &command {
      PageLifecycleCommand::Create { row_content, .. } => *row_content,
      _ => None,
    };
    let mut tx = self.pool.begin().await.map_err(Self::map_db_err)?;
    if row_content.is_some() {
      // The native Row writer checks transaction-local admission even when its
      // caller owns the document/association/ACK transaction.
      let catalog = self
        .database_templates
        .as_ref()
        .ok_or_else(|| AuthError::Storage("Row content database catalog unavailable".into()))?
        .get()
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      crate::workspace_database::PgDatabaseRepository::capture_catalog_admission(&mut tx, catalog)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    if let Some(fence) = &automation {
      if ack.is_some() || kind != myoxus_application::doc::PageLifecycleKind::Create {
        return Err(AuthError::InvalidInput("invalid automation page lifecycle".into()));
      }
      let prior = crate::workflow_runtime::lock_runtime_effect(&mut tx, fence)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      let accepted: serde_json::Value =
        sqlx::query_scalar("SELECT accepted_json FROM workspace_automation_runs WHERE id=$1")
          .bind(fence.run_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      let accepted: myoxus_domain::workspace_automation::AcceptedAutomationRun = serde_json::from_value(accepted)
        .map_err(|_| AuthError::Storage("invalid accepted automation identity".into()))?;
      let effect =
        sqlx::query("SELECT reserved_id,position FROM workspace_automation_actions WHERE id=$1 AND run_id=$2")
          .bind(fence.action_id)
          .bind(fence.run_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
      let reserved: Uuid = effect.try_get("reserved_id").map_err(Self::map_db_err)?;
      let position: i32 = effect.try_get("position").map_err(Self::map_db_err)?;
      let native_document_action = accepted.definition.actions.iter().any(|action| {
        action.position == position
          && matches!(
            &action.config,
            myoxus_domain::workspace_automation::WorkspaceAutomationActionConfig::CreateLinkedDocument {
              relation_field_id: None,
              ..
            }
          )
      });
      if actor_user_id.is_none()
        || accepted.actor_id != actor_user_id
        || accepted.workspace_id != workspace_id
        || reserved != doc_id
        || !native_document_action
      {
        return Err(AuthError::InvalidInput("automation page identity mismatch".into()));
      }
      if let Some(target) = &row_content {
        let trigger = accepted
          .trigger
          .as_ref()
          .ok_or_else(|| AuthError::InvalidInput("Task source unavailable".into()))?;
        let source_action = accepted
          .definition
          .actions
          .iter()
          .find(|action| action.position == position);
        if trigger.database_id != target.database_id
          || trigger.row_id != target.row_id
          || !matches!(
            source_action.map(|a| &a.config),
            Some(
              myoxus_domain::workspace_automation::WorkspaceAutomationActionConfig::CreateLinkedDocument {
                source: Some(_),
                relation_field_id: None,
                ..
              }
            )
          )
        {
          return Err(AuthError::InvalidInput("Task content identity changed".into()));
        }
      }
      if let Some(prior) = prior {
        if prior.get("doc_id").and_then(serde_json::Value::as_str) != Some(doc_id.to_string().as_str()) {
          return Err(AuthError::Storage("automation page acknowledgement mismatch".into()));
        }
        let row = sqlx::query(
          "SELECT d.*,
                  CASE
                    WHEN w.doc_id IS NOT NULL THEN 'workbook'
                    WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                    ELSE 'standard'
                  END AS editor_kind,
                  p.primary_mode
           FROM docs d
           LEFT JOIN document_workbooks w ON w.doc_id = d.id
           LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
           LEFT JOIN document_presentation_state p ON p.doc_id = d.id
           WHERE d.id=$1 AND d.workspace_id=$2 AND d.deleted_at IS NULL AND NOT d.blocked AND NOT d.is_workspace_root
           FOR SHARE OF d",
        )
        .bind(doc_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or_else(|| AuthError::InvalidInput("automation document unavailable".into()))?;
        let document = self.map_doc_row(row);
        if let Some(target) = &row_content {
          let attached: bool = sqlx::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM workspace_database_rows WHERE id=$1 AND database_id=$2 AND doc_id=$3)",
          )
          .bind(target.row_id)
          .bind(target.database_id)
          .bind(doc_id)
          .fetch_one(&mut *tx)
          .await
          .map_err(Self::map_db_err)?;
          if !attached {
            return Err(AuthError::InvalidInput("Task content association changed".into()));
          }
        }
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(myoxus_application::doc::PageLifecycleResult::Replay(document));
      }
    }

    if let Some(ack) = &ack {
      let contextual = ack.operation == myoxus_application::workspace::StarterOperation::PrepareDocuments
        || matches!(
          ack.admission,
          myoxus_application::workspace::StarterDocumentAdmission::WorkspaceSetup
        );
      if contextual != ack.automation_effect.is_some() {
        return Err(AuthError::InvalidInput(
          "context document requires its native execution fence".into(),
        ));
      }
      if Some(ack.actor_id) != actor_user_id
        || ack.workspace_id != workspace_id
        || kind != myoxus_application::doc::PageLifecycleKind::Create
      {
        return Err(AuthError::InvalidInput("invalid document component identity".into()));
      }
    }
    if let Some((ack, fence)) = ack
      .as_ref()
      .and_then(|ack| ack.automation_effect.as_ref().map(|fence| (ack, fence)))
    {
      let stage = if matches!(
        ack.admission,
        myoxus_application::workspace::StarterDocumentAdmission::WorkspaceSetup
      ) {
        myoxus_domain::workspace_automation::ContextDocumentWorkflowStage::CreateWorkingDocument {
          component: ack.component_id.clone(),
        }
      } else {
        myoxus_domain::workspace_automation::ContextDocumentWorkflowStage::CreateDocument {
          component: ack.component_id.clone(),
        }
      };
      if crate::workflow_runtime::effects::lock_context_receipt_effect(
        &mut tx,
        fence,
        &stage,
        ack.actor_id,
        ack.workspace_id,
        ack.request_id,
        &ack.fingerprint,
        Some(doc_id),
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?
      .is_some()
      {
        let row = sqlx::query(
          "SELECT d.*,
                  CASE
                    WHEN w.doc_id IS NOT NULL THEN 'workbook'
                    WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                    ELSE 'standard'
                  END AS editor_kind,
                  p.primary_mode
           FROM docs d
           LEFT JOIN document_workbooks w ON w.doc_id = d.id
           LEFT JOIN document_word_docs wd ON wd.doc_id = d.id
           LEFT JOIN document_presentation_state p ON p.doc_id = d.id
           WHERE d.id=$1 AND d.workspace_id=$2 AND d.deleted_at IS NULL AND NOT d.blocked AND NOT d.is_workspace_root
           FOR SHARE OF d",
        )
        .bind(doc_id)
        .bind(workspace_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or_else(|| AuthError::NotFound("context document".into()))?;
        let document = self.map_doc_row(row);
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(myoxus_application::doc::PageLifecycleResult::Replay(document));
      }
    }
    let mut project = if let Some(ack) = &ack {
      use myoxus_application::workspace::*;
      let Some(project_actor_id) = actor_user_id else {
        return Err(AuthError::InvalidInput(
          "invalid Project component acknowledgement".into(),
        ));
      };
      if ack.actor_id != project_actor_id
        || ack.workspace_id != workspace_id
        || kind != myoxus_application::doc::PageLifecycleKind::Create
      {
        return Err(AuthError::InvalidInput(
          "invalid Project component acknowledgement".into(),
        ));
      }
      crate::workspace::SqlxWorkspaceStore::project_authority(
        &mut tx,
        project_actor_id,
        workspace_id,
        myoxus_domain::permission::WorkspaceAction::CreateDoc,
      )
      .await?;
      if ack.automation_effect.is_none() {
        crate::workspace::SqlxWorkspaceStore::project_request_lock(
          &mut tx,
          project_actor_id,
          ack.operation,
          ack.request_id,
        )
        .await?;
      }
      let receipt = crate::workspace::SqlxWorkspaceStore::document_receipt(
        &mut tx,
        project_actor_id,
        ack.operation,
        workspace_id,
        ack.request_id,
        Some(&ack.fingerprint),
      )
      .await
      .map_err(|error| match error {
        myoxus_application::workspace::ProjectStarterError::Auth(error) => error,
        _ => AuthError::InvalidInput("accepted Project request changed".into()),
      })?
      .ok_or_else(|| AuthError::InvalidInput("accepted Project request unavailable".into()))?;
      if receipt.state != ProjectStarterState::Accepted
        || (matches!(&receipt.origin, StarterDocumentOrigin::Project { .. }) && !receipt.progress.project_created)
        || !receipt.progress.folder_ready
        || receipt.progress.documents.contains_key(&ack.component_id)
        || !receipt
          .ids
          .iter()
          .any(|component| component.component_id == ack.component_id && component.doc_id == doc_id)
      {
        return Err(AuthError::InvalidInput("Project component frontier changed".into()));
      }
      crate::workspace::SqlxWorkspaceStore::document_admission_fence(&mut tx, &receipt, &ack.admission).await?;
      crate::workspace::SqlxWorkspaceStore::document_people(&mut tx, &receipt).await?;
      let mut source_plan = receipt.clone();
      source_plan
        .documents
        .retain(|document| document.source.component_id == ack.component_id);
      crate::workspace::SqlxWorkspaceStore::lock_document_sources(&mut tx, &source_plan).await?;
      Some(receipt)
    } else {
      None
    };
    if let Some(target) = &row_content {
      // Match the native Row writer's database-before-row lock order.
      crate::workspace_database::PgDatabaseRepository::lock_managed_admission(&mut tx, target.database_id)
        .await
        .map_err(AuthError::RowAttachment)?;
      let kind: String = sqlx::query_scalar(
        "SELECT row_kind::text FROM workspace_database_rows WHERE id=$1 AND database_id=$2 FOR UPDATE",
      )
      .bind(target.row_id)
      .bind(target.database_id)
      .fetch_optional(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .ok_or(AuthError::RowAttachment(
        myoxus_domain::repositories::RepositoryError::NotFound("database row"),
      ))?;
      if automation.is_some() && kind != "task" {
        return Err(AuthError::InvalidInput("Task content target changed".into()));
      }
    }
    crate::mcp_idempotency::lock_document_write(&mut tx, actor_user_id).await?;
    let workbook = match &command {
      PageLifecycleCommand::Create {
        initial: InitialDocument::Workbook(seed),
        ..
      } => Some(seed),
      _ => None,
    };
    let word_doc = match &command {
      PageLifecycleCommand::Create {
        initial: InitialDocument::WordDocument(seed),
        ..
      } => Some(seed),
      _ => None,
    };
    let page_folder_id = match &command {
      PageLifecycleCommand::Create { folder_id, .. } => folder_id.as_deref(),
      _ => None,
    };
    // The unique operation key serializes competing imports before either can
    // reserve quota or publish a leaf. A rollback lets the next caller proceed.
    if let Some(request) = workbook.and_then(|seed| seed.receipt.as_ref()) {
      let actor = actor_user_id.ok_or(AuthError::ActionForbidden)?;
      let inserted = sqlx::query(
        "INSERT INTO workbook_import_receipts(workspace_id,actor_id,operation_id,request_sha256,doc_id)
         VALUES($1,$2,$3,$4,$5) ON CONFLICT(workspace_id,actor_id,operation_id) DO NOTHING",
      )
      .bind(workspace_id)
      .bind(actor)
      .bind(request.operation_id)
      .bind(request.request_sha256.as_slice())
      .bind(doc_id)
      .execute(&mut *tx)
      .await
      .map_err(Self::map_db_err)?
      .rows_affected();
      if inserted == 0 {
        let doc = self
          .import_receipt(&mut *tx, workspace_id, actor, request)
          .await?
          .ok_or_else(|| AuthError::NotFound("workbook".into()))?;
        tx.commit().await.map_err(Self::map_db_err)?;
        return Ok(myoxus_application::doc::PageLifecycleResult::Replay(doc));
      }
    }
    let creating_workbook = workbook.is_some();
    let creating_word_doc = word_doc.is_some();
    let mut organizer_id = None;
    if project.is_some()
      || workbook.is_some_and(|seed| seed.folder_id.is_some())
      || word_doc.is_some_and(|seed| seed.folder_id.is_some())
      || page_folder_id.is_some()
    {
      // Folder readiness is an ACK, not permission to use a later deleted
      // destination. Lock its native Organizer together with root/leaf IDs.
      let destination: Uuid =
        sqlx::query_scalar("SELECT id FROM docs WHERE workspace_id=$1 AND external_id=$2 AND deleted_at IS NULL")
          .bind(workspace_id)
          .bind(format!("db${workspace_id}$folders"))
          .fetch_optional(&mut *tx)
          .await
          .map_err(Self::map_db_err)?
          .ok_or_else(|| AuthError::NotFound("Organizer destination".into()))?;
      Self::lock_page_lifecycle_document_set(&mut tx, workspace_id, &[workspace_id, doc_id, destination]).await?;
      organizer_id = Some(destination);
      if let Some(receipt) = &project {
        let payload = Self::load_full_doc_in_tx(&mut tx, workspace_id, destination).await?;
        myoxus_application::organizer::verify_document_starter_destination(&payload, receipt)
          .map_err(|_| AuthError::InvalidInput("Project destination unavailable".into()))?;
      }
    } else {
      Self::lock_page_lifecycle_documents(&mut tx, workspace_id, doc_id).await?;
    }
    let root_exists: bool = sqlx::query_scalar(
      "SELECT EXISTS(
         SELECT 1 FROM docs
         WHERE id = $1 AND workspace_id = $1 AND is_workspace_root AND deleted_at IS NULL
       )",
    )
    .bind(workspace_id)
    .fetch_one(&mut *tx)
    .await
    .map_err(Self::map_db_err)?;
    if !root_exists {
      return Err(AuthError::NotFound("workspace root document".to_string()));
    }
    let root_state = Self::load_full_doc_in_tx(&mut tx, workspace_id, workspace_id).await?;

    let mut organizer = None;
    let (document, leaf, workspace_root) = match command {
      PageLifecycleCommand::Create {
        title,
        initial,
        doc_kind,
        folder_id,
        source_purpose,
        ..
      } => {
        let (derived_title, initial_leaf_update, workbook_seed, word_doc_seed) = match initial {
          InitialDocument::Page(update) => {
            if folder_id.is_some()
              && (row_content.is_some() || project.is_some() || automation.is_some() || actor_user_id.is_none())
            {
              return Err(AuthError::InvalidInput(
                "invalid folder placement lifecycle target".into(),
              ));
            }
            let title = Self::extract_leaf_title(&update)?
              .ok_or_else(|| AuthError::Storage("created page leaf has no unambiguous structural title".to_string()))?;
            (title, update, None, None)
          }
          InitialDocument::Workbook(seed) => {
            if folder_id.is_some()
              || row_content.is_some()
              || source_purpose.is_some()
              || doc_kind != Some(myoxus_domain::entities::DocKind::Content)
              || actor_user_id.is_none()
              || project.is_some()
              || automation.is_some()
            {
              return Err(AuthError::InvalidInput("invalid workbook lifecycle target".into()));
            }
            (title, seed.initial_signal(doc_id), Some(seed), None)
          }
          InitialDocument::WordDocument(seed) => {
            if folder_id.is_some()
              || row_content.is_some()
              || source_purpose.is_some()
              || !matches!(
                doc_kind,
                None
                  | Some(myoxus_domain::entities::DocKind::Content)
                  | Some(myoxus_domain::entities::DocKind::Template)
              )
              || actor_user_id.is_none()
              || project.is_some()
              || automation.is_some()
            {
              return Err(AuthError::InvalidInput("invalid word document lifecycle target".into()));
            }
            let update = seed.seeded_yjs.initial_yjs_update.clone();
            (title, update, None, Some(seed))
          }
        };
        let purpose_doc_kind = match source_purpose {
          Some(myoxus_application::template_registry::bundle::TemplatePurpose::Template) => {
            Some(myoxus_domain::entities::DocKind::Template)
          }
          Some(myoxus_application::template_registry::bundle::TemplatePurpose::Guide) => {
            Some(myoxus_domain::entities::DocKind::Guide)
          }
          None => None,
        };
        let resolved_doc_kind = match (doc_kind, purpose_doc_kind) {
          (Some(myoxus_domain::entities::DocKind::System), _) => {
            return Err(AuthError::InvalidInput(
              "system documents cannot be created through page lifecycle".to_string(),
            ));
          }
          (Some(explicit), Some(from_purpose)) if explicit != from_purpose => {
            return Err(AuthError::InvalidInput(
              "explicit doc_kind conflicts with template source purpose".to_string(),
            ));
          }
          (Some(explicit), _) => explicit,
          (None, Some(from_purpose)) => from_purpose,
          (None, None) => myoxus_domain::entities::DocKind::Content,
        };
        let initial_doc_kind = resolved_doc_kind.as_str();
        let row = sqlx::query(
          r#"
          WITH requested_language AS (
            SELECT COALESCE(
              NULLIF(values->>'defaultDocumentLanguage', ''),
              NULLIF(values->>'locale', '')
            ) AS key
            FROM user_preferences
            WHERE user_id = $4
              AND NOT EXISTS (
                SELECT 1 FROM document_workspace_settings settings
                WHERE settings.workspace_id = $2
                  AND settings.default_language_id IS NOT NULL
                  AND settings.updated_by IS NOT NULL
              )
              AND NOT EXISTS (
                SELECT 1 FROM organization_document_settings settings
                WHERE settings.organization_id = document_metadata_effective_organization_id($2)
                  AND settings.default_language_id IS NOT NULL
                  AND settings.updated_by IS NOT NULL
              )
          ), preferred_language AS (
            SELECT language.id
            FROM requested_language requested
            JOIN language_definition language
              ON language.is_active
             AND (
               lower(language.key) = lower(requested.key)
               OR lower(language.key) = lower(split_part(requested.key, '-', 1))
             )
            ORDER BY (lower(language.key) = lower(requested.key)) DESC,
                     language.sort_order,
                     language.key
            LIMIT 1
          )
          INSERT INTO docs (
            id, external_id, workspace_id, title, is_workspace_root, doc_kind,
            created_by, updated_by, language_id, created_at, updated_at
          )
          VALUES ($1, $1::text, $2, $3, false, $6, $4, $4,
                  CASE WHEN $6 IN ('content', 'template') THEN (SELECT id FROM preferred_language) ELSE NULL END,
                  $5, $5)
          RETURNING id, external_id, workspace_id, userspace_owner_id, title,
                    meta, blocked, is_workspace_root, doc_kind, public_mode, default_role,
                    created_by, updated_by, created_at, updated_at, deleted_at,
                    'standard'::text AS editor_kind, NULL::text AS primary_mode
          "#,
        )
        .bind(doc_id)
        .bind(workspace_id)
        .bind(&derived_title)
        .bind(actor_user_id)
        .bind(committed_at)
        .bind(initial_doc_kind)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        let external_id: String = row.get("external_id");
        let is_workbook = workbook_seed.is_some();
        let is_word_doc = word_doc_seed.is_some();
        if let Some(seed) = workbook_seed {
          self
            .insert_workbook_in_tx(&mut tx, workspace_id, doc_id, &seed, committed_at)
            .await?;
          if let (Some(destination), Some(folder)) = (organizer_id, seed.folder_id.as_deref()) {
            organizer =
              Some(Self::place_workbook_in_tx(&mut tx, workspace_id, destination, folder, &external_id).await?);
          }
        }
        if let Some(seed) = word_doc_seed {
          self
            .insert_word_doc_in_tx(&mut tx, workspace_id, doc_id, &seed, committed_at)
            .await?;
          if let (Some(destination), Some(folder)) = (organizer_id, seed.folder_id.as_deref()) {
            organizer =
              Some(Self::place_workbook_in_tx(&mut tx, workspace_id, destination, folder, &external_id).await?);
          }
        }
        if let (Some(destination), Some(folder)) = (organizer_id, folder_id.as_deref()) {
          organizer = Some(Self::place_workbook_in_tx(&mut tx, workspace_id, destination, folder, &external_id).await?);
        }
        let leaf = Self::append_initial_lifecycle_delta(&mut tx, workspace_id, doc_id, initial_leaf_update).await?;
        if resolved_doc_kind == myoxus_domain::entities::DocKind::Template {
          // Template docs require a matching `document_template_state` row in the
          // same transaction to satisfy the deferred 1:1 bijection invariant.
          // Guide introductions live solely on `docs.doc_kind = 'guide'`.
          sqlx::query("INSERT INTO document_template_state(doc_id,state,source) VALUES($1,'managed','workspace')")
            .bind(doc_id)
            .execute(&mut *tx)
            .await
            .map_err(Self::map_db_err)?;
        }
        let root = Self::register_created_page_in_tx(
          &mut tx,
          workspace_id,
          doc_id,
          &external_id,
          &derived_title,
          resolved_doc_kind,
          committed_at,
          &root_state,
        )
        .await?;
        let mut document = self.map_doc_row(row);
        if is_workbook {
          document.editor_kind = myoxus_domain::entities::DocEditorKind::Workbook;
        } else if is_word_doc {
          document.editor_kind = myoxus_domain::entities::DocEditorKind::WordDocument;
        }
        (document, Some(leaf), root)
      }
      PageLifecycleCommand::Rename {
        actor_user_id: rename_actor_id,
        title,
        expected_sequence,
        ..
      } => {
        let previous = sqlx::query(
          "SELECT external_id, title, doc_kind
           FROM docs
           WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root AND deleted_at IS NULL
           FOR UPDATE",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or_else(|| AuthError::NotFound("document".to_string()))?;
        let previous_kind =
          myoxus_domain::entities::DocKind::from_storage(previous.get::<String, _>("doc_kind").as_str());
        if previous_kind == myoxus_domain::entities::DocKind::System {
          return Err(AuthError::NotFound("document".to_string()));
        }
        if previous_kind == myoxus_domain::entities::DocKind::Guide {
          return Err(AuthError::ActionForbidden);
        }
        let external_id: String = previous.get("external_id");
        let previous_title: String = previous.get("title");
        Self::check_content_revision_in_tx(&mut tx, workspace_id, doc_id, expected_sequence).await?;
        // A workbook or WordDocument title belongs to SQL and the workspace root.
        // Renaming never mutates package bytes or flips `document_word_docs.edited`.
        let (derived_title, leaf) =
          if Self::is_workbook_in_tx(&mut tx, doc_id).await? || Self::is_word_doc_in_tx(&mut tx, doc_id).await? {
            (title, None)
          } else {
            let leaf_state = Self::load_full_doc_in_tx(&mut tx, workspace_id, doc_id).await?;
            let leaf_delta = yjs::update_document_title(&leaf_state, &title).map_err(AuthError::Storage)?;
            let projected_leaf = yjs::merge_updates(vec![leaf_state, leaf_delta.clone()])
              .map_err(|_| AuthError::Storage("renamed page leaf state is invalid".to_string()))?;
            let derived_title = Self::extract_leaf_title(&projected_leaf)?
              .ok_or_else(|| AuthError::Storage("renamed page leaf has no unambiguous structural title".to_string()))?;
            let leaf = Self::append_lifecycle_delta(&mut tx, workspace_id, doc_id, leaf_delta).await?;
            (derived_title, Some(leaf))
          };
        let root_delta =
          Self::update_root_page_delta(&root_state, &external_id, Some(&derived_title), None, committed_at)?;
        let root = Self::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, root_delta).await?;
        let row = sqlx::query(
          "WITH updated AS (
             UPDATE docs SET title = $3, updated_by = $4, updated_at = $5
             WHERE workspace_id = $1 AND id = $2 AND deleted_at IS NULL
             RETURNING id, external_id, workspace_id, userspace_owner_id, title,
                       meta, blocked, is_workspace_root, doc_kind, public_mode, default_role,
                       created_by, updated_by, created_at, updated_at, deleted_at
           )
           SELECT u.*,
                  CASE
                    WHEN w.doc_id IS NOT NULL THEN 'workbook'
                    WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                    ELSE 'standard'
                  END AS editor_kind,
                  p.primary_mode
           FROM updated u
           LEFT JOIN document_workbooks w ON w.doc_id = u.id
           LEFT JOIN document_word_docs wd ON wd.doc_id = u.id
           LEFT JOIN document_presentation_state p ON p.doc_id = u.id",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .bind(&derived_title)
        .bind(rename_actor_id)
        .bind(committed_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        // Count the leaf once; its companion root projection is technical state.
        if previous_title != derived_title
          && Self::normal_document_eligible_in_tx(&mut tx, workspace_id, doc_id).await?
        {
          let sequence = if let Some(delta) = &leaf {
            delta.sequence
          } else {
            let (snapshot, tail) = Self::current_doc_revision_in_tx(&mut tx, workspace_id, doc_id).await?;
            snapshot
              .max(tail)
              .ok_or_else(|| AuthError::Storage("workbook signal missing".into()))?
          };
          crate::notification::document_change::accumulate_in_tx(
            &mut tx,
            workspace_id,
            doc_id,
            rename_actor_id,
            sequence,
            committed_at,
          )
          .await
          .map_err(Self::map_db_err)?;
        }
        (self.map_doc_row(row), leaf, root)
      }
      PageLifecycleCommand::SetTrash {
        actor_user_id: trash_actor_id,
        is_trashed,
        ..
      } => {
        let target = sqlx::query(
          "SELECT external_id, doc_kind
           FROM docs
           WHERE workspace_id = $1 AND id = $2 AND NOT is_workspace_root
           FOR UPDATE",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .fetch_optional(&mut *tx)
        .await
        .map_err(Self::map_db_err)?
        .ok_or_else(|| AuthError::NotFound("document".to_string()))?;
        let target_kind = myoxus_domain::entities::DocKind::from_storage(target.get::<String, _>("doc_kind").as_str());
        if target_kind == myoxus_domain::entities::DocKind::System {
          return Err(AuthError::NotFound("document".to_string()));
        }
        if !target_kind.allows_user_trash() {
          return Err(AuthError::ActionForbidden);
        }
        let external_id: String = target.get("external_id");
        if is_trashed {
          crate::template_registry::reject_managed_source_write(&mut tx, workspace_id, doc_id).await?;
        }
        let root_delta = Self::update_root_page_delta(&root_state, &external_id, None, Some(is_trashed), committed_at)?;
        let root = Self::append_lifecycle_delta(&mut tx, workspace_id, workspace_id, root_delta).await?;
        let row = sqlx::query(
          "WITH updated AS (
             UPDATE docs
             SET deleted_at = CASE WHEN $3 THEN $5 ELSE NULL END,
                 updated_by = $4,
                 updated_at = $5
             WHERE workspace_id = $1 AND id = $2
             RETURNING id, external_id, workspace_id, userspace_owner_id, title,
                       meta, blocked, is_workspace_root, doc_kind, public_mode, default_role,
                       created_by, updated_by, created_at, updated_at, deleted_at
           )
           SELECT u.*,
                  CASE
                    WHEN w.doc_id IS NOT NULL THEN 'workbook'
                    WHEN wd.doc_id IS NOT NULL THEN 'word_document'
                    ELSE 'standard'
                  END AS editor_kind,
                  p.primary_mode
           FROM updated u
           LEFT JOIN document_workbooks w ON w.doc_id = u.id
           LEFT JOIN document_word_docs wd ON wd.doc_id = u.id
           LEFT JOIN document_presentation_state p ON p.doc_id = u.id",
        )
        .bind(workspace_id)
        .bind(doc_id)
        .bind(is_trashed)
        .bind(trash_actor_id)
        .bind(committed_at)
        .fetch_one(&mut *tx)
        .await
        .map_err(Self::map_db_err)?;
        (self.map_doc_row(row), None, root)
      }
    };

    // One durable event owns the complete lifecycle fanout. The consumer
    // publishes leaf before root so clients never discover a newly created or
    // renamed page before its document delta is available. Yjs updates are
    // idempotent, therefore replaying the complete ordered event is safe.
    let mut updates = Vec::with_capacity(2);
    if let Some(leaf) = &leaf {
      updates.push(leaf.clone());
    }
    updates.push(workspace_root.clone());
    updates.extend(organizer.iter().cloned());
    Self::append_workspace_doc_broadcast_outbox(&mut tx, doc_id, workspace_id, actor_user_id, kind.as_str(), &updates)
      .await?;

    Self::append_doc_updated_outbox(&mut tx, doc_id, workspace_id).await?;

    let attached_row = if let Some(target) = &row_content {
      let row_actor_id =
        actor_user_id.ok_or_else(|| AuthError::InvalidInput("row content creation requires an actor".into()))?;
      Some(
        crate::workspace_database::PgDatabaseRepository::attach_owned_row_content_document_in_tx(
          &mut tx,
          target.row_id,
          doc_id,
          row_actor_id,
          myoxus_domain::database::DatabaseEditPrecondition::new(Some(target.expected_edit_revision), false)
            .in_workspace(workspace_id)
            .in_database(target.database_id),
        )
        .await
        .map_err(AuthError::RowAttachment)?,
      )
    } else {
      None
    };
    let committed = PageLifecycleCommit {
      attached_row,
      kind,
      document,
      leaf,
      organizer,
      workspace_root,
      committed_at,
    };
    crate::mcp_idempotency::commit_document_write(
      &mut tx,
      myoxus_application::mcp::McpDocumentWriteCommit::Lifecycle(&committed),
    )
    .await?;
    if let (Some(ack), Some(receipt)) = (&ack, project.as_mut()) {
      let leaf = committed
        .leaf
        .as_ref()
        .ok_or_else(|| AuthError::Storage("created page has no leaf acknowledgement".into()))?;
      crate::document_metadata::PgDocumentMetadataRepository::clear_template_state_in_tx(&mut tx, doc_id)
        .await
        .map_err(|error| AuthError::Storage(error.to_string()))?;
      receipt.progress.documents.insert(
        ack.component_id.clone(),
        myoxus_application::workspace::ProjectStarterDocumentResult {
          placed: false,
          doc_id,
          external_id: committed.document.external_id.clone(),
          document_revision: leaf.sequence,
          root_revision: committed.workspace_root.sequence,
        },
      );
      let result = sqlx::query("UPDATE workspace_starter_applications SET project_progress=$3 WHERE actor_id=$1 AND operation=$4 AND request_id=$2 AND project_state='accepted'")
        .bind(ack.actor_id).bind(ack.request_id)
        .bind(serde_json::to_value(&receipt.progress).map_err(|error| AuthError::Storage(error.to_string()))?).bind(ack.operation.as_str())
        .execute(&mut *tx).await.map_err(Self::map_db_err)?;
      if result.rows_affected() != 1 {
        return Err(AuthError::InvalidInput("Project component frontier changed".into()));
      }
    }
    if let Some((ack, fence)) = ack
      .as_ref()
      .and_then(|ack| ack.automation_effect.as_ref().map(|fence| (ack, fence)))
    {
      crate::workflow_runtime::effects::acknowledge_context_effect(
        &mut tx,
        fence,
        &if matches!(
          ack.admission,
          myoxus_application::workspace::StarterDocumentAdmission::WorkspaceSetup
        ) {
          myoxus_domain::workspace_automation::ContextDocumentWorkflowStage::CreateWorkingDocument {
            component: ack.component_id.clone(),
          }
        } else {
          myoxus_domain::workspace_automation::ContextDocumentWorkflowStage::CreateDocument {
            component: ack.component_id.clone(),
          }
        },
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    if let Some(fence) = &automation {
      crate::workflow_runtime::acknowledge_runtime_effect(
        &mut tx,
        fence,
        serde_json::json!({"doc_id":doc_id,"workspace_id":workspace_id}),
      )
      .await
      .map_err(|error| AuthError::Storage(error.to_string()))?;
    }
    tx.commit().await.map_err(Self::map_db_err)?;
    if (creating_workbook || creating_word_doc)
      && let Some(cache) = &self.quota_cache
    {
      cache.invalidate_usage(workspace_id).await;
    }
    Ok(myoxus_application::doc::PageLifecycleResult::Committed(committed))
  }
}
