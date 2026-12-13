// SPDX-License-Identifier: AGPL-3.0-or-later
//! Operation-local overview projection. Organizer remains the only hierarchy;
//! callers supply document facts admitted by their existing access owner.

pub mod document_index;
pub mod lifecycle;
pub mod markdown;
mod public;
mod read;
mod register;
pub use lifecycle::{
  FolderDeleteCascadeResult, OverviewDeleteResult, OverviewMutationResult, OverviewPurgeReport,
  OverviewReconcileReport, OverviewReconcilerService, WorkspaceOverviewLifecycleService, WorkspaceOverviewStore,
};
pub use public::{public_register_columns, public_register_values};
pub use read::{
  WorkspaceOverviewRead, WorkspaceOverviewService, WorkspaceOverviewSource, hydrate_overview_identities,
  hydrate_overview_register_display,
};
pub use register::OverviewRegisterFacts;
use register::sort_documents;

use std::collections::{BTreeMap, BTreeSet};

use chrono::{DateTime, Utc};
use myoxus_domain::entities::DocumentMetadataIndexRow;
use myoxus_domain::workspace_content_operation::{WorkspaceContentResourceKind, WorkspaceContentResourceRef};
use myoxus_domain::workspace_overview::{OverviewRegisterPresentation, WorkspaceOverviewSettings};
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};
use crate::organizer::{
  OrganizerInconsistency, OrganizerInconsistencyKind, OrganizerLinkType, OrganizerSnapshot, OrganizerSnapshotNode,
  resolve_organizer_folder_id,
};

/// Organizer/user preference payloads share document storage with Pages. Reuse
/// the established content-key boundary before projecting them as page facts.
pub(crate) fn is_overview_document_key(key: &str) -> bool {
  !key.starts_with("db$") && !key.starts_with("userdata$")
}

pub(crate) fn ordinary_page(row: &DocumentMetadataIndexRow) -> bool {
  !row.is_template
    && row.primary_mode.as_deref().is_none_or(|mode| mode == "page")
    && is_overview_document_key(&row.external_id)
}

/// A live, authorized identity; no document body or copied membership is stored.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewDocument {
  pub reference: WorkspaceContentResourceRef,
  pub doc_id: Uuid,
  pub title: String,
  pub updated_at: DateTime<Utc>,
  pub public_mode: Option<String>,
  pub is_page: bool,
  pub can_edit: bool,
  /// Absent when this access context has not admitted register metadata.
  pub register: Option<OverviewRegisterFacts>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct OverviewFolder {
  pub id: String,
  pub name: String,
}

#[derive(Debug, Clone)]
pub struct OverviewPage {
  pub folder: Option<OverviewFolder>,
  /// Real ancestors including this folder; the workspace itself is separate.
  pub breadcrumbs: Vec<OverviewFolder>,
  pub children: Vec<OverviewFolder>,
  pub introduction: Option<OverviewDocument>,
  /// Internal configuration feedback only; public projections always use false.
  pub introduction_unavailable: bool,
  pub documents: Vec<OverviewDocument>,
  pub register_presentation: Option<OverviewRegisterPresentation>,
  /// True when localized Organizer inconsistencies affected this overview scope.
  pub incomplete: bool,
}

#[derive(Debug, Clone)]
pub struct WorkspaceOverview {
  pub workspace_id: Uuid,
  pub root: OverviewPage,
  pub folders: Vec<OverviewPage>,
}

impl WorkspaceOverview {
  /// Resolve Extract's retained root through the canonical Organizer resolver,
  /// then require membership in the admitted projection for public selectors.
  pub fn page(&self, snapshot: &OrganizerSnapshot, folder_id: Option<&str>) -> AuthResult<&OverviewPage> {
    if snapshot.workspace_id != self.workspace_id {
      return Err(AuthError::InvalidInput("overview workspace mismatch".into()));
    }
    let Some(id) = folder_id else {
      return Ok(&self.root);
    };
    let resolved =
      resolve_organizer_folder_id(snapshot, id).ok_or_else(|| AuthError::NotFound("overview folder".into()))?;
    if resolved.path.is_empty() {
      return Ok(&self.root);
    }
    self
      .folders
      .iter()
      .find(|page| {
        page
          .folder
          .as_ref()
          .is_some_and(|folder| folder.id == resolved.folder_id)
      })
      .ok_or_else(|| AuthError::NotFound("overview folder".into()))
  }
}

/// Compose once from an existing operation snapshot and authorized inventory.
/// Public prunes empty/private branches; authenticated and Git callers retain
/// real empty folders. Root selection affects navigation, never the root index.
/// Public settings/facts must first be admitted by `read_public_source`, including
/// metadata export visibility; the composer never invents a permission policy.
///
/// Overview introductions (`doc_kind = 'overview'`) arrive exclusively through
/// the dedicated `overviews` channel keyed by `None` (workspace root) or
/// `Some(folder_id)`, never through the ordinary `documents` register inventory.
pub fn compose_workspace_overview(
  snapshot: &OrganizerSnapshot,
  settings: &WorkspaceOverviewSettings,
  documents: Vec<OverviewDocument>,
  overviews: &BTreeMap<Option<String>, OverviewDocument>,
  public: bool,
) -> AuthResult<WorkspaceOverview> {
  compose_workspace_overview_with_inconsistencies(snapshot, settings, documents, overviews, public, &[])
}

/// Compose an overview from a tolerant Organizer snapshot while marking only
/// affected scopes (workspace root, affected folders, or subtrees) incomplete.
pub fn compose_workspace_overview_with_inconsistencies(
  snapshot: &OrganizerSnapshot,
  settings: &WorkspaceOverviewSettings,
  documents: Vec<OverviewDocument>,
  overviews: &BTreeMap<Option<String>, OverviewDocument>,
  public: bool,
  inconsistencies: &[OrganizerInconsistency],
) -> AuthResult<WorkspaceOverview> {
  let mut facts = BTreeMap::new();
  for document in documents {
    if document.reference.kind() != WorkspaceContentResourceKind::Document
      || facts.insert(document.reference.clone(), document).is_some()
    {
      return Err(AuthError::InvalidInput("invalid or duplicate overview document".into()));
    }
  }
  let mut composer = Composer {
    workspace_id: snapshot.workspace_id,
    settings,
    facts: &facts,
    overviews,
    selected: settings
      .folder_ids
      .as_ref()
      .map(|ids| ids.iter().map(String::as_str).collect()),
    public,
    inconsistencies,
    pages: Vec::new(),
  };
  let children = composer.folders(&snapshot.roots, &[], composer.selected.is_none());
  let (introduction, introduction_unavailable) = composer.introduction(None);
  let mut documents = facts
    .values()
    .filter(|document| document.reference.workspace_id() == snapshot.workspace_id)
    .cloned()
    .collect::<Vec<_>>();
  register::select_documents(&mut documents, settings.register_presentation.as_ref());
  sort_overview_documents(
    &mut documents,
    settings.register_presentation.as_ref(),
    &snapshot.roots,
    snapshot.workspace_id,
  );
  Ok(WorkspaceOverview {
    workspace_id: snapshot.workspace_id,
    root: OverviewPage {
      folder: None,
      breadcrumbs: Vec::new(),
      children: children
        .into_iter()
        .filter_map(|(folder, admitted)| admitted.then_some(folder))
        .collect(),
      introduction,
      introduction_unavailable,
      documents,
      register_presentation: settings.register_presentation.clone(),
      incomplete: !inconsistencies.is_empty(),
    },
    folders: composer.pages,
  })
}

/// Compose the caller's already authorized Git export inventory. Publication
/// is not Git authorization: retain private admitted documents and real empty
/// folders. The caller supplies the same snapshot used by `project_organizer`;
/// subsequent path/render adapters must not reload or broaden that inventory.
pub fn compose_git_workspace_overview(
  snapshot: &OrganizerSnapshot,
  settings: &WorkspaceOverviewSettings,
  authorized_documents: Vec<OverviewDocument>,
  overviews: &BTreeMap<Option<String>, OverviewDocument>,
  definitions: &[myoxus_domain::entities::DocumentMetadataFieldDefinition],
) -> AuthResult<WorkspaceOverview> {
  let mut admitted_settings = settings.clone();
  public::admit_export_presentation(&mut admitted_settings, definitions, true)?;
  compose_workspace_overview(snapshot, &admitted_settings, authorized_documents, overviews, false)
}

struct Composer<'a> {
  workspace_id: Uuid,
  settings: &'a WorkspaceOverviewSettings,
  facts: &'a BTreeMap<WorkspaceContentResourceRef, OverviewDocument>,
  overviews: &'a BTreeMap<Option<String>, OverviewDocument>,
  selected: Option<BTreeSet<&'a str>>,
  public: bool,
  inconsistencies: &'a [OrganizerInconsistency],
  pages: Vec<OverviewPage>,
}

impl Composer<'_> {
  fn introduction(&self, folder_id: Option<&str>) -> (Option<OverviewDocument>, bool) {
    let key = folder_id.map(str::to_owned);
    let introduction = self
      .overviews
      .get(&key)
      .filter(|document| document.reference.workspace_id() == self.workspace_id && document.is_page)
      .cloned();
    (introduction, false)
  }

  /// Walk the already validated, ordered snapshot. Structural workspace roots
  /// contribute their children directly, matching the canonical folder resolver.
  fn folders(
    &mut self,
    nodes: &[OrganizerSnapshotNode],
    ancestors: &[OverviewFolder],
    inside_selection: bool,
  ) -> Vec<(OverviewFolder, bool)> {
    let mut result = Vec::new();
    for node in nodes {
      if node.row.is_workspace_root() {
        result.extend(self.folders(&node.children, ancestors, inside_selection));
        continue;
      }
      if !node.row.is_folder() {
        continue;
      }
      let folder = OverviewFolder {
        id: node.row.id.clone(),
        name: node.row.data.clone(),
      };
      let inside = inside_selection
        || self
          .selected
          .as_ref()
          .is_some_and(|ids| ids.contains(folder.id.as_str()));
      let mut breadcrumbs = ancestors.to_vec();
      breadcrumbs.push(folder.clone());
      let children = self.folders(&node.children, &breadcrumbs, inside);
      let child_admitted = children.iter().any(|(_, admitted)| *admitted);
      let presentation = self
        .settings
        .folders
        .get(&folder.id)
        .and_then(|config| config.register_presentation.as_ref())
        .or(self.settings.register_presentation.as_ref());
      let subtree = presentation.is_some_and(|value| value.selection.subtree);
      let mut documents = collect_register_documents(&node.children, self.facts, self.workspace_id, subtree);
      register::select_documents(&mut documents, presentation);
      sort_overview_documents(&mut documents, presentation, &node.children, self.workspace_id);
      let config = self.settings.folders.get(&folder.id);
      let (introduction, introduction_unavailable) = self.introduction(Some(folder.id.as_str()));
      // A connector ancestor is public only while an admitted child is visible.
      // Its own unselected contents cannot reveal an otherwise private branch.
      let admitted = if self.public {
        child_admitted || (inside && (!documents.is_empty() || introduction.is_some()))
      } else {
        inside || child_admitted
      };
      if !self.public || admitted {
        let descendant_folders = if subtree && !self.inconsistencies.is_empty() {
          collect_descendant_folder_ids(&node.children)
        } else {
          BTreeSet::new()
        };
        let incomplete =
          folder_affected_by_inconsistencies(&folder.id, &descendant_folders, subtree, self.inconsistencies);
        self.pages.push(OverviewPage {
          folder: Some(folder.clone()),
          breadcrumbs,
          children: children
            .into_iter()
            .filter_map(|(folder, admitted)| (!self.public || admitted).then_some(folder))
            .collect(),
          introduction,
          introduction_unavailable,
          documents,
          register_presentation: config
            .and_then(|config| config.register_presentation.as_ref())
            .or(self.settings.register_presentation.as_ref())
            .cloned(),
          incomplete,
        });
        result.push((folder, admitted));
      }
    }
    result
  }
}

fn collect_descendant_folder_ids(nodes: &[OrganizerSnapshotNode]) -> BTreeSet<String> {
  let mut ids = BTreeSet::new();
  let mut pending = nodes.iter().collect::<Vec<_>>();
  while let Some(node) = pending.pop() {
    if node.row.is_folder() && !node.row.is_workspace_root() {
      ids.insert(node.row.id.clone());
    }
    pending.extend(node.children.iter());
  }
  ids
}

fn folder_affected_by_inconsistencies(
  folder_id: &str,
  descendant_folder_ids: &BTreeSet<String>,
  subtree: bool,
  inconsistencies: &[OrganizerInconsistency],
) -> bool {
  inconsistencies.iter().any(|issue| {
    if issue.kind == OrganizerInconsistencyKind::MalformedRow && issue.parent_ids.is_empty() {
      return true;
    }
    let matches_folder =
      |candidate: &str| candidate == folder_id || (subtree && descendant_folder_ids.contains(candidate));
    issue
      .parent_ids
      .iter()
      .flatten()
      .any(|parent_id| matches_folder(parent_id))
      || issue.entry_ids.iter().any(|entry_id| matches_folder(entry_id))
  })
}

fn collect_register_documents(
  nodes: &[OrganizerSnapshotNode],
  facts: &BTreeMap<WorkspaceContentResourceRef, OverviewDocument>,
  workspace_id: Uuid,
  subtree: bool,
) -> Vec<OverviewDocument> {
  let mut documents = Vec::new();
  let mut seen = BTreeSet::new();
  let mut pending = nodes.iter().rev().collect::<Vec<_>>();
  while let Some(node) = pending.pop() {
    if node.row.link_type() == Ok(OrganizerLinkType::Doc) {
      if let Ok(Some(reference)) = node.row.resource_reference(workspace_id) {
        if seen.insert(reference.clone()) {
          if let Some(document) = facts.get(&reference) {
            documents.push(document.clone());
          }
        }
      }
    }
    if subtree || node.row.is_workspace_root() {
      pending.extend(node.children.iter().rev());
    }
  }
  documents
}
fn sort_overview_documents(
  documents: &mut [OverviewDocument],
  presentation: Option<&myoxus_domain::workspace_overview::OverviewRegisterPresentation>,
  nodes: &[OrganizerSnapshotNode],
  workspace_id: Uuid,
) {
  if presentation.is_some_and(|value| value.order_by.key == "organizer") {
    let mut ranks = BTreeMap::new();
    let mut pending = nodes.iter().rev().collect::<Vec<_>>();
    while let Some(node) = pending.pop() {
      if node.row.link_type() == Ok(OrganizerLinkType::Doc) {
        if let Ok(Some(reference)) = node.row.resource_reference(workspace_id) {
          let rank = ranks.len();
          ranks.entry(reference).or_insert(rank);
        }
      }
      pending.extend(node.children.iter().rev());
    }
    documents.sort_by_key(|document| {
      (
        ranks.get(&document.reference).copied().unwrap_or(usize::MAX),
        document.reference.clone(),
      )
    });
  } else {
    sort_documents(documents, presentation);
  }
}
