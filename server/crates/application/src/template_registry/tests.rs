// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unit tests for the template registry service, audit helpers, and content hashing.

use super::audit::{
  TemplateImportJobSummary, TemplateOperationErrorSummary, TemplateRegistryOperation, derive_release_notes,
};
use super::revisions::{compute_content_hash, ensure_same_revision_content, ensure_same_stored_revision_content};
use super::*;
use crate::ports::NullBlobStorage;
use crate::telemetry::TelemetryService;
use async_trait::async_trait;
use chrono::Utc;
use myoxus_domain::ids::{DocId, UserId, WorkspaceId};
use myoxus_domain::template_registry::*;
use serde_json::Value;
use std::collections::HashMap;
use tokio::sync::Mutex;
use uuid::Uuid;

#[derive(Default)]
struct RecordingTemplateRegistryStore {
  catalog_entries_by_id: Mutex<HashMap<TemplateCatalogEntryId, TemplateCatalogEntry>>,
  catalog_entry_ids_by_slug: Mutex<HashMap<String, TemplateCatalogEntryId>>,
  revisions_by_id: Mutex<HashMap<TemplateRevisionId, TemplateRevision>>,
  policies_by_id: Mutex<HashMap<WorkspaceTemplatePolicyId, WorkspaceTemplatePolicy>>,
  instances_by_id: Mutex<HashMap<WorkspaceTemplateInstanceId, WorkspaceTemplateInstance>>,
  audit_events_by_id: Mutex<HashMap<TemplateRegistryAuditEventId, TemplateRegistryAuditEvent>>,
  import_jobs_by_id: Mutex<HashMap<TemplateImportJobId, TemplateImportJob>>,
  import_job_states: Mutex<Vec<JobState>>,
}

impl RecordingTemplateRegistryStore {
  fn not_implemented<T>() -> AuthResult<T> {
    Err(AuthError::InvalidInput("test store method not implemented".to_string()))
  }
}

#[async_trait]
impl TemplateRegistryStore for RecordingTemplateRegistryStore {
  async fn create_catalog_entry(&self, entry: &TemplateCatalogEntry) -> AuthResult<()> {
    self
      .catalog_entry_ids_by_slug
      .lock()
      .await
      .insert(entry.slug.clone(), entry.id);
    self.catalog_entries_by_id.lock().await.insert(entry.id, entry.clone());
    Ok(())
  }

  async fn get_catalog_entry(&self, id: TemplateCatalogEntryId) -> AuthResult<Option<TemplateCatalogEntry>> {
    Ok(self.catalog_entries_by_id.lock().await.get(&id).cloned())
  }

  async fn get_catalog_entry_by_slug(&self, slug: &str) -> AuthResult<Option<TemplateCatalogEntry>> {
    let id = self.catalog_entry_ids_by_slug.lock().await.get(slug).copied();
    Ok(match id {
      Some(id) => self.catalog_entries_by_id.lock().await.get(&id).cloned(),
      None => None,
    })
  }

  async fn list_catalog_entries(
    &self,
    _status_filter: Option<TemplateStatus>,
    _skip: i64,
    _take: i64,
  ) -> AuthResult<Vec<TemplateCatalogEntry>> {
    Ok(self.catalog_entries_by_id.lock().await.values().cloned().collect())
  }

  async fn count_catalog_entries(&self, _status_filter: Option<TemplateStatus>) -> AuthResult<i64> {
    Ok(self.catalog_entries_by_id.lock().await.len() as i64)
  }

  async fn commit_catalog_transition(
    &self,
    id: TemplateCatalogEntryId,
    status: TemplateStatus,
    allow_already_active: bool,
  ) -> AuthResult<TemplateCatalogEntry> {
    let mut entries = self.catalog_entries_by_id.lock().await;
    let entry = entries.get_mut(&id).ok_or(AuthError::NotFound("template".into()))?;
    let mut next = entry.clone();
    apply_catalog_transition(&mut next, status, allow_already_active, Utc::now())?;
    if status == TemplateStatus::Archived {
      for policy in self
        .policies_by_id
        .lock()
        .await
        .values_mut()
        .filter(|p| p.template_id == id && p.is_enabled)
      {
        policy.is_enabled = false;
        policy.updated_at = next.updated_at;
      }
    }
    *entry = next;
    Ok(entry.clone())
  }

  async fn update_catalog_entry(&self, entry: &TemplateCatalogEntry) -> AuthResult<()> {
    self.catalog_entries_by_id.lock().await.insert(entry.id, entry.clone());
    self
      .catalog_entry_ids_by_slug
      .lock()
      .await
      .insert(entry.slug.clone(), entry.id);
    Ok(())
  }

  async fn update_builtin_catalog_metadata(
    &self,
    id: TemplateCatalogEntryId,
    category: Option<&str>,
    tags: Option<&[String]>,
    updated_at: chrono::DateTime<Utc>,
  ) -> AuthResult<TemplateCatalogEntry> {
    let mut entries = self.catalog_entries_by_id.lock().await;
    let entry = entries
      .get_mut(&id)
      .ok_or_else(|| AuthError::InvalidInput(format!("template not found: {id}")))?;
    if entry.source != TemplateSource::Builtin {
      return Err(AuthError::InvalidInput(
        "updateBuiltinTemplateMetadata can only be called on builtin templates".to_string(),
      ));
    }
    if let Some(cat) = category {
      entry.category = Some(cat.to_string());
    }
    if let Some(t) = tags {
      entry.tags = t.to_vec();
    }
    entry.updated_at = updated_at;
    Ok(entry.clone())
  }

  async fn is_bundle_blob_referenced(&self, bundle_blob_id: &str) -> AuthResult<bool> {
    Ok(
      self
        .revisions_by_id
        .lock()
        .await
        .values()
        .any(|rev| rev.bundle_blob_id.as_deref() == Some(bundle_blob_id)),
    )
  }

  async fn create_audit_event(&self, event: &TemplateRegistryAuditEvent) -> AuthResult<()> {
    self.audit_events_by_id.lock().await.insert(event.id, event.clone());
    Ok(())
  }

  async fn list_audit_events(
    &self,
    filter: Option<TemplateRegistryAuditEventFilter>,
    skip: i64,
    take: i64,
  ) -> AuthResult<Vec<TemplateRegistryAuditEvent>> {
    let mut events: Vec<TemplateRegistryAuditEvent> = self.audit_events_by_id.lock().await.values().cloned().collect();
    if let Some(filter) = filter {
      events.retain(|event| {
        filter.action.is_none_or(|action| event.action == action)
          && filter.event_type.as_ref().is_none_or(|v| event.event_type == *v)
          && filter.actor_user_id.is_none_or(|v| event.actor_user_id == Some(v))
          && filter.template_id.is_none_or(|v| event.template_id == Some(v))
          && filter.revision_id.is_none_or(|v| event.revision_id == Some(v))
          && filter.workspace_id.is_none_or(|v| event.workspace_id == Some(v))
          && filter.policy_id.is_none_or(|v| event.policy_id == Some(v))
          && filter.instance_id.is_none_or(|v| event.instance_id == Some(v))
          && filter.import_job_id.is_none_or(|v| event.import_job_id == Some(v))
          && filter
            .source_format
            .as_ref()
            .is_none_or(|v| event.source_format.as_ref() == Some(v))
          && filter
            .detected_format
            .as_ref()
            .is_none_or(|v| event.detected_format.as_ref() == Some(v))
          && filter
            .normalizer_version
            .as_ref()
            .is_none_or(|v| event.normalizer_version.as_ref() == Some(v))
          && filter
            .ignored_entries_count
            .is_none_or(|v| event.ignored_entries_count == Some(v))
          && filter
            .error_catalog_version
            .as_ref()
            .is_none_or(|v| event.error_catalog_version.as_ref() == Some(v))
          && filter
            .error_code
            .as_ref()
            .is_none_or(|v| event.error_code.as_ref() == Some(v))
          && filter.created_after.is_none_or(|v| event.created_at >= v)
          && filter.created_before.is_none_or(|v| event.created_at <= v)
      });
    }

    events.sort_by_key(|event| std::cmp::Reverse((event.created_at, event.id)));
    let skip = skip.max(0) as usize;
    let take = take.clamp(1, 200) as usize;
    Ok(events.into_iter().skip(skip).take(take).collect())
  }

  async fn create_revision(&self, revision: &TemplateRevision) -> AuthResult<()> {
    self.revisions_by_id.lock().await.insert(revision.id, revision.clone());
    Ok(())
  }

  async fn get_revision(&self, id: TemplateRevisionId) -> AuthResult<Option<TemplateRevision>> {
    Ok(self.revisions_by_id.lock().await.get(&id).cloned())
  }

  async fn list_revisions(
    &self,
    template_id: TemplateCatalogEntryId,
    _skip: i64,
    _take: i64,
  ) -> AuthResult<Vec<TemplateRevision>> {
    Ok(
      self
        .revisions_by_id
        .lock()
        .await
        .values()
        .filter(|revision| revision.template_id == template_id)
        .cloned()
        .collect(),
    )
  }

  async fn get_latest_published_revision(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<TemplateRevision>> {
    Ok(
      self
        .revisions_by_id
        .lock()
        .await
        .values()
        .filter(|revision| revision.template_id == template_id && revision.state == RevisionState::Published)
        .max_by_key(|revision| revision.created_at)
        .cloned(),
    )
  }

  async fn commit_revision_publication(&self, id: TemplateRevisionId) -> AuthResult<TemplateRevision> {
    let mut revisions = self.revisions_by_id.lock().await;
    let mut revision = revisions
      .get(&id)
      .cloned()
      .ok_or_else(|| AuthError::NotFound("revision".into()))?;
    revision
      .publish()
      .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
    for previous in revisions.values_mut() {
      if previous.template_id == revision.template_id && previous.state == RevisionState::Published {
        previous
          .deprecate()
          .map_err(|error| AuthError::InvalidInput(error.to_string()))?;
      }
    }
    revisions.insert(id, revision.clone());
    Ok(revision)
  }

  async fn update_revision(&self, revision: &TemplateRevision) -> AuthResult<()> {
    let mut revisions = self.revisions_by_id.lock().await;
    if revision.state == RevisionState::Validated
      && revisions
        .get(&revision.id)
        .is_none_or(|current| current.state != RevisionState::Draft)
    {
      return Err(AuthError::InvalidInput(
        "template revision changed before update".to_string(),
      ));
    }
    revisions.insert(revision.id, revision.clone());
    Ok(())
  }

  async fn create_policy(&self, _policy: &WorkspaceTemplatePolicy) -> AuthResult<()> {
    self.policies_by_id.lock().await.insert(_policy.id, _policy.clone());
    Ok(())
  }

  async fn create_policy_for_explicit_assignment(
    &self,
    policy: &WorkspaceTemplatePolicy,
    revision_id: Option<TemplateRevisionId>,
  ) -> AuthResult<()> {
    let mut instances = self.instances_by_id.lock().await;
    if let Some(instance) = instances
      .values_mut()
      .find(|instance| instance.workspace_id == policy.workspace_id && instance.template_id == policy.template_id)
    {
      if instance.state != InstanceState::Retired {
        return Err(AuthError::InvalidInput(
          "Template is already assigned to this workspace".to_string(),
        ));
      }
      if let Some(revision_id) = revision_id {
        instance.revision_id = revision_id;
      }
      instance.workspace_doc_id = None;
      instance.workspace_doc_key = None;
      instance.state = InstanceState::Ok;
      instance.retired_at = None;
    }
    drop(instances);
    self.create_policy(policy).await
  }

  async fn get_policy(&self, id: WorkspaceTemplatePolicyId) -> AuthResult<Option<WorkspaceTemplatePolicy>> {
    Ok(self.policies_by_id.lock().await.get(&id).cloned())
  }

  async fn list_policies_for_workspace(&self, workspace_id: WorkspaceId) -> AuthResult<Vec<WorkspaceTemplatePolicy>> {
    Ok(
      self
        .policies_by_id
        .lock()
        .await
        .values()
        .filter(|policy| policy.workspace_id == workspace_id)
        .cloned()
        .collect(),
    )
  }

  async fn list_policies_for_template(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Vec<WorkspaceTemplatePolicy>> {
    Ok(
      self
        .policies_by_id
        .lock()
        .await
        .values()
        .filter(|policy| policy.template_id == template_id)
        .cloned()
        .collect(),
    )
  }

  async fn update_policy(&self, policy: &WorkspaceTemplatePolicy) -> AuthResult<()> {
    self.policies_by_id.lock().await.insert(policy.id, policy.clone());
    Ok(())
  }

  async fn delete_policy(&self, id: WorkspaceTemplatePolicyId) -> AuthResult<()> {
    self.policies_by_id.lock().await.remove(&id);
    Ok(())
  }

  async fn create_instance(&self, instance: &WorkspaceTemplateInstance) -> AuthResult<()> {
    self.instances_by_id.lock().await.insert(instance.id, instance.clone());
    Ok(())
  }

  async fn get_instance(&self, id: WorkspaceTemplateInstanceId) -> AuthResult<Option<WorkspaceTemplateInstance>> {
    Ok(self.instances_by_id.lock().await.get(&id).cloned())
  }

  async fn list_instances_for_workspace(
    &self,
    workspace_id: WorkspaceId,
  ) -> AuthResult<Vec<WorkspaceTemplateInstance>> {
    Ok(
      self
        .instances_by_id
        .lock()
        .await
        .values()
        .filter(|instance| instance.workspace_id == workspace_id)
        .cloned()
        .collect(),
    )
  }

  async fn list_instances_for_template(
    &self,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Vec<WorkspaceTemplateInstance>> {
    Ok(
      self
        .instances_by_id
        .lock()
        .await
        .values()
        .filter(|instance| instance.template_id == template_id)
        .cloned()
        .collect(),
    )
  }

  async fn find_instance(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<WorkspaceTemplateInstance>> {
    Ok(
      self
        .instances_by_id
        .lock()
        .await
        .values()
        .find(|instance| instance.workspace_id == workspace_id && instance.template_id == template_id)
        .cloned(),
    )
  }

  async fn update_instance(&self, instance: &WorkspaceTemplateInstance) -> AuthResult<()> {
    self.instances_by_id.lock().await.insert(instance.id, instance.clone());
    Ok(())
  }

  async fn delete_instance(&self, id: WorkspaceTemplateInstanceId) -> AuthResult<()> {
    self.instances_by_id.lock().await.remove(&id);
    Ok(())
  }

  async fn begin_central_source_retirement(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<Option<RetiringTemplateSource>> {
    let source = self
      .catalog_entries_by_id
      .lock()
      .await
      .get(&template_id)
      .map(|entry| entry.source)
      .ok_or_else(|| AuthError::NotFound("template catalog entry".to_string()))?;
    let mut instances = self.instances_by_id.lock().await;
    let Some(instance) = instances
      .values_mut()
      .find(|instance| instance.workspace_id == workspace_id && instance.template_id == template_id)
    else {
      return Ok(None);
    };
    instance.retire();
    Ok(Some(RetiringTemplateSource {
      instance_id: instance.id,
      source,
      workspace_doc_id: instance.workspace_doc_id,
      workspace_doc_key: instance.workspace_doc_key.clone(),
    }))
  }

  async fn complete_central_source_retirement(
    &self,
    workspace_id: WorkspaceId,
    template_id: TemplateCatalogEntryId,
  ) -> AuthResult<()> {
    if let Some(instance) = self
      .instances_by_id
      .lock()
      .await
      .values_mut()
      .find(|instance| instance.workspace_id == workspace_id && instance.template_id == template_id)
    {
      instance.workspace_doc_id = None;
      instance.workspace_doc_key = None;
    }
    Ok(())
  }

  async fn create_import_job(&self, job: &TemplateImportJob) -> AuthResult<()> {
    self.import_job_states.lock().await.push(job.state);
    self.import_jobs_by_id.lock().await.insert(job.id, job.clone());
    Ok(())
  }

  async fn get_import_job(&self, id: TemplateImportJobId) -> AuthResult<Option<TemplateImportJob>> {
    Ok(self.import_jobs_by_id.lock().await.get(&id).cloned())
  }

  async fn update_import_job(&self, job: &TemplateImportJob) -> AuthResult<()> {
    self.import_job_states.lock().await.push(job.state);
    self.import_jobs_by_id.lock().await.insert(job.id, job.clone());
    Ok(())
  }

  async fn list_import_jobs(&self, _skip: i64, _take: i64) -> AuthResult<Vec<TemplateImportJob>> {
    Ok(self.import_jobs_by_id.lock().await.values().cloned().collect())
  }

  async fn pending_release_default_ids(&self, _workspace: WorkspaceId) -> AuthResult<Vec<TemplateCatalogEntryId>> {
    Ok(Vec::new())
  }

  async fn withdrawn_release_policy_ids(&self, _workspace: WorkspaceId) -> AuthResult<Vec<WorkspaceTemplatePolicyId>> {
    Ok(Vec::new())
  }

  async fn create_reconcile_job(&self, _job: &TemplateReconcileJob) -> AuthResult<()> {
    Self::not_implemented()
  }

  async fn get_reconcile_job(&self, _id: TemplateReconcileJobId) -> AuthResult<Option<TemplateReconcileJob>> {
    Self::not_implemented()
  }

  async fn update_reconcile_job(&self, _job: &TemplateReconcileJob) -> AuthResult<()> {
    Self::not_implemented()
  }

  async fn list_reconcile_jobs(&self, _skip: i64, _take: i64) -> AuthResult<Vec<TemplateReconcileJob>> {
    Self::not_implemented()
  }

  async fn list_distinct_policy_workspace_ids(&self) -> AuthResult<Vec<WorkspaceId>> {
    Self::not_implemented()
  }

  async fn list_distinct_instance_workspace_ids(&self) -> AuthResult<Vec<WorkspaceId>> {
    Self::not_implemented()
  }

  // ── Builtin Bridge stubs (not used by existing tests) ────────────────────

  async fn list_default_policies(&self) -> AuthResult<Vec<TemplateDefaultPolicy>> {
    Ok(vec![])
  }

  async fn upsert_default_policy(&self, _policy: &TemplateDefaultPolicy) -> AuthResult<()> {
    Self::not_implemented()
  }

  async fn set_default_policy_apply_flag(&self, _template_id: TemplateCatalogEntryId, _apply: bool) -> AuthResult<()> {
    Self::not_implemented()
  }

  async fn workspace_initial_content_policy(
    &self,
    _workspace_id: WorkspaceId,
  ) -> AuthResult<myoxus_domain::entities::WorkspaceInitialContentPolicy> {
    Ok(myoxus_domain::entities::WorkspaceInitialContentPolicy::LegacyDefaults)
  }

  async fn apply_default_policies_to_new_workspace(&self, _workspace_id: WorkspaceId) -> AuthResult<usize> {
    Ok(0)
  }

  async fn bump_builder_version(&self, _slug: &str) -> AuthResult<u32> {
    Self::not_implemented()
  }

  async fn list_workspaces_with_builtin_slug(&self, _slug: &str) -> AuthResult<Vec<WorkspaceId>> {
    Ok(vec![])
  }

  async fn list_builtin_reconcile_entries(
    &self,
    _workspace_id: WorkspaceId,
    _locale: &str,
  ) -> AuthResult<Vec<BuiltinReconcileEntry>> {
    Ok(vec![])
  }

  async fn upsert_builtin_instance_applied(
    &self,
    _workspace_id: WorkspaceId,
    _slug: &str,
    _applied_hash: &str,
    _locale: &str,
    _doc_id: Option<&str>,
  ) -> AuthResult<()> {
    Self::not_implemented()
  }

  async fn attribute_materialized_document(
    &self,
    _doc_id: DocId,
    _actor_id: UserId,
    _locale: &str,
    _purpose: crate::template_registry::bundle::TemplatePurpose,
  ) -> AuthResult<()> {
    Ok(())
  }

  async fn retire_builtin_instance(&self, _workspace_id: WorkspaceId, _slug: &str) -> AuthResult<()> {
    Self::not_implemented()
  }
}

fn test_manifest(template_id: &str) -> bundle::Manifest {
  bundle::Manifest {
    template_id: template_id.to_string(),
    version: "1.0.0".to_string(),
    title: "Weekly Standup".to_string(),
    description: Some("A template for weekly standups".to_string()),
    category: Some("meeting-notes".to_string()),
    tags: vec!["meetings".to_string(), "agile".to_string()],
    locale: Some("en".to_string()),
    kind: Some("page".to_string()),
    schema_version: None,
    min_server_version: None,
    checksum: None,
    preview_path: None,
    localized_contents: std::collections::BTreeMap::new(),
    title_policy: None,
    purpose: None,
    localized_titles: std::collections::BTreeMap::new(),
    localized_descriptions: std::collections::BTreeMap::new(),
    locales: std::collections::BTreeMap::new(),
    presentation: None,
    diagram: None,
  }
}

fn upstream_snapshot_zip() -> Vec<u8> {
  let mut buf = Vec::new();
  {
    let cursor = std::io::Cursor::new(&mut buf);
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::FileOptions::<()>::default();
    writer.start_file("workspace/page:home.snapshot.json", options).unwrap();
    std::io::Write::write_all(
      &mut writer,
      br#"{"meta":{"id":"page:home","title":"Portable template"},"blocks":{"type":"block","id":"page","flavour":"affine:page","props":{},"children":[]}}"#,
    )
    .unwrap();
    writer.finish().unwrap();
  }
  buf
}

fn valid_template_content() -> Vec<u8> {
  crate::markdown::markdown_to_yjs("Template", "Validated template content").expect("valid native template content")
}

fn valid_template_bundle(slug: &str) -> Vec<u8> {
  let manifest = bundle::Manifest {
    template_id: slug.to_string(),
    version: "1.0.0".to_string(),
    title: "Test Template".to_string(),
    description: Some("A template for audit contract tests".to_string()),
    category: Some("test".to_string()),
    tags: vec!["audit".to_string()],
    locale: None,
    kind: None,
    schema_version: None,
    min_server_version: None,
    checksum: None,
    preview_path: None,
    localized_contents: std::collections::BTreeMap::new(),
    title_policy: None,
    purpose: None,
    localized_titles: std::collections::BTreeMap::new(),
    localized_descriptions: std::collections::BTreeMap::new(),
    locales: std::collections::BTreeMap::new(),
    presentation: None,
    diagram: None,
  };
  bundle::create_export_bundle(
    &manifest,
    &valid_template_content(),
    None,
    &std::collections::BTreeMap::new(),
  )
  .expect("test bundle should be exportable")
}

async fn seed_published_template(
  service: &TemplateRegistryService,
  user_id: Uuid,
  slug: &str,
) -> (TemplateCatalogEntry, TemplateRevision) {
  let bundle = valid_template_bundle(slug);
  let outcome = service
    .import_from_bundle_with_filename_detailed(&bundle, "audit-contract.template.zip", user_id)
    .await
    .expect("template import should succeed");
  assert!(
    outcome.warnings.is_empty(),
    "seed bundle should import without warnings"
  );

  let revision = service
    .publish_revision(outcome.revision.id)
    .await
    .expect("template publish should succeed");
  (outcome.entry, revision)
}

async fn recorded_audit_event(
  store: &Arc<RecordingTemplateRegistryStore>,
  event_type: &str,
) -> TemplateRegistryAuditEvent {
  store
    .audit_events_by_id
    .lock()
    .await
    .values()
    .find(|event| event.event_type == event_type)
    .cloned()
    .unwrap_or_else(|| panic!("expected audit event {event_type}"))
}

fn invalid_upstream_snapshot_zip_missing_blocks() -> Vec<u8> {
  let mut buf = Vec::new();
  {
    let cursor = std::io::Cursor::new(&mut buf);
    let mut writer = zip::ZipWriter::new(cursor);
    let options = zip::write::FileOptions::<()>::default();
    writer.start_file("workspace/page:home.snapshot.json", options).unwrap();
    std::io::Write::write_all(&mut writer, br#"{"meta":{"id":"page:home"}}"#).unwrap();
    writer.finish().unwrap();
  }
  buf
}

fn redact_validation_report_for_snapshot(mut report: Value) -> Value {
  let Some(obj) = report.as_object_mut() else {
    return report;
  };

  if obj.contains_key("started_at") {
    obj.insert("started_at".to_string(), Value::String("<ts>".to_string()));
  }
  if obj.get("finished_at").map(|value| !value.is_null()).unwrap_or(false) {
    obj.insert("finished_at".to_string(), Value::String("<ts>".to_string()));
  }

  if let Some(stages) = obj.get_mut("stages").and_then(Value::as_array_mut) {
    for stage in stages {
      if let Some(stage_obj) = stage.as_object_mut() {
        stage_obj.insert("duration_ms".to_string(), Value::Number(0.into()));
      }
    }
  }

  if let Some(error_obj) = obj.get_mut("error").and_then(Value::as_object_mut)
    && error_obj.contains_key("message")
  {
    error_obj.insert("message".to_string(), Value::String("<msg>".to_string()));
  }

  report
}

fn telemetry_event_count(telemetry: &TelemetryService, event_name: &str) -> u64 {
  telemetry
    .events_by_name()
    .into_iter()
    .find(|(name, _)| name == event_name)
    .map(|(_, count)| count)
    .unwrap_or(0)
}

#[tokio::test]
async fn client_report_cannot_retire_a_server_owned_builtin_binding() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store);

  let error = service
    .report_builder_trashed(Uuid::new_v4(), "meeting-notes")
    .await
    .expect_err("client lifecycle state must not retire a Registry binding");

  assert!(matches!(error, AuthError::InvalidInput(_)));
}

#[tokio::test]
async fn import_from_bundle_creates_and_completes_import_job() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let manifest = test_manifest("weekly-standup");
  let bundle = bundle::create_export_bundle(
    &manifest,
    &valid_template_content(),
    None,
    &std::collections::BTreeMap::new(),
  )
  .unwrap();
  let user_id = Uuid::new_v4();

  let outcome = service
    .import_from_bundle_with_filename_detailed(&bundle, "weekly-standup.zip", user_id)
    .await
    .unwrap();

  assert_eq!(outcome.entry.slug, "weekly-standup");
  assert_eq!(outcome.revision.state, RevisionState::Validated);

  let job_states = store.import_job_states.lock().await.clone();
  assert_eq!(
    job_states,
    vec![JobState::Pending, JobState::Running, JobState::Completed]
  );

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  assert_eq!(job.state, JobState::Completed);
  assert_eq!(job.result_revision_id, Some(outcome.revision.id));
  let report = job.validation_report.expect("job report");
  assert_eq!(report["status"], "completed");
  assert_eq!(report["error_catalog_version"], TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION);
  assert_eq!(
    report["result_revision_id"],
    Value::String(outcome.revision.id.to_string())
  );
  let stage_names: Vec<String> = report["stages"]
    .as_array()
    .expect("stages array")
    .iter()
    .map(|stage| stage["name"].as_str().unwrap().to_string())
    .collect();
  assert_eq!(
    stage_names,
    vec!["detect", "unpack", "normalize", "validate", "persist"]
  );
  assert_eq!(report["warnings"].as_array().unwrap().len(), 0);

  // Simulate an interrupted validation pass leaving the committed revision in Draft:
  // re-importing the identical bundle must recover and transition it to Validated.
  {
    let mut revisions = store.revisions_by_id.lock().await;
    let rev = revisions.get_mut(&outcome.revision.id).expect("stored revision");
    rev.state = RevisionState::Draft;
  }
  let recovered = service
    .import_from_bundle_with_filename_detailed(&bundle, "weekly-standup.zip", user_id)
    .await
    .expect("idempotent retry must recover Draft revision");
  assert_eq!(recovered.revision.id, outcome.revision.id);
  assert_eq!(recovered.revision.state, RevisionState::Validated);
}

#[tokio::test]
async fn import_from_bundle_records_failed_job_report_on_validation_error() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let manifest = test_manifest("");
  let bundle = bundle::create_export_bundle(
    &manifest,
    &valid_template_content(),
    None,
    &std::collections::BTreeMap::new(),
  )
  .unwrap();
  let user_id = Uuid::new_v4();

  let err = service
    .import_from_bundle_with_filename_detailed(&bundle, "broken.zip", user_id)
    .await
    .unwrap_err();
  assert!(matches!(err, AuthError::InvalidInput(_)));

  let job_states = store.import_job_states.lock().await.clone();
  assert_eq!(job_states, vec![JobState::Pending, JobState::Running, JobState::Failed]);

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  assert_eq!(job.state, JobState::Failed);
  assert!(job.result_revision_id.is_none());

  let report = job.validation_report.expect("job report");
  assert_eq!(report["status"], "failed");
  assert_eq!(report["failed_stage"], "validate");
  assert_eq!(report["error"]["code"], "MISSING_FIELD");
  assert_eq!(report["error"]["path"], "/manifest/template_id");
  let stage_names: Vec<String> = report["stages"]
    .as_array()
    .expect("stages array")
    .iter()
    .map(|stage| stage["name"].as_str().unwrap().to_string())
    .collect();
  assert_eq!(stage_names, vec!["detect", "unpack", "normalize", "validate"]);
  assert_eq!(report["validation_errors"].as_array().unwrap().len(), 1);
}

#[tokio::test]
async fn import_from_bundle_records_failed_job_report_on_parse_error() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();
  let bundle = b"this is not a zip archive";

  let err = service
    .import_from_bundle_with_filename_detailed(bundle, "broken.zip", user_id)
    .await
    .unwrap_err();
  assert!(matches!(err, AuthError::InvalidInput(_)));

  let job_states = store.import_job_states.lock().await.clone();
  assert_eq!(job_states, vec![JobState::Pending, JobState::Running, JobState::Failed]);

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  assert_eq!(job.state, JobState::Failed);
  assert!(job.result_revision_id.is_none());

  let report = job.validation_report.expect("job report");
  assert_eq!(report["status"], "failed");
  assert_eq!(report["failed_stage"], "detect");
  assert_eq!(report["detected_format"], Value::Null);
  assert_eq!(report["normalized"], Value::Null);
  assert_eq!(report["ignored_entries_count"], Value::Null);
  assert_eq!(report["error"]["code"], "ZIP_INVALID");
  assert!(
    report["error"]["message"]
      .as_str()
      .unwrap()
      .contains("invalid ZIP archive")
  );
  let stage_names: Vec<String> = report["stages"]
    .as_array()
    .expect("stages array")
    .iter()
    .map(|stage| stage["name"].as_str().unwrap().to_string())
    .collect();
  assert_eq!(stage_names, vec!["detect"]);
  assert!(report["validation_errors"].as_array().unwrap().is_empty());
}

#[tokio::test]
async fn import_from_bundle_parse_error_report_snapshot() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();

  let err = service
    .import_from_bundle_with_filename_detailed(b"this is not a zip archive", "broken.zip", user_id)
    .await
    .unwrap_err();
  assert!(matches!(err, AuthError::InvalidInput(_)));

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  let report = job.validation_report.expect("job report");
  let snapshot = redact_validation_report_for_snapshot(report);

  assert_eq!(
    snapshot,
    serde_json::json!({
      "error_catalog_version": TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION,
      "status": "failed",
      "started_at": "<ts>",
      "finished_at": "<ts>",
      "detected_format": Value::Null,
      "normalized": Value::Null,
      "ignored_entries_count": Value::Null,
      "result_revision_id": Value::Null,
      "stages": [
        { "name": "detect", "duration_ms": 0 }
      ],
      "warnings": [],
      "validation_errors": [],
      "error": {
        "code": "ZIP_INVALID",
        "message": "<msg>",
        "operation": "import",
        "path": Value::Null,
        "stage": "detect"
      },
      "failed_stage": "detect"
    })
  );
}

#[tokio::test]
async fn import_from_bundle_records_pointer_for_snapshot_parse_error() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();
  let bundle = invalid_upstream_snapshot_zip_missing_blocks();

  let err = service
    .import_from_bundle_with_filename_detailed(&bundle, "broken-upstream.zip", user_id)
    .await
    .unwrap_err();
  assert!(matches!(err, AuthError::InvalidInput(_)));

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  let report = job.validation_report.expect("job report");
  assert_eq!(report["status"], "failed");
  assert_eq!(report["failed_stage"], "detect");
  assert_eq!(report["error"]["code"], "SNAPSHOT_BLOCKS_MISSING");
  assert_eq!(report["error"]["path"], "/snapshots/0/blocks");
}

#[tokio::test]
async fn import_from_bundle_persists_format_metadata_for_canonical_input() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let manifest = test_manifest("canonical-template");
  let bundle = bundle::create_export_bundle(
    &manifest,
    &valid_template_content(),
    None,
    &std::collections::BTreeMap::new(),
  )
  .unwrap();
  let user_id = Uuid::new_v4();

  let outcome = service
    .import_from_bundle_with_filename_detailed(&bundle, "canonical.template.zip", user_id)
    .await
    .unwrap();
  assert_eq!(outcome.detected_format, bundle::BundleFormat::TemplateBundle);
  assert!(!outcome.normalized);

  let revision = store
    .revisions_by_id
    .lock()
    .await
    .get(&outcome.revision.id)
    .cloned()
    .expect("revision should be stored");
  assert_eq!(revision.source_format, bundle::BundleFormat::TemplateBundle.as_str());
  assert_eq!(revision.detected_format, bundle::BundleFormat::TemplateBundle.as_str());
  assert_eq!(revision.normalizer_version, "none");
  assert_eq!(revision.ignored_entries_count, 0);
  assert_eq!(revision.error_catalog_version, TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION);
  assert_eq!(
    revision.release_notes.as_deref(),
    Some("A template for weekly standups"),
    "release notes should default to manifest description when explicit release_notes are absent"
  );
  assert!(
    revision.normalization_warnings.is_empty(),
    "canonical bundles should not persist normalization warnings for valid manifests"
  );

  // An older ZIP encoder can produce different archive bytes for precisely
  // this payload. Preserve its stored locator while checking all members.
  let mut writer = zip::ZipWriter::new_append(std::io::Cursor::new(bundle.clone())).unwrap();
  writer.set_comment("previous encoder").unwrap();
  let stored_bytes = writer.finish().unwrap().into_inner();
  let stored_hash = compute_content_hash(&stored_bytes);
  let stored = bundle::parse_bundle(&stored_bytes).unwrap();
  let mut incoming = bundle::parse_bundle(&bundle).unwrap();
  let mut revision = revision;
  revision.bundle_blob_id = Some(format!(
    "template-registry/bundles/{}/{}/{}.zip",
    stored.manifest.template_id, stored.manifest.version, stored_hash
  ));
  assert!(ensure_same_revision_content(&revision, &incoming, &compute_content_hash(&bundle)).is_err());
  ensure_same_stored_revision_content(&revision, &incoming, &stored, &stored_hash).unwrap();
  assert!(ensure_same_stored_revision_content(&revision, &incoming, &stored, "changed archive").is_err());
  incoming.preview_bytes = Some(b"changed preview".to_vec());
  assert!(ensure_same_stored_revision_content(&revision, &incoming, &stored, &stored_hash).is_err());
  incoming.preview_bytes = None;
  incoming
    .localized_contents
    .insert("de".into(), b"changed locale".to_vec());
  assert!(ensure_same_stored_revision_content(&revision, &incoming, &stored, &stored_hash).is_err());
}

#[tokio::test]
async fn import_from_bundle_persists_format_metadata_for_normalized_input() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let bundle = upstream_snapshot_zip();
  let user_id = Uuid::new_v4();

  let outcome = service
    .import_from_bundle_with_filename_detailed(&bundle, "meeting.affine.zip", user_id)
    .await
    .unwrap();
  assert_eq!(outcome.detected_format, bundle::BundleFormat::UpstreamSnapshotZip);
  assert!(outcome.normalized);

  let revision = store
    .revisions_by_id
    .lock()
    .await
    .get(&outcome.revision.id)
    .cloned()
    .expect("revision should be stored");
  assert_eq!(
    revision.source_format,
    bundle::BundleFormat::UpstreamSnapshotZip.as_str()
  );
  assert_eq!(revision.detected_format, bundle::BundleFormat::TemplateBundle.as_str());
  assert_eq!(revision.normalizer_version, TEMPLATE_REGISTRY_NORMALIZER_VERSION);
  assert_eq!(revision.ignored_entries_count, 0);
  assert_eq!(revision.error_catalog_version, TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION);
  assert_eq!(
    revision.release_notes.as_deref(),
    Some("Auto-imported template"),
    "raw workspace imports should derive release notes from normalized manifest description"
  );
  assert_eq!(revision.normalization_warnings.len(), 2);
  assert!(
    revision
      .normalization_warnings
      .iter()
      .any(|warning| warning.code == "MISSING_OPTIONAL_FIELD" && warning.path.as_deref() == Some("/manifest/category"))
  );
  assert!(
    revision
      .normalization_warnings
      .iter()
      .any(|warning| warning.code == "EMPTY_TAGS" && warning.path.as_deref() == Some("/manifest/tags"))
  );
}

#[tokio::test]
async fn import_from_bundle_records_format_normalized_audit_event_for_normalized_input() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let bundle = upstream_snapshot_zip();
  let user_id = Uuid::new_v4();

  let outcome = service
    .import_from_bundle_with_filename_detailed(&bundle, "meeting.affine.zip", user_id)
    .await
    .unwrap();

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  let job_id_string = job.id.to_string();
  let revision_id_string = outcome.revision.id.to_string();
  let event = recorded_audit_event(&store, TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT).await;

  assert_eq!(event.action, TemplateRegistryAuditAction::Imported);
  assert_eq!(event.actor_user_id, Some(user_id));
  assert_eq!(event.import_job_id, Some(job.id));
  assert_eq!(event.template_id, Some(outcome.entry.id));
  assert_eq!(event.revision_id, Some(outcome.revision.id));
  assert_eq!(
    event.source_format.as_deref(),
    Some(bundle::BundleFormat::UpstreamSnapshotZip.as_str())
  );
  assert_eq!(
    event.detected_format.as_deref(),
    Some(bundle::BundleFormat::TemplateBundle.as_str())
  );
  assert_eq!(
    event.normalizer_version.as_deref(),
    Some(TEMPLATE_REGISTRY_NORMALIZER_VERSION)
  );
  assert_eq!(event.ignored_entries_count, Some(0));
  assert_eq!(
    event.error_catalog_version.as_deref(),
    Some(TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION)
  );
  assert_eq!(event.error_code.as_deref(), Some(TEMPLATE_AUDIT_ERROR_CODE_NONE));
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("job_id"))
      .and_then(serde_json::Value::as_str),
    Some(job_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("revision_id"))
      .and_then(serde_json::Value::as_str),
    Some(revision_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("normalized"))
      .and_then(serde_json::Value::as_bool),
    Some(true)
  );
}

#[tokio::test]
async fn import_from_bundle_records_format_rejected_audit_event_for_unsupported_template_json() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();
  let unsupported_template_json = serde_json::json!({
    "name": "contract-template",
    "type": "template",
    "content": {"blocks": []}
  })
  .to_string()
  .into_bytes();

  let err = service
    .import_from_bundle_with_filename_detailed(&unsupported_template_json, "unsupported-template.json", user_id)
    .await
    .unwrap_err();
  assert!(matches!(err, AuthError::InvalidInput(_)));

  let job = store
    .import_jobs_by_id
    .lock()
    .await
    .values()
    .next()
    .cloned()
    .expect("import job should exist");
  let event = recorded_audit_event(&store, TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT).await;

  assert_eq!(event.action, TemplateRegistryAuditAction::Failed);
  assert_eq!(event.actor_user_id, Some(user_id));
  assert_eq!(event.import_job_id, Some(job.id));
  assert_eq!(event.template_id, None);
  assert_eq!(event.revision_id, None);
  assert_eq!(event.source_format.as_deref(), Some(TEMPLATE_AUDIT_UNKNOWN_VALUE));
  assert_eq!(event.detected_format.as_deref(), Some(TEMPLATE_AUDIT_UNKNOWN_VALUE));
  assert_eq!(event.normalizer_version.as_deref(), Some(TEMPLATE_AUDIT_UNKNOWN_VALUE));
  assert_eq!(event.ignored_entries_count, Some(0));
  assert_eq!(
    event.error_catalog_version.as_deref(),
    Some(TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION)
  );
  assert_eq!(event.error_code.as_deref(), Some("UNSUPPORTED_TEMPLATE_JSON"));
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("filename"))
      .and_then(serde_json::Value::as_str),
    Some("unsupported-template.json")
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("stage"))
      .and_then(serde_json::Value::as_str),
    Some("detect")
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("error_code"))
      .and_then(serde_json::Value::as_str),
    Some("UNSUPPORTED_TEMPLATE_JSON")
  );
}

#[tokio::test]
async fn telemetry_metrics_cover_import_and_reconcile_outcomes() {
  let telemetry = Arc::new(TelemetryService::in_memory_stub());
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone()).with_telemetry(telemetry.clone());
  let user_id = Uuid::new_v4();

  let canonical_bundle = bundle::create_export_bundle(
    &test_manifest("metric-canonical"),
    &valid_template_content(),
    None,
    &std::collections::BTreeMap::new(),
  )
  .expect("canonical bundle");
  let normalized_bundle = upstream_snapshot_zip();
  let rejected_bundle = invalid_upstream_snapshot_zip_missing_blocks();

  let canonical_outcome = service
    .import_from_bundle_with_filename_detailed(&canonical_bundle, "metric-canonical.zip", user_id)
    .await
    .expect("canonical import should succeed");
  assert!(!canonical_outcome.normalized);

  let normalized_outcome = service
    .import_from_bundle_with_filename_detailed(&normalized_bundle, "metric-normalized.affine.zip", user_id)
    .await
    .expect("normalized import should succeed");
  assert!(normalized_outcome.normalized);

  let rejected_err = service
    .import_from_bundle_with_filename_detailed(&rejected_bundle, "metric-rejected.zip", user_id)
    .await
    .expect_err("rejected import should fail");
  assert!(matches!(rejected_err, AuthError::InvalidInput(_)));

  assert_eq!(
    telemetry_event_count(&telemetry, TEMPLATE_IMPORT_COMPLETED_EVENT),
    2,
    "two successful imports should increment the completed counter"
  );
  assert_eq!(
    telemetry_event_count(&telemetry, TEMPLATE_IMPORT_FAILED_EVENT),
    1,
    "one rejected import should increment the failure counter"
  );
  assert_eq!(
    telemetry_event_count(&telemetry, TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT),
    1,
    "only the raw workspace import should count as normalized"
  );
  assert_eq!(
    telemetry_event_count(&telemetry, TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT),
    1,
    "the rejected import should count as rejected"
  );
  let import_prometheus = telemetry.render_prometheus();
  assert!(
    import_prometheus.contains("myoxus_frontend_event_count{event=\"template.import.completed\"} 2"),
    "Prometheus output should expose the completed import counter"
  );
  assert!(
    import_prometheus.contains("myoxus_frontend_event_count{event=\"template.import.failed\"} 1"),
    "Prometheus output should expose the failed import counter"
  );

  let reconcile_workspace_id = Uuid::new_v4();
  let (reconcile_entry, _) = seed_published_template(&service, user_id, "metric-reconcile").await;
  let _policy = service
    .assign_template_to_workspace(
      reconcile_workspace_id,
      reconcile_entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assignment should succeed");

  service
    .reconcile_workspace_templates(reconcile_workspace_id)
    .await
    .expect_err("missing materialization dependencies must fail closed");
  assert!(
    store
      .list_instances_for_workspace(reconcile_workspace_id)
      .await
      .unwrap()
      .is_empty()
  );
  assert_eq!(telemetry_event_count(&telemetry, TEMPLATE_RECONCILE_FAILED_EVENT), 1);
  assert_eq!(telemetry_event_count(&telemetry, TEMPLATE_RECONCILE_COMPLETED_EVENT), 0);

  let failing_telemetry = Arc::new(TelemetryService::in_memory_stub());
  let failing_store = Arc::new(RecordingTemplateRegistryStore::default());
  let failing_service = TemplateRegistryService::new(failing_store.clone())
    .with_telemetry(failing_telemetry.clone())
    .with_materialization(
      DocService::new(Arc::new(crate::doc::PanicDocStore)),
      Arc::new(NullBlobStorage),
    );
  let failing_workspace_id = Uuid::new_v4();
  let (failing_entry, _failing_revision) =
    seed_published_template(&failing_service, user_id, "metric-reconcile-fail").await;
  let _failing_policy = failing_service
    .assign_template_to_workspace(
      failing_workspace_id,
      failing_entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assignment should succeed");

  let failing_reconcile = failing_service
    .reconcile_workspace_templates(failing_workspace_id)
    .await
    .expect("reconcile should complete and mark the instance as error on materialization failure");
  let failed_instance = failing_reconcile
    .iter()
    .find(|instance| instance.template_id == failing_entry.id)
    .expect("reconcile should return the affected instance");
  assert_eq!(failed_instance.state, InstanceState::Error);
  assert_eq!(
    failed_instance.last_error_code.as_deref(),
    Some("MATERIALIZATION_FAILED")
  );
  assert!(
    failed_instance
      .last_error_message
      .as_deref()
      .unwrap_or_default()
      .contains("storage failure"),
    "error message should keep storage failure details for operators"
  );
  assert_eq!(
    telemetry_event_count(&failing_telemetry, TEMPLATE_RECONCILE_FAILED_EVENT),
    0,
    "soft materialization failures should not emit hard reconcile failure metrics"
  );
  assert_eq!(
    telemetry_event_count(&failing_telemetry, TEMPLATE_RECONCILE_COMPLETED_EVENT),
    1,
    "reconcile completion metric must still be emitted when instances are marked as error"
  );
  let failing_prometheus = failing_telemetry.render_prometheus();
  assert!(
    failing_prometheus.contains("myoxus_frontend_event_count{event=\"template.reconcile.completed\"} 1"),
    "Prometheus output should expose the completed reconcile counter for soft failures"
  );
}

#[test]
fn logging_event_name_constants_are_stable() {
  assert_eq!(TEMPLATE_AUDIT_ERROR_CODE_NONE, "NONE");
  assert_eq!(TEMPLATE_ASSIGNMENT_CREATED_EVENT, "template.assignment.created");
  assert_eq!(TEMPLATE_ASSIGNMENT_REMOVED_EVENT, "template.assignment.removed");
  assert_eq!(TEMPLATE_ASSIGNMENT_RETIRED_EVENT, "template.assignment.retired");
  assert_eq!(TEMPLATE_ASSIGNMENT_REJECTED_EVENT, "template.assignment.rejected");
  assert_eq!(TEMPLATE_DRIFT_SCAN_STARTED_EVENT, "template.drift.scan.started");
  assert_eq!(TEMPLATE_EXPORT_COMPLETED_EVENT, "template.export.completed");
  assert_eq!(TEMPLATE_IMPORT_FAILED_EVENT, "template.import.failed");
  assert_eq!(TEMPLATE_IMPORT_COMPLETED_EVENT, "template.import.completed");
  assert_eq!(
    TEMPLATE_IMPORT_FORMAT_NORMALIZED_EVENT,
    "template.import.format.normalized"
  );
  assert_eq!(TEMPLATE_IMPORT_FORMAT_REJECTED_EVENT, "template.import.format.rejected");
  assert_eq!(TEMPLATE_IMPORT_STARTED_EVENT, "template.import.started");
  assert_eq!(TEMPLATE_IMPORT_VALIDATED_EVENT, "template.import.validated");
  assert_eq!(TEMPLATE_INSTANCE_DETACHED_EVENT, "template.instance.detached");
  assert_eq!(TEMPLATE_INSTANCE_RETIRED_EVENT, "template.instance.retired");
  assert_eq!(TEMPLATE_RECONCILE_FAILED_EVENT, "template.reconcile.failed");
  assert_eq!(TEMPLATE_RECONCILE_COMPLETED_EVENT, "template.reconcile.completed");
  assert_eq!(TEMPLATE_RECONCILE_STARTED_EVENT, "template.reconcile.started");
  assert_eq!(TEMPLATE_REVISION_PUBLISHED_EVENT, "template.revision.published");
  assert_eq!(
    TEMPLATE_REVISION_PUBLISH_FAILED_EVENT,
    "template.revision.publish.failed"
  );
}

#[tokio::test]
async fn remove_template_assignment_records_audit_event_contract() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let slug = format!("remove-audit-{}", Uuid::new_v4().simple());

  let (entry, revision) = seed_published_template(&service, user_id, &slug).await;
  let policy = service
    .assign_template_to_workspace(
      workspace_id,
      entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assignment should succeed");
  let policy_id_string = policy.id.to_string();
  let workspace_id_string = workspace_id.to_string();
  let template_id_string = entry.id.to_string();
  let revision_id_string = revision.id.to_string();

  service
    .remove_template_assignment(policy.id)
    .await
    .expect("removal should succeed");

  let event = recorded_audit_event(&store, TEMPLATE_ASSIGNMENT_REMOVED_EVENT).await;
  assert_eq!(event.action, TemplateRegistryAuditAction::Deleted);
  assert_eq!(event.actor_user_id, None);
  assert_eq!(event.template_id, Some(entry.id));
  assert_eq!(event.revision_id, Some(revision.id));
  assert_eq!(event.workspace_id, Some(workspace_id));
  assert_eq!(event.policy_id, Some(policy.id));
  assert_eq!(event.instance_id, None);
  assert_eq!(event.import_job_id, None);
  assert_eq!(event.source_format.as_deref(), Some("myoxus_bundle"));
  assert_eq!(event.detected_format.as_deref(), Some("myoxus_bundle"));
  assert_eq!(event.normalizer_version.as_deref(), Some("none"));
  assert_eq!(event.error_code.as_deref(), Some("NONE"));
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("policy_id"))
      .and_then(serde_json::Value::as_str),
    Some(policy_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("workspace_id"))
      .and_then(serde_json::Value::as_str),
    Some(workspace_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("template_id"))
      .and_then(serde_json::Value::as_str),
    Some(template_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("revision_id"))
      .and_then(serde_json::Value::as_str),
    Some(revision_id_string.as_str())
  );
}

#[tokio::test]
async fn retire_template_assignment_records_audit_event_contract() {
  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone());
  let user_id = Uuid::new_v4();
  let workspace_id = Uuid::new_v4();
  let slug = format!("retire-audit-{}", Uuid::new_v4().simple());

  let (entry, revision) = seed_published_template(&service, user_id, &slug).await;
  let policy = service
    .assign_template_to_workspace(
      workspace_id,
      entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::SeedOnce,
    )
    .await
    .expect("assignment should succeed");

  let instance = WorkspaceTemplateInstance {
    id: Uuid::new_v4(),
    workspace_id,
    template_id: entry.id,
    revision_id: revision.id,
    workspace_doc_id: None,
    workspace_doc_key: None,
    state: InstanceState::Ok,
    last_applied_hash: None,
    current_hash: None,
    last_synced_at: Some(chrono::Utc::now()),
    detached_at: None,
    retired_at: None,
    last_error_code: None,
    last_error_message: None,
    expected_hash: None,
    locale_hash: None,
  };
  store
    .create_instance(&instance)
    .await
    .expect("instance seed should succeed");

  let policy_id_string = policy.id.to_string();
  let workspace_id_string = workspace_id.to_string();
  let template_id_string = entry.id.to_string();
  let revision_id_string = revision.id.to_string();
  let instance_id_string = instance.id.to_string();

  service
    .retire_template_assignment(policy.id)
    .await
    .expect("retirement should succeed");

  let event = recorded_audit_event(&store, TEMPLATE_ASSIGNMENT_RETIRED_EVENT).await;
  assert_eq!(event.action, TemplateRegistryAuditAction::Deleted);
  assert_eq!(event.actor_user_id, None);
  assert_eq!(event.template_id, Some(entry.id));
  assert_eq!(event.revision_id, Some(revision.id));
  assert_eq!(event.workspace_id, Some(workspace_id));
  assert_eq!(event.policy_id, Some(policy.id));
  assert_eq!(event.instance_id, Some(instance.id));
  assert_eq!(event.import_job_id, None);
  assert_eq!(event.source_format.as_deref(), Some("myoxus_bundle"));
  assert_eq!(event.detected_format.as_deref(), Some("myoxus_bundle"));
  assert_eq!(event.normalizer_version.as_deref(), Some("none"));
  assert_eq!(event.error_code.as_deref(), Some("NONE"));
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("policy_id"))
      .and_then(serde_json::Value::as_str),
    Some(policy_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("workspace_id"))
      .and_then(serde_json::Value::as_str),
    Some(workspace_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("template_id"))
      .and_then(serde_json::Value::as_str),
    Some(template_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("revision_id"))
      .and_then(serde_json::Value::as_str),
    Some(revision_id_string.as_str())
  );
  assert_eq!(
    event
      .payload_json
      .as_ref()
      .and_then(|json| json.get("instance_id"))
      .and_then(serde_json::Value::as_str),
    Some(instance_id_string.as_str())
  );

  let stored_instance = store
    .get_instance(instance.id)
    .await
    .expect("retired instance lookup should succeed")
    .expect("retired instance should still exist");
  assert_eq!(stored_instance.state, InstanceState::Retired);
  assert!(stored_instance.retired_at.is_some());
}

#[test]
fn import_job_summary_serializes_required_fields_and_stable_error_contract() {
  let started_at = Utc::now();
  let finished_at = started_at + chrono::Duration::seconds(5);
  let warning = bundle::ValidationError {
    code: "EMPTY_TAGS".to_string(),
    message: "manifest has no tags".to_string(),
    field: Some("tags".to_string()),
    path: Some("/manifest/tags".to_string()),
    severity: bundle::ValidationSeverity::Warning,
  };
  let validation_error = bundle::ValidationError {
    code: "UNSUPPORTED_TEMPLATE_JSON".to_string(),
    message: "upstream template json is not supported".to_string(),
    field: Some("content".to_string()),
    path: Some("/content".to_string()),
    severity: bundle::ValidationSeverity::Error,
  };
  let completed_value = {
    let mut summary = TemplateImportJobSummary::new(started_at);
    summary.push_stage("detect", std::time::Duration::from_millis(11));
    summary.detected_format = Some(bundle::BundleFormat::TemplateBundle.as_str().to_string());
    summary.normalized = Some(false);
    summary.ignored_entries_count = Some(1);
    summary
      .complete(finished_at, Uuid::new_v4(), vec![warning.clone()])
      .into_value()
  };

  assert_eq!(completed_value["status"], "completed");
  assert_eq!(
    completed_value["error_catalog_version"],
    TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION
  );
  assert!(
    completed_value["started_at"].is_string(),
    "completed summary must include started_at"
  );
  assert!(
    completed_value["finished_at"].is_string(),
    "completed summary must include finished_at"
  );
  assert!(
    completed_value["result_revision_id"].is_string(),
    "completed summary must include result_revision_id"
  );
  assert_eq!(completed_value["detected_format"], "myoxus_bundle");
  assert_eq!(completed_value["normalized"], false);
  assert_eq!(completed_value["ignored_entries_count"], 1);
  assert!(completed_value["error"].is_null());
  assert!(completed_value["failed_stage"].is_null());
  assert_eq!(
    completed_value["stages"]
      .as_array()
      .expect("completed summary stages should be an array")
      .len(),
    1
  );
  assert_eq!(
    completed_value["warnings"]
      .as_array()
      .expect("completed summary warnings should be an array")
      .len(),
    1
  );
  assert_eq!(completed_value["warnings"][0]["code"], "EMPTY_TAGS");
  assert_eq!(completed_value["warnings"][0]["path"], "/manifest/tags");

  let failed_value = {
    let mut summary = TemplateImportJobSummary::new(started_at);
    summary.push_stage("validate", std::time::Duration::from_millis(8));
    summary
      .fail(
        finished_at,
        "validate",
        TemplateOperationErrorSummary {
          operation: TemplateRegistryOperation::Import.as_str(),
          stage: "validate",
          code: validation_error.code.clone(),
          message: validation_error.message.clone(),
          path: Some("/content".to_string()),
        },
        vec![validation_error],
      )
      .into_value()
  };

  assert_eq!(failed_value["status"], "failed");
  assert_eq!(
    failed_value["error_catalog_version"],
    TEMPLATE_REGISTRY_ERROR_CATALOG_VERSION
  );
  assert!(
    failed_value["started_at"].is_string(),
    "failed summary must include started_at"
  );
  assert!(
    failed_value["finished_at"].is_string(),
    "failed summary must include finished_at"
  );
  assert!(
    failed_value["result_revision_id"].is_null(),
    "failed summary must not include a result revision"
  );
  assert_eq!(failed_value["failed_stage"], "validate");
  assert!(
    failed_value["error"].is_object(),
    "failed summary must include a structured error"
  );
  assert_eq!(failed_value["error"]["code"], "UNSUPPORTED_TEMPLATE_JSON");
  assert_eq!(failed_value["error"]["operation"], "import");
  assert_eq!(failed_value["error"]["stage"], "validate");
  assert_eq!(
    failed_value["error"]["message"],
    "upstream template json is not supported"
  );
  assert_eq!(failed_value["error"]["path"], "/content");
  assert_eq!(
    failed_value["validation_errors"]
      .as_array()
      .expect("validation_errors should be an array")
      .len(),
    1
  );
}

#[test]
fn derive_release_notes_prefers_explicit_manifest_field() {
  let with_snake_case = serde_json::json!({
    "release_notes": "  from snake_case  "
  });
  assert_eq!(
    derive_release_notes(&with_snake_case, Some("fallback")),
    Some("from snake_case".to_string())
  );

  let with_camel_case = serde_json::json!({
    "releaseNotes": "from camelCase"
  });
  assert_eq!(
    derive_release_notes(&with_camel_case, Some("fallback")),
    Some("from camelCase".to_string())
  );

  let no_field = serde_json::json!({});
  assert_eq!(
    derive_release_notes(&no_field, Some("  fallback description  ")),
    Some("fallback description".to_string())
  );
  assert_eq!(derive_release_notes(&no_field, Some("   ")), None);
}

#[test]
fn content_hash_is_stable_and_hex_encoded() {
  let empty_hash = compute_content_hash(b"");
  let abc_hash = compute_content_hash(b"abc");
  let abcd_hash = compute_content_hash(b"abcd");

  assert_eq!(
    empty_hash,
    "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
  );
  assert_eq!(
    abc_hash,
    "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
  );
  assert_ne!(abc_hash, abcd_hash);
  assert!(abc_hash.chars().all(|c| c.is_ascii_hexdigit()));
  assert_eq!(abc_hash.len(), 64);
}

#[tokio::test]
async fn diagram_template_revision_is_excluded_from_reconcile_and_suggestions() {
  use crate::template_registry::bundle::{
    DiagramTemplateCategory, DiagramTemplateComplexity, DiagramTemplateEntry, DiagramTemplateFormat,
    DiagramTemplateManifest, compute_diagram_bundle_checksum, create_diagram_export_bundle,
  };
  use sha2::{Digest, Sha256};

  let store = Arc::new(RecordingTemplateRegistryStore::default());
  let service = TemplateRegistryService::new(store.clone()).with_materialization(
    DocService::new(Arc::new(crate::doc::PanicDocStore)),
    Arc::new(NullBlobStorage),
  );
  let workspace_id = Uuid::new_v4();
  let actor = Uuid::new_v4();
  let mmd = b"flowchart LR\n  A([Start]) --> B([Done])\n".to_vec();
  let mut manifest = bundle::Manifest {
    template_id: "myoxus-diagram-isolation-test".to_string(),
    version: "1.0.0".to_string(),
    title: "Diagram Isolation Bundle".to_string(),
    description: Some("Test diagram bundle".to_string()),
    category: Some("diagrams".to_string()),
    tags: vec!["diagram".to_string()],
    locale: Some("en".to_string()),
    kind: Some("diagram".to_string()),
    schema_version: Some(1),
    min_server_version: None,
    checksum: None,
    preview_path: None,
    localized_contents: std::collections::BTreeMap::new(),
    title_policy: None,
    purpose: None,
    localized_titles: std::collections::BTreeMap::new(),
    localized_descriptions: std::collections::BTreeMap::new(),
    locales: std::collections::BTreeMap::new(),
    presentation: None,
    diagram: Some(DiagramTemplateManifest {
      format: DiagramTemplateFormat::Mermaid,
      templates: vec![DiagramTemplateEntry {
        id: "starter-flow".to_string(),
        diagram_type: "flowchart".to_string(),
        category: DiagramTemplateCategory::Processes,
        complexity: DiagramTemplateComplexity::Starter,
        title: "Starter Flow".to_string(),
        description: "Basic flow".to_string(),
        locales: std::collections::BTreeMap::new(),
        tags: vec!["flow".to_string()],
        source_path: "templates/starter-flow.mmd".to_string(),
        source_sha256: hex::encode(Sha256::digest(&mmd)),
        preview_path: None,
        preview_sha256: None,
      }],
    }),
  };
  manifest.checksum = compute_diagram_bundle_checksum(&manifest, None);
  let zip_bytes = create_diagram_export_bundle(
    &manifest,
    &std::collections::BTreeMap::from([("starter-flow".to_string(), mmd)]),
    &std::collections::BTreeMap::new(),
    None,
  )
  .expect("build diagram bundle");

  let (entry, revision, _) = service
    .import_from_bundle(&zip_bytes, actor)
    .await
    .expect("import diagram bundle");
  assert_eq!(revision.state, RevisionState::Validated);
  let published = service
    .publish_revision(revision.id)
    .await
    .expect("publish diagram bundle");
  assert!(revision_is_diagram(&published));

  service
    .assign_template_to_workspace(
      workspace_id,
      entry.id,
      SelectionMode::Published,
      None,
      ProvisioningMode::ManagedUntilLocalEdit,
    )
    .await
    .expect("assign diagram bundle");

  let instances = service
    .reconcile_workspace_templates(workspace_id)
    .await
    .expect("reconcile skips diagram bundle");
  assert!(
    instances.is_empty(),
    "diagram bundles must never materialize workspace page documents"
  );

  let suggestion_service =
    crate::template_registry::suggestions::TemplateSuggestionService::new(Arc::new(service), None, None);
  let policy = store
    .list_policies_for_workspace(workspace_id)
    .await
    .unwrap()
    .into_iter()
    .next()
    .expect("assigned policy");
  assert!(
    !suggestion_service
      .revision_is_usable(&entry, &policy)
      .await
      .expect("check suggestion usability"),
    "diagram bundles must be excluded from page template suggestions"
  );
}
