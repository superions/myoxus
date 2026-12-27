// SPDX-License-Identifier: AGPL-3.0-or-later

use std::{
  collections::{BTreeMap, BTreeSet},
  sync::Arc,
};

use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::entities::{DocumentMetadataIndexRow, Workspace};
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use myoxus_domain::repositories::PageRequest;
use myoxus_domain::workspace_content_operation::{WorkspaceContentResourceKind, WorkspaceContentResourceRef};
use tracing::instrument;
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult, AuthService};
use crate::doc::DocService;
use crate::document_metadata_policy::DocumentMetadataPolicyService;
use crate::organizer::{
  OrganizerInconsistency, OrganizerLinkType, OrganizerService, OrganizerSnapshot, OrganizerSnapshotNode,
  TolerantOrganizerSnapshot,
};
use crate::permission::{AccessController, PermissionService, WorkspaceResource};
use crate::public::{PublicRepository, PublicService};
use crate::workspace::WorkspaceService;
use crate::workspace_tags::WorkspaceTagService;

use super::{
  OverviewDocument, OverviewPage, OverviewRegisterFacts, WorkspaceOverviewStore,
  compose_workspace_overview_with_inconsistencies, is_overview_document_key, ordinary_page,
};

/// Not a transport payload: adapters project the workspace identity and admitted
/// page fields explicitly, without serializing private settings into public data.
#[derive(Debug, Clone)]
pub struct WorkspaceOverviewRead {
  pub workspace: Workspace,
  pub page: OverviewPage,
  pub document_count: i64,
  pub register_page: PageRequest,
}

/// One admitted read capture for format adapters that materialize every page.
/// Keep its Organizer and settings together; only admitted document facts may
/// be narrowed to the adapter's successfully materialized inventory.
#[derive(Debug, Clone)]
pub struct WorkspaceOverviewSource {
  pub workspace: Workspace,
  pub organizer: OrganizerSnapshot,
  pub documents: Vec<OverviewDocument>,
  /// Dedicated channel for live `doc_kind = 'overview'` documents keyed by
  /// `None` (workspace root) or `Some(folder_id)`.
  pub overviews: BTreeMap<Option<String>, OverviewDocument>,
  pub organizer_inconsistencies: Vec<OrganizerInconsistency>,
}

fn register_page(request: PageRequest, count: i64) -> PageRequest {
  PageRequest {
    limit: request.limit.clamp(1, 50),
    // A lifecycle change can remove the last page between navigation and read.
    // Return the current first page rather than an obsolete empty page number.
    offset: if request.offset >= count {
      0
    } else {
      request.offset.max(0)
    },
  }
}

#[derive(Clone)]
pub struct WorkspaceOverviewService {
  workspace: WorkspaceService,
  documents: DocService,
  pub(super) metadata: DocumentMetadataPolicyService,
  pub(super) tags: Arc<WorkspaceTagService>,
  auth: AuthService,
  overview_store: Arc<dyn WorkspaceOverviewStore>,
  pub(super) html_catalog: Option<Arc<dyn myoxus_public_render::HtmlRendererProvider>>,
}

impl WorkspaceOverviewService {
  pub fn new(
    workspace: WorkspaceService,
    documents: DocService,
    metadata: DocumentMetadataPolicyService,
    tags: Arc<WorkspaceTagService>,
    auth: AuthService,
    overview_store: Arc<dyn WorkspaceOverviewStore>,
    html_catalog: Option<Arc<dyn myoxus_public_render::HtmlRendererProvider>>,
  ) -> Self {
    Self {
      workspace,
      documents,
      metadata,
      tags,
      auth,
      overview_store,
      html_catalog,
    }
  }

  #[instrument(skip_all, fields(%workspace_id, %user_id, folder_id = ?folder_id))]
  pub async fn read_authenticated(
    &self,
    user_id: Uuid,
    permission: &PermissionService,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    page_request: PageRequest,
    presentation: Option<myoxus_domain::workspace_overview::OverviewRegisterPresentation>,
  ) -> AuthResult<WorkspaceOverviewRead> {
    let (workspace, tolerant, facts, overviews) = self.authenticated_source(user_id, permission, workspace_id).await?;
    let mut page = select_overview_page(
      &tolerant.snapshot,
      &workspace.overview_settings,
      facts,
      &overviews,
      folder_id,
      presentation,
      false,
      &tolerant.inconsistencies,
    )?;
    if page.incomplete {
      tracing::warn!(
        %workspace_id,
        %user_id,
        folder_id = ?folder_id,
        revision = %tolerant.snapshot.revision,
        inconsistency_count = tolerant.inconsistencies.len(),
        "workspace_overview.served_incomplete_authenticated_page"
      );
    }
    let document_count = page.documents.len() as i64;
    let register_page = register_page(page_request, document_count);
    page.documents = page
      .documents
      .into_iter()
      .skip(register_page.offset as usize)
      .take(register_page.limit as usize)
      .collect();
    hydrate_overview_register_display(&self.metadata, &self.tags, &mut page.documents).await?;
    Ok(WorkspaceOverviewRead {
      workspace,
      page,
      document_count,
      register_page,
    })
  }

  pub(super) async fn authenticated_source(
    &self,
    user_id: Uuid,
    permission: &PermissionService,
    workspace_id: Uuid,
  ) -> AuthResult<(
    Workspace,
    TolerantOrganizerSnapshot,
    Vec<OverviewDocument>,
    BTreeMap<Option<String>, OverviewDocument>,
  )> {
    let access = permission.resolve_workspace_access(user_id, workspace_id).await?;
    if !access.can(WorkspaceAction::Read) {
      return Err(AuthError::ActionForbidden);
    }
    let (workspace, tolerant) = self.load(workspace_id).await?;
    let sources = document_sources(&tolerant.snapshot);
    let mut facts = Vec::new();
    for source_id in sources {
      if source_id != workspace_id && self.workspace.get_workspace(source_id).await?.is_none() {
        continue;
      }
      facts.extend(
        read_authorized_overview_facts(
          &self.documents,
          &self.metadata,
          &self.tags,
          Some((permission, user_id)),
          source_id,
        )
        .await?,
      );
    }

    let overviews = read_authorized_overviews(
      self.overview_store.as_ref(),
      &self.documents,
      Some((permission, user_id, access)),
      workspace_id,
    )
    .await?;

    hydrate_overview_identities(self.auth.store.as_ref(), &mut facts).await?;
    permission
      .assert(&WorkspaceResource { user_id, workspace_id }, WorkspaceAction::Read)
      .await?;
    Ok((workspace, tolerant, facts, overviews))
  }

  /// Git retains the caller's exact Organizer capture and its private read
  /// authority. Hydrate the complete authorized register, never Web pagination.
  pub async fn read_git_source(
    &self,
    user_id: Uuid,
    permission: &PermissionService,
    snapshot: &OrganizerSnapshot,
    emitted: &std::collections::HashSet<Uuid>,
    prepared: &[crate::git_sync::finalization::PreparedDocumentUpsert],
    deleted: &[Uuid],
  ) -> AuthResult<(WorkspaceOverviewSource, super::WorkspaceOverview)> {
    let workspace_id = snapshot.workspace_id;
    permission
      .assert(&WorkspaceResource { user_id, workspace_id }, WorkspaceAction::Read)
      .await?;
    let workspace = self
      .workspace
      .get_workspace(workspace_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace".into()))?;
    let mut facts = read_authorized_overview_facts(
      &self.documents,
      &self.metadata,
      &self.tags,
      Some((permission, user_id)),
      workspace_id,
    )
    .await?;
    facts.retain(|document| !deleted.contains(&document.doc_id));
    for document in prepared {
      if document.workspace_id != workspace_id || !emitted.contains(&document.doc_id) {
        return Err(AuthError::InvalidInput(
          "prepared overview document does not match its output owner".into(),
        ));
      }
      if let Some(fact) = facts.iter_mut().find(|fact| fact.doc_id == document.doc_id) {
        fact.title = document.title.clone();
        fact.updated_at = document.observed_at;
      } else if document.expected_create {
        facts.push(OverviewDocument {
          reference: document_reference(workspace_id, &document.doc_id.to_string())?,
          doc_id: document.doc_id,
          title: document.title.clone(),
          updated_at: document.observed_at,
          public_mode: None,
          is_page: true,
          can_edit: true,
          register: Some(OverviewRegisterFacts {
            metadata: self
              .metadata
              .initial_metadata_index(workspace_id, document.doc_id, document.actor_user_id)
              .await
              .map_err(|_| AuthError::Storage("prepared document metadata could not be resolved".into()))?,
            labels: Default::default(),
            created_at: document.observed_at,
            created_by_name: None,
            responsible_name: None,
            tag_ids: vec![],
            tags: vec![],
            can_publish: false,
          }),
        });
      } else {
        return Err(AuthError::InvalidInput(
          "prepared overview update is no longer admitted".into(),
        ));
      }
    }
    hydrate_overview_identities(self.auth.store.as_ref(), &mut facts).await?;
    hydrate_overview_register_display(&self.metadata, &self.tags, &mut facts).await?;
    let access = permission.resolve_workspace_access(user_id, workspace_id).await?;
    let overviews = read_authorized_overviews(
      self.overview_store.as_ref(),
      &self.documents,
      Some((permission, user_id, access)),
      workspace_id,
    )
    .await?;
    let definitions = self
      .metadata
      .field_definitions()
      .await
      .map_err(|_| AuthError::Storage("Git metadata definitions could not be loaded".into()))?;
    let mut overview = super::compose_git_workspace_overview(
      snapshot,
      &workspace.overview_settings,
      facts.clone(),
      &overviews,
      &definitions,
    )?;
    for page in std::iter::once(&mut overview.root).chain(overview.folders.iter_mut()) {
      page.documents.retain(|document| emitted.contains(&document.doc_id));
    }
    permission
      .assert(&WorkspaceResource { user_id, workspace_id }, WorkspaceAction::Read)
      .await?;
    Ok((
      WorkspaceOverviewSource {
        workspace,
        organizer: snapshot.clone(),
        documents: facts,
        overviews,
        organizer_inconsistencies: Vec::new(),
      },
      overview,
    ))
  }

  /// Trusted local DB operations retain native lifecycle and metadata admission,
  /// without inventing an authenticated person or granting interactive actions.
  #[instrument(skip_all, fields(workspace_id = %snapshot.workspace_id))]
  pub async fn read_trusted_git_source(
    &self,
    snapshot: &OrganizerSnapshot,
  ) -> AuthResult<(WorkspaceOverviewSource, super::WorkspaceOverview)> {
    let workspace = self
      .workspace
      .get_workspace(snapshot.workspace_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace".into()))?;
    let mut facts =
      read_authorized_overview_facts(&self.documents, &self.metadata, &self.tags, None, snapshot.workspace_id).await?;
    let overviews = read_authorized_overviews(
      self.overview_store.as_ref(),
      &self.documents,
      None,
      snapshot.workspace_id,
    )
    .await?;
    hydrate_overview_identities(self.auth.store.as_ref(), &mut facts).await?;
    hydrate_overview_register_display(&self.metadata, &self.tags, &mut facts).await?;
    let definitions = self
      .metadata
      .field_definitions()
      .await
      .map_err(|_| AuthError::Storage("Git metadata definitions could not be loaded".into()))?;
    let overview = super::compose_git_workspace_overview(
      snapshot,
      &workspace.overview_settings,
      facts.clone(),
      &overviews,
      &definitions,
    )?;
    Ok((
      WorkspaceOverviewSource {
        workspace,
        organizer: snapshot.clone(),
        documents: facts,
        overviews,
        organizer_inconsistencies: Vec::new(),
      },
      overview,
    ))
  }

  #[instrument(skip_all, fields(%workspace_id, folder_id = ?folder_id))]
  pub async fn read_public<R: PublicRepository>(
    &self,
    public: &PublicService<R>,
    workspace_id: Uuid,
    folder_id: Option<&str>,
    page_request: PageRequest,
  ) -> AuthResult<WorkspaceOverviewRead> {
    let source = self.read_public_source(public, workspace_id).await?;
    let overview = compose_workspace_overview_with_inconsistencies(
      &source.organizer,
      &source.workspace.overview_settings,
      source.documents,
      &source.overviews,
      true,
      &source.organizer_inconsistencies,
    )?;
    let mut page = overview.page(&source.organizer, folder_id)?.clone();
    if page.incomplete {
      tracing::warn!(
        %workspace_id,
        folder_id = ?folder_id,
        revision = %source.organizer.revision,
        inconsistency_count = source.organizer_inconsistencies.len(),
        "workspace_overview.served_incomplete_public_page"
      );
    }
    let document_count = page.documents.len() as i64;
    let register_page = register_page(page_request, document_count);
    page.documents = page
      .documents
      .into_iter()
      .skip(register_page.offset as usize)
      .take(register_page.limit as usize)
      .collect();
    Ok(WorkspaceOverviewRead {
      workspace: source.workspace,
      document_count,
      register_page,
      page,
    })
  }

  /// Reuse the anonymous route's access owner and one hierarchy capture for
  /// snapshot exports; callers must still guard each hydrated document body.
  #[instrument(skip_all, fields(%workspace_id))]
  pub async fn read_public_source<R: PublicRepository>(
    &self,
    public: &PublicService<R>,
    workspace_id: Uuid,
  ) -> AuthResult<WorkspaceOverviewSource> {
    if public
      .decide_workspace(workspace_id)
      .await
      .map_err(public_error)?
      .allowed()
      .is_none()
    {
      return Err(AuthError::NotFound("public workspace".into()));
    }
    let (mut workspace, tolerant) = self.load(workspace_id).await?;
    let definitions = self
      .metadata
      .field_definitions()
      .await
      .map_err(|_| AuthError::Storage("public metadata definitions could not be loaded".into()))?;
    super::public::admit_public_presentation(&mut workspace.overview_settings, &definitions)?;
    let mut facts = Vec::new();
    for source_id in document_sources(&tolerant.snapshot) {
      if public
        .decide_workspace(source_id)
        .await
        .map_err(public_error)?
        .allowed()
        .is_none()
      {
        continue;
      }
      let metadata = metadata_index(&self.metadata, source_id).await?;
      // This live public inventory rechecks lifecycle, sharing and publication
      // after cached metadata. Normal-browse template/journal filters do not
      // narrow the established anonymous root document index. This is the
      // existing bulk publication ACL; rendering an introduction body must
      // additionally use the ordinary public-document read guard.
      let documents = public
        .list_public_workspace_docs(source_id)
        .await
        .map_err(public_error)?;
      let keys = documents
        .iter()
        .filter(|document| is_overview_document_key(&document.route_key) && document.route_key != source_id.to_string())
        .map(|document| DocumentKey::parse(document.route_key.clone()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|_| AuthError::Storage("public document identity is invalid".into()))?;
      let mut assignments = self
        .tags
        .assignments_for_readable_index(source_id, &keys)
        .await
        .map_err(|_| AuthError::Storage("public document labels could not be loaded".into()))?
        .into_iter()
        .map(|entry| (entry.external_id, entry.tag_ids))
        .collect::<BTreeMap<_, _>>();
      for document in documents {
        if !is_overview_document_key(&document.route_key) || document.route_key == source_id.to_string() {
          continue;
        }
        let Some(tag_ids) = assignments.remove(&document.route_key) else {
          continue;
        };
        facts.push(OverviewDocument {
          reference: document_reference(source_id, &document.route_key)?,
          doc_id: document.doc_id,
          title: document.title,
          updated_at: document.updated_at,
          public_mode: Some(document.public_mode),
          is_page: metadata.get(&document.doc_id).is_some_and(ordinary_page),
          can_edit: false,
          register: Some(OverviewRegisterFacts {
            metadata: metadata
              .get(&document.doc_id)
              .cloned()
              .ok_or_else(|| AuthError::Storage("public document metadata is unavailable".into()))?,
            labels: Default::default(),
            created_at: document.created_at,
            created_by_name: None,
            responsible_name: None,
            tag_ids,
            tags: Vec::new(),
            can_publish: false,
          }),
        });
      }
    }
    let public_overviews = public
      .list_public_workspace_overviews(workspace_id)
      .await
      .map_err(public_error)?;
    let mut overviews = BTreeMap::new();
    for overview in public_overviews {
      overviews.insert(
        overview.folder_id,
        OverviewDocument {
          reference: document_reference(workspace_id, &overview.route_key)?,
          doc_id: overview.doc_id,
          title: overview.title,
          updated_at: overview.updated_at,
          public_mode: Some(overview.public_mode),
          is_page: true,
          can_edit: false,
          register: None,
        },
      );
    }
    if public
      .decide_workspace(workspace_id)
      .await
      .map_err(public_error)?
      .allowed()
      .is_none()
    {
      return Err(AuthError::NotFound("public workspace".into()));
    }
    hydrate_overview_register_display(&self.metadata, &self.tags, &mut facts).await?;
    Ok(WorkspaceOverviewSource {
      workspace,
      organizer: tolerant.snapshot,
      documents: facts,
      overviews,
      organizer_inconsistencies: tolerant.inconsistencies,
    })
  }

  async fn load(&self, workspace_id: Uuid) -> AuthResult<(Workspace, TolerantOrganizerSnapshot)> {
    let workspace = self
      .workspace
      .get_workspace(workspace_id)
      .await?
      .ok_or_else(|| AuthError::NotFound("workspace".into()))?;
    let tolerant = OrganizerService::new(self.documents.clone())
      .snapshot_tolerant(workspace_id)
      .await
      .map_err(|error| {
        tracing::error!(
          %workspace_id,
          error_kind = error.diagnostic_kind(),
          entry_ids = ?error.affected_entry_ids(),
          diagnostic = %error.diagnostic_summary(workspace_id),
          "workspace_overview.organizer_load_failed"
        );
        AuthError::Storage(format!(
          "workspace Organizer could not be loaded: {}",
          error.diagnostic_summary(workspace_id)
        ))
      })?;
    Ok((workspace, tolerant))
  }
}

/// Reuse the authenticated register admission over one source workspace. Callers
/// own workspace read admission and the Organizer capture; no bodies are read.
/// Both browse and Git modes use `DocumentInventoryScope::OrdinaryContent`
/// (`doc_kind = 'content'`), excluding templates, guides, overview intros, and
/// database rows from the document table; overview introductions are loaded
/// separately via `read_authorized_overviews`.
async fn read_authorized_overview_facts(
  documents_service: &DocService,
  metadata_service: &DocumentMetadataPolicyService,
  tags: &WorkspaceTagService,
  authority: Option<(&PermissionService, Uuid)>,
  source_id: Uuid,
) -> AuthResult<Vec<OverviewDocument>> {
  let mut facts = Vec::new();
  let metadata = metadata_index(metadata_service, source_id).await?;
  // Existing browse and Git inventory excludes unmaterialized pages and
  // non-content doc kinds (`list_workspace_docs` uses `OrdinaryContent`).
  let documents = documents_service.list_workspace_docs(source_id, i64::MAX, 0).await?;
  let ids = documents.iter().map(|document| document.id).collect::<Vec<_>>();
  let roles = match authority {
    Some((permission, user_id)) => Some(permission.effective_doc_roles(user_id, source_id, &ids).await?),
    None => None,
  };
  let readable = documents
    .into_iter()
    .filter_map(|document| {
      let row = metadata.get(&document.id)?;
      let role = match &roles {
        Some(roles) => Some(*roles.get(&document.id)?),
        None => None,
      };
      if document.workspace_id != Some(source_id)
        || document.blocked
        || document.deleted_at.is_some()
        || document.is_workspace_root
        || !is_overview_document_key(&document.external_id)
        || row.is_template
        || role.is_some_and(|role| !role.can(DocAction::Read))
      {
        return None;
      }
      Some((document, row, role))
    })
    .collect::<Vec<_>>();
  let keys = readable
    .iter()
    .map(|(document, _, _)| DocumentKey::parse(document.external_id.clone()))
    .collect::<Result<Vec<_>, _>>()
    .map_err(|_| AuthError::Storage("document index contains an invalid identity".into()))?;
  // Tag writes have an independent lifecycle. Join current assignments after
  // the bulk ACL; a missing assignment row means the document disappeared.
  let mut assignments = tags
    .assignments_for_readable_index(source_id, &keys)
    .await
    .map_err(|_| AuthError::Storage("document label index could not be loaded".into()))?
    .into_iter()
    .map(|entry| (entry.external_id, entry.tag_ids))
    .collect::<BTreeMap<_, _>>();
  for (document, metadata, role) in readable {
    let Some(tag_ids) = assignments.remove(&document.external_id) else {
      continue;
    };
    let mut metadata = metadata.clone();
    metadata.external_id = document.external_id.clone();
    metadata.created_by = metadata.created_by.or(document.created_by);
    let is_page = ordinary_page(&metadata);
    facts.push(OverviewDocument {
      reference: document_reference(source_id, &document.external_id)?,
      doc_id: document.id,
      title: document.title,
      updated_at: document.updated_at,
      public_mode: document.public_mode,
      is_page,
      can_edit: role.is_some_and(|role| role.can(DocAction::Update)),
      register: Some(OverviewRegisterFacts {
        metadata,
        created_at: document.created_at,
        created_by_name: None,
        responsible_name: None,
        labels: Default::default(),
        tag_ids,
        tags: Vec::new(),
        can_publish: role.is_some_and(|role| role.can(DocAction::Publish)),
      }),
    });
  }

  Ok(facts)
}

/// Identity display grants no access and is never hydrated by anonymous reads.
pub async fn hydrate_overview_identities(
  auth: &dyn crate::auth::AuthStore,
  facts: &mut [OverviewDocument],
) -> AuthResult<()> {
  let rows = facts
    .iter()
    .filter_map(|doc| doc.register.as_ref().map(|row| row.metadata.clone()))
    .collect::<Vec<_>>();
  let profiles = crate::document_metadata_policy::index_identity_labels(auth, &rows).await?;
  for document in facts {
    if let Some(register) = &mut document.register {
      register.created_by_name = register.metadata.created_by.and_then(|id| profiles.get(&id)).cloned();
      register.responsible_name = register
        .metadata
        .responsible_user_id
        .and_then(|id| profiles.get(&id))
        .cloned();
    }
  }
  Ok(())
}

/// Display joins consume only facts admitted by the current read owner.
pub async fn hydrate_overview_register_display(
  metadata: &DocumentMetadataPolicyService,
  tag_service: &WorkspaceTagService,
  documents: &mut [OverviewDocument],
) -> AuthResult<()> {
  let rows = documents
    .iter()
    .filter_map(|document| document.register.as_ref().map(|row| row.metadata.clone()))
    .collect::<Vec<_>>();
  let mut labels = metadata
    .metadata_index_labels(&rows)
    .await
    .map_err(|_| AuthError::Storage("document metadata labels could not be resolved".into()))?;
  for document in documents.iter_mut() {
    if let Some(register) = &mut document.register {
      register.labels = labels.remove(&document.doc_id).unwrap_or_default();
    }
  }
  // Resolve the caller-admitted row set, grouped by qualified source workspace.
  // Reuse native Tag records, including archived historical assignments.
  let mut tag_ids_by_source = BTreeMap::<Uuid, BTreeSet<Uuid>>::new();
  for document in documents.iter() {
    if let Some(register) = &document.register {
      tag_ids_by_source
        .entry(document.reference.workspace_id())
        .or_default()
        .extend(register.tag_ids.iter().copied());
    }
  }
  let mut tags = BTreeMap::new();
  for (source_id, ids) in tag_ids_by_source {
    if ids.is_empty() {
      continue;
    }
    let records = tag_service
      .resolve_tags_for_index(source_id, &ids.into_iter().collect::<Vec<_>>())
      .await
      .map_err(|_| AuthError::Storage("document labels could not be resolved".into()))?;
    tags.extend(records.into_iter().map(|tag| (tag.id, tag)));
  }
  for document in documents.iter_mut() {
    if let Some(register) = &mut document.register {
      register.tags = register.tag_ids.iter().filter_map(|id| tags.get(id).cloned()).collect();
    }
  }
  Ok(())
}

async fn metadata_index(
  metadata: &DocumentMetadataPolicyService,
  workspace_id: Uuid,
) -> AuthResult<BTreeMap<Uuid, DocumentMetadataIndexRow>> {
  Ok(
    metadata
      .list_metadata_index(workspace_id)
      .await
      .map_err(|_| AuthError::Storage("document metadata index could not be loaded".into()))?
      .into_iter()
      .map(|row| (row.doc_id, row))
      .collect(),
  )
}

fn public_error(_: crate::public::PublicError) -> AuthError {
  AuthError::Storage("public workspace projection could not be loaded".into())
}

fn document_reference(workspace_id: Uuid, key: &str) -> AuthResult<WorkspaceContentResourceRef> {
  WorkspaceContentResourceRef::new(workspace_id, WorkspaceContentResourceKind::Document, key)
    .map_err(|_| AuthError::Storage("document index contains an invalid identity".into()))
}

fn document_sources(snapshot: &OrganizerSnapshot) -> BTreeSet<Uuid> {
  let mut sources = BTreeSet::from([snapshot.workspace_id]);
  visit_document_rows(&snapshot.roots, &mut |node| {
    sources.insert(node.row.effective_target_workspace_id(snapshot.workspace_id));
  });
  sources
}

fn visit_document_rows(nodes: &[OrganizerSnapshotNode], visit: &mut impl FnMut(&OrganizerSnapshotNode)) {
  for node in nodes {
    if node.row.link_type() == Ok(OrganizerLinkType::Doc) {
      visit(node);
    }
    visit_document_rows(&node.children, visit);
  }
}

/// Load live `doc_kind = 'overview'` bindings for one workspace through the
/// dedicated overview channel, honoring document read ACLs and scope-aligned
/// edit permissions (`SettingsUpdate` for root, `OrganizeUpdate` for folders).
async fn read_authorized_overviews(
  overview_store: &dyn WorkspaceOverviewStore,
  documents_service: &DocService,
  authority: Option<(&PermissionService, Uuid, crate::permission::WorkspaceAccess)>,
  workspace_id: Uuid,
) -> AuthResult<BTreeMap<Option<String>, OverviewDocument>> {
  let bindings = overview_store.list_live_overviews(workspace_id).await?;
  if bindings.is_empty() {
    return Ok(BTreeMap::new());
  }
  let doc_ids = bindings.iter().map(|binding| binding.doc_id).collect::<Vec<_>>();
  let roles = match authority {
    Some((permission, user_id, access)) => Some((
      access,
      permission
        .effective_doc_roles_with_access(user_id, access, &doc_ids)
        .await?,
    )),
    None => None,
  };
  let mut overviews = BTreeMap::new();
  for binding in bindings {
    let Some(doc) = documents_service.get_metadata(binding.doc_id).await?.filter(|doc| {
      doc.workspace_id == Some(workspace_id)
        && doc.doc_kind == myoxus_domain::entities::DocKind::Overview
        && !doc.blocked
        && doc.deleted_at.is_none()
    }) else {
      continue;
    };
    let can_edit = match &roles {
      Some((access, doc_roles)) => {
        let Some(role) = doc_roles.get(&doc.id) else {
          continue;
        };
        if !role.can(DocAction::Read) {
          continue;
        }
        let scope_can_write = if binding.folder_id.is_some() {
          access.can(WorkspaceAction::OrganizeUpdate)
        } else {
          access.can(WorkspaceAction::SettingsUpdate)
        };
        scope_can_write && role.can(DocAction::Update)
      }
      None => false,
    };
    overviews.insert(
      binding.folder_id,
      OverviewDocument {
        reference: document_reference(workspace_id, &doc.external_id)?,
        doc_id: doc.id,
        title: doc.title,
        updated_at: doc.updated_at,
        public_mode: doc.public_mode,
        is_page: true,
        can_edit,
        register: None,
      },
    );
  }
  Ok(overviews)
}

/// Narrow one already-authorized inventory; every consumer shares these rules.
/// Both routed overviews and embeddings project the same captured inventory.
/// Overrides are operation-local; rendering never writes workspace settings.
#[allow(clippy::too_many_arguments)]
pub(super) fn select_overview_page(
  snapshot: &OrganizerSnapshot,
  settings: &myoxus_domain::workspace_overview::WorkspaceOverviewSettings,
  facts: Vec<OverviewDocument>,
  overviews: &BTreeMap<Option<String>, OverviewDocument>,
  folder_id: Option<&str>,
  presentation: Option<myoxus_domain::workspace_overview::OverviewRegisterPresentation>,
  public: bool,
  inconsistencies: &[OrganizerInconsistency],
) -> AuthResult<OverviewPage> {
  let mut settings = settings.clone();
  if let Some(presentation) = presentation {
    presentation
      .validate()
      .map_err(|_| AuthError::InvalidInput("invalid register presentation".into()))?;
    if let Some(folder) = folder_id {
      settings
        .folders
        .entry(folder.to_string())
        .or_default()
        .register_presentation = Some(presentation);
    } else {
      settings.register_presentation = Some(presentation);
    }
  }
  let overview =
    compose_workspace_overview_with_inconsistencies(snapshot, &settings, facts, overviews, public, inconsistencies)?;
  Ok(overview.page(snapshot, folder_id)?.clone())
}
