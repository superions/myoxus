// SPDX-License-Identifier: AGPL-3.0-or-later
//! Scoped overview lineage inside the existing content-operation publication.

use std::collections::BTreeMap;

use myoxus_domain::workspace_content_operation::{
  WorkspaceContentErrorCode, WorkspaceContentIdMapping, WorkspaceContentOperationKind, WorkspaceContentResourceKind,
  WorkspaceContentResourceRef,
};
use myoxus_domain::workspace_overview::{
  FolderOverviewSettings, OverviewRegisterPresentation, WorkspaceOverviewSettings,
};
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};

/// Marks overview-aware accepted hashes in the existing preview revision. Old
/// queued plans remain distinguishable without a second acceptance ledger.
pub const OVERVIEW_PREVIEW_PREFIX: &str = "overview:";

/// Legacy V1 folder overview settings wire shape persisted in Move/Extract
/// revision manifests prior to overview document separation.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyFolderOverviewSettingsV1 {
  pub introduction: Option<WorkspaceContentResourceRef>,
  pub register_presentation: Option<OverviewRegisterPresentation>,
}

/// Legacy V1 workspace overview settings wire shape persisted in Move/Extract
/// revision manifests (`workspace_content_move_revision_manifests`).
///
/// Field order and names deliberately match the pre-cutover
/// `WorkspaceOverviewSettings` struct so re-serializing a historical V1 receipt
/// produces the byte-identical JSON value and SHA-256 `manifest_hash`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct LegacyWorkspaceOverviewSettingsV1 {
  pub introduction: Option<WorkspaceContentResourceRef>,
  pub folder_ids: Option<Vec<String>>,
  pub register_presentation: Option<OverviewRegisterPresentation>,
  pub folders: BTreeMap<String, LegacyFolderOverviewSettingsV1>,
}

/// V2 folder overview settings wire shape without legacy `introduction` keys.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct FolderOverviewSettingsV2 {
  pub register_presentation: Option<OverviewRegisterPresentation>,
}

/// V2 workspace overview settings wire shape without legacy `introduction` keys
/// (overview documents are stored in `workspace_overview_documents`).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, rename_all = "camelCase", deny_unknown_fields)]
pub struct WorkspaceOverviewSettingsV2 {
  pub folder_ids: Option<Vec<String>>,
  pub register_presentation: Option<OverviewRegisterPresentation>,
  pub folders: BTreeMap<String, FolderOverviewSettingsV2>,
}

/// Versioned V1/V2 wire representation of workspace overview settings embedded
/// inside SHA-256-verified `workspace_content_move_revision_manifests`.
///
/// `V2` is attempted first with `deny_unknown_fields`: any JSON containing a
/// legacy `"introduction"` key on the root or any folder entry is rejected by
/// `V2` and falls through to `V1`, preserving byte-identical round-trip
/// serialization and SHA-256 `manifest_hash` verification for deployed Undo
/// receipts.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum PersistedMoveOverviewSettings {
  V2(WorkspaceOverviewSettingsV2),
  V1(LegacyWorkspaceOverviewSettingsV1),
}

impl Default for PersistedMoveOverviewSettings {
  fn default() -> Self {
    Self::V2(WorkspaceOverviewSettingsV2::default())
  }
}

impl PersistedMoveOverviewSettings {
  pub fn from_v2(settings: &WorkspaceOverviewSettings) -> Self {
    Self::V2(WorkspaceOverviewSettingsV2 {
      folder_ids: settings.folder_ids.clone(),
      register_presentation: settings.register_presentation.clone(),
      folders: settings
        .folders
        .iter()
        .filter_map(|(id, folder)| {
          folder.register_presentation.as_ref().map(|presentation| {
            (
              id.clone(),
              FolderOverviewSettingsV2 {
                register_presentation: Some(presentation.clone()),
              },
            )
          })
        })
        .collect(),
    })
  }

  /// Convert current workspace settings to persisted manifest format (V2).
  pub fn from_workspace_settings(settings: &WorkspaceOverviewSettings) -> Self {
    Self::from_v2(settings)
  }

  pub fn to_workspace_settings(&self) -> WorkspaceOverviewSettings {
    match self {
      Self::V1(v1) => WorkspaceOverviewSettings {
        folder_ids: v1.folder_ids.clone(),
        register_presentation: v1.register_presentation.clone(),
        folders: v1
          .folders
          .iter()
          .filter_map(|(id, folder)| {
            folder.register_presentation.as_ref().map(|presentation| {
              (
                id.clone(),
                FolderOverviewSettings {
                  register_presentation: Some(presentation.clone()),
                },
              )
            })
          })
          .collect(),
      },
      Self::V2(v2) => WorkspaceOverviewSettings {
        folder_ids: v2.folder_ids.clone(),
        register_presentation: v2.register_presentation.clone(),
        folders: v2
          .folders
          .iter()
          .map(|(id, folder)| {
            (
              id.clone(),
              FolderOverviewSettings {
                register_presentation: folder.register_presentation.clone(),
              },
            )
          })
          .collect(),
      },
    }
  }

  /// Semantic equivalence across V1/V2 representations, ignoring legacy
  /// `introduction` fields once migrated to `workspace_overview_documents`.
  pub fn semantically_matches_v2(&self, other: &Self) -> bool {
    Self::from_v2(&self.to_workspace_settings()) == Self::from_v2(&other.to_workspace_settings())
  }

  /// Whether this persisted receipt carries a non-null legacy `introduction`
  /// binding on the workspace root or any folder entry.
  pub fn has_legacy_introduction(&self) -> bool {
    match self {
      Self::V2(_) => false,
      Self::V1(v1) => v1.introduction.is_some() || v1.folders.values().any(|folder| folder.introduction.is_some()),
    }
  }
}

impl From<WorkspaceOverviewSettings> for PersistedMoveOverviewSettings {
  fn from(settings: WorkspaceOverviewSettings) -> Self {
    Self::from_workspace_settings(&settings)
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContentOverviewState {
  pub workspace_id: Uuid,
  pub revision: i64,
  pub settings: PersistedMoveOverviewSettings,
}

impl WorkspaceContentOverviewState {
  pub fn from_workspace(workspace_id: Uuid, revision: i64, settings: WorkspaceOverviewSettings) -> Self {
    Self {
      workspace_id,
      revision,
      settings: PersistedMoveOverviewSettings::from_workspace_settings(&settings),
    }
  }

  pub fn overview_settings(&self) -> WorkspaceOverviewSettings {
    self.settings.to_workspace_settings()
  }
}

/// Operation-local input; Move retains the same before-state in its existing
/// immutable manifest so Undo can restore only changes owned by that receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct WorkspaceContentOverviewSnapshot {
  pub source: WorkspaceContentOverviewState,
  /// Extract preflight has no target yet. Publication always supplies its row.
  pub target: Option<WorkspaceContentOverviewState>,
  pub extracted_folder_id: Option<String>,
}

pub fn has_folder_mappings(mappings: &[WorkspaceContentIdMapping]) -> bool {
  mappings
    .iter()
    .any(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
}

fn stale() -> AuthError {
  AuthError::InvalidInput(WorkspaceContentErrorCode::PreflightStale.as_str().into())
}

fn has_folder_settings(settings: &WorkspaceOverviewSettings, id: &str) -> bool {
  settings
    .folders
    .get(id)
    .is_some_and(|folder| *folder != FolderOverviewSettings::default())
}

fn set_folder(settings: &mut WorkspaceOverviewSettings, id: &str, value: Option<FolderOverviewSettings>) {
  match value.filter(|value| *value != FolderOverviewSettings::default()) {
    Some(value) => {
      settings.folders.insert(id.into(), value);
    }
    None => {
      settings.folders.remove(id);
    }
  }
}

fn restore_owned<T: Clone + PartialEq>(result: &mut T, current: &T, before: &T, after: &T) -> AuthResult<()> {
  if before != after {
    if current != after {
      return Err(stale());
    }
    *result = before.clone();
  }
  Ok(())
}

impl WorkspaceContentOverviewSnapshot {
  /// Carry native counters inside the existing opaque accepted revision. Copy
  /// has no separate before-state receipt, so publication can fence a queue delay
  /// without introducing another persisted settings snapshot.
  pub fn accepted_revision(&self, hash: &str) -> String {
    let target = self
      .target
      .as_ref()
      .map(|state| state.revision.to_string())
      .unwrap_or_else(|| "-".into());
    format!("{OVERVIEW_PREVIEW_PREFIX}{}:{target}:{hash}", self.source.revision)
  }

  pub fn accepts_publication_revision(
    &self,
    kind: WorkspaceContentOperationKind,
    mappings: &[WorkspaceContentIdMapping],
    revision: Option<&str>,
  ) -> bool {
    let Some(revision) = revision.and_then(|revision| revision.strip_prefix(OVERVIEW_PREVIEW_PREFIX)) else {
      return self.affected_settings_empty(kind, mappings);
    };
    let parts = revision.split(':').collect::<Vec<_>>();
    if parts.len() != 3 || parts[2].len() != 64 || !parts[2].bytes().all(|byte| byte.is_ascii_hexdigit()) {
      return false;
    }
    let source_matches = parts[0].parse::<i64>().ok() == Some(self.source.revision);
    let target_matches = match self.target.as_ref() {
      Some(target) if kind == WorkspaceContentOperationKind::ExtractFolder => parts[1] == "-" && target.revision == 0,
      Some(target) => parts[1].parse::<i64>().ok() == Some(target.revision),
      None => false,
    };
    source_matches && target_matches
  }

  /// The bounded legacy path checks only transferred scopes and Extract's
  /// effective default. Unrelated root/folder configuration does not block it.
  pub fn affected_settings_empty(
    &self,
    kind: WorkspaceContentOperationKind,
    mappings: &[WorkspaceContentIdMapping],
  ) -> bool {
    let source_settings = self.source.overview_settings();
    let target_settings = self
      .target
      .as_ref()
      .map(WorkspaceContentOverviewState::overview_settings);
    !mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
      .any(|mapping| {
        has_folder_settings(&source_settings, mapping.source.resource_id())
          || target_settings
            .as_ref()
            .is_some_and(|target| has_folder_settings(target, mapping.target.resource_id()))
      })
      && !(kind == WorkspaceContentOperationKind::ExtractFolder && source_settings.register_presentation.is_some())
  }

  /// Preserve existing root settings for Copy/Move. Only Extract's selected
  /// folder becomes the new root, with its effective presentation made explicit.
  pub fn project(
    &self,
    kind: WorkspaceContentOperationKind,
    mappings: &[WorkspaceContentIdMapping],
  ) -> AuthResult<(WorkspaceOverviewSettings, WorkspaceOverviewSettings)> {
    let target = self.target.as_ref().ok_or_else(stale)?;
    if !matches!(
      kind,
      WorkspaceContentOperationKind::Copy
        | WorkspaceContentOperationKind::Move
        | WorkspaceContentOperationKind::ExtractFolder
    ) || (kind == WorkspaceContentOperationKind::ExtractFolder) != self.extracted_folder_id.is_some()
    {
      return Err(stale());
    }
    if kind == WorkspaceContentOperationKind::ExtractFolder
      && !mappings.iter().any(|mapping| {
        mapping.source.kind() == WorkspaceContentResourceKind::Folder
          && Some(mapping.source.resource_id()) == self.extracted_folder_id.as_deref()
      })
    {
      return Err(stale());
    }
    let orig_source_settings = self.source.overview_settings();
    let orig_target_settings = target.overview_settings();
    let mut source_settings = orig_source_settings.clone();
    let mut target_settings = orig_target_settings.clone();
    for mapping in mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
    {
      if mapping.source.workspace_id() != self.source.workspace_id
        || mapping.target.workspace_id() != target.workspace_id
      {
        return Err(stale());
      }
      let source_id = mapping.source.resource_id();
      let target_id = mapping.target.resource_id();
      let original = orig_source_settings.folders.get(source_id).cloned();
      if kind == WorkspaceContentOperationKind::ExtractFolder && self.extracted_folder_id.as_deref() == Some(source_id)
      {
        let original = original.unwrap_or_default();
        target_settings.register_presentation = original
          .register_presentation
          .or_else(|| orig_source_settings.register_presentation.clone());
        target_settings.folder_ids = None;
        target_settings.folders.remove(target_id);
      } else {
        let mapped = original.map(|original| FolderOverviewSettings {
          register_presentation: original.register_presentation,
        });
        // A stale setting on a reused destination identity is still user data.
        // Never silently replace it when materializing a new folder there.
        if has_folder_settings(&orig_target_settings, target_id)
          && orig_target_settings.folders.get(target_id) != mapped.as_ref()
        {
          return Err(stale());
        }
        set_folder(&mut target_settings, target_id, mapped);
      }
      if kind != WorkspaceContentOperationKind::Copy {
        source_settings.folders.remove(source_id);
      }
    }
    Ok((source_settings, target_settings))
  }

  /// The origin's exact before/after scopes own restoration, not whole workspace
  /// snapshots or old counters. Edited owned scopes conflict; other scopes survive.
  pub fn restore(
    &self,
    kind: WorkspaceContentOperationKind,
    mappings: &[WorkspaceContentIdMapping],
    counter_mappings: &[WorkspaceContentIdMapping],
    current_source: &WorkspaceContentOverviewState,
    current_target: &WorkspaceContentOverviewState,
  ) -> AuthResult<(WorkspaceOverviewSettings, WorkspaceOverviewSettings)> {
    let target = self.target.as_ref().ok_or_else(stale)?;
    if current_source.workspace_id != self.source.workspace_id || current_target.workspace_id != target.workspace_id {
      return Err(stale());
    }
    if !matches!(
      kind,
      WorkspaceContentOperationKind::Move | WorkspaceContentOperationKind::ExtractFolder
    ) {
      return Err(stale());
    }
    let (after_source, after_target) = self.project(kind, mappings)?;
    // Current settings of newly added descendant identities follow the native
    // counter-Move too; only original receipt-owned changes are restored below.
    let counter = Self {
      source: current_target.clone(),
      target: Some(current_source.clone()),
      extracted_folder_id: None,
    };
    let (mut target_settings, mut source_settings) =
      counter.project(WorkspaceContentOperationKind::Move, counter_mappings)?;
    let before_source = self.source.overview_settings();
    let before_target = target.overview_settings();
    let cur_source = current_source.overview_settings();
    let cur_target = current_target.overview_settings();
    for mapping in mappings
      .iter()
      .filter(|mapping| mapping.source.kind() == WorkspaceContentResourceKind::Folder)
    {
      for (settings, current, before, after, id) in [
        (
          &mut source_settings,
          &cur_source,
          &before_source,
          &after_source,
          mapping.source.resource_id(),
        ),
        (
          &mut target_settings,
          &cur_target,
          &before_target,
          &after_target,
          mapping.target.resource_id(),
        ),
      ] {
        let mut value = settings.folders.get(id).cloned();
        restore_owned(
          &mut value,
          &current.folders.get(id).cloned(),
          &before.folders.get(id).cloned(),
          &after.folders.get(id).cloned(),
        )?;
        set_folder(settings, id, value);
      }
    }
    for (settings, current, before, after) in [
      (&mut source_settings, &cur_source, &before_source, &after_source),
      (&mut target_settings, &cur_target, &before_target, &after_target),
    ] {
      restore_owned(
        &mut settings.register_presentation,
        &current.register_presentation,
        &before.register_presentation,
        &after.register_presentation,
      )?;
      restore_owned(
        &mut settings.folder_ids,
        &current.folder_ids,
        &before.folder_ids,
        &after.folder_ids,
      )?;
    }
    Ok((source_settings, target_settings))
  }
}

#[cfg(test)]
mod tests {
  use super::*;
  use sha2::{Digest, Sha256};

  #[test]
  fn persisted_move_overview_settings_preserves_byte_identical_v1_and_v2_hashes() {
    let ws = Uuid::new_v4();
    let doc_ref = WorkspaceContentResourceRef::new(ws, WorkspaceContentResourceKind::Document, "doc-ext-1").unwrap();
    let legacy_v1 = LegacyWorkspaceOverviewSettingsV1 {
      introduction: Some(doc_ref.clone()),
      folder_ids: Some(vec!["folder-1".into()]),
      register_presentation: None,
      folders: BTreeMap::from([(
        "folder-1".into(),
        LegacyFolderOverviewSettingsV1 {
          introduction: Some(doc_ref),
          register_presentation: None,
        },
      )]),
    };
    let legacy_json = serde_json::to_value(&legacy_v1).unwrap();
    let expected_v1_hash = hex::encode(Sha256::digest(serde_json::to_vec(&legacy_json).unwrap()));

    // Legacy V1 with null introduction must also stay V1 and hash identically.
    let legacy_null_json = serde_json::to_value(LegacyWorkspaceOverviewSettingsV1::default()).unwrap();
    let expected_null_hash = hex::encode(Sha256::digest(serde_json::to_vec(&legacy_null_json).unwrap()));

    let decoded_v1: PersistedMoveOverviewSettings = serde_json::from_value(legacy_json).unwrap();
    assert!(matches!(decoded_v1, PersistedMoveOverviewSettings::V1(_)));
    let reencoded_v1 = serde_json::to_value(&decoded_v1).unwrap();
    assert_eq!(
      hex::encode(Sha256::digest(serde_json::to_vec(&reencoded_v1).unwrap())),
      expected_v1_hash
    );

    let decoded_null: PersistedMoveOverviewSettings = serde_json::from_value(legacy_null_json).unwrap();
    assert!(matches!(decoded_null, PersistedMoveOverviewSettings::V1(_)));
    let reencoded_null = serde_json::to_value(&decoded_null).unwrap();
    assert_eq!(
      hex::encode(Sha256::digest(serde_json::to_vec(&reencoded_null).unwrap())),
      expected_null_hash
    );

    // V2 omits `introduction` everywhere and round-trips as V2.
    let v2 = PersistedMoveOverviewSettings::from_v2(&decoded_v1.to_workspace_settings());
    assert!(matches!(v2, PersistedMoveOverviewSettings::V2(_)));
    let v2_json = serde_json::to_value(&v2).unwrap();
    assert!(v2_json.get("introduction").is_none());
    let decoded_v2: PersistedMoveOverviewSettings = serde_json::from_value(v2_json.clone()).unwrap();
    assert_eq!(decoded_v2, v2);
    assert_eq!(serde_json::to_value(&decoded_v2).unwrap(), v2_json);
    assert!(decoded_v1.semantically_matches_v2(&decoded_v2));
  }
}
