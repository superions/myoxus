// SPDX-License-Identifier: AGPL-3.0-or-later

use myoxus_domain::workspace_overview::{OverviewSettingsError, OverviewSettingsScope, WorkspaceOverviewSettingsPatch};
use uuid::Uuid;

use crate::auth::{AuthError, AuthResult};
use crate::organizer::{OrganizerService, resolve_organizer_folder_id};

use super::WorkspaceSettingsService;

impl From<OverviewSettingsError> for AuthError {
  fn from(error: OverviewSettingsError) -> Self {
    match error {
      OverviewSettingsError::RevisionConflict { current_revision } => {
        Self::WorkspaceOverviewRevisionConflict { current_revision }
      }
      OverviewSettingsError::InvalidInput(message) => Self::InvalidInput(message.into()),
    }
  }
}

impl WorkspaceSettingsService {
  /// Validate new bindings only. Existing inaccessible/deleted bindings remain
  /// removable without making a different scope's update depend on them.
  pub(super) async fn validate_overview_patch(
    &self,
    user_id: Uuid,
    workspace_id: Uuid,
    patch: &mut WorkspaceOverviewSettingsPatch,
  ) -> AuthResult<()> {
    if matches!(patch.scope, OverviewSettingsScope::Folder(_)) || matches!(patch.folder_ids, Some(Some(_))) {
      let tolerant = OrganizerService::new(self.documents.clone())
        .snapshot_tolerant(workspace_id)
        .await
        .map_err(|error| {
          tracing::error!(
            %workspace_id,
            error_kind = error.diagnostic_kind(),
            entry_ids = ?error.affected_entry_ids(),
            diagnostic = %error.diagnostic_summary(workspace_id),
            "workspace_overview.settings_organizer_load_failed"
          );
          AuthError::Storage(format!(
            "workspace Organizer could not be loaded: {}",
            error.diagnostic_summary(workspace_id)
          ))
        })?;
      if !tolerant.inconsistencies.is_empty() {
        tracing::warn!(
          %workspace_id,
          %user_id,
          revision = %tolerant.snapshot.revision,
          inconsistency_count = tolerant.inconsistencies.len(),
          "workspace_overview.settings_validated_with_organizer_inconsistencies"
        );
      }
      let snapshot = &tolerant.snapshot;
      if let OverviewSettingsScope::Folder(id) = &patch.scope {
        match resolve_organizer_folder_id(snapshot, id) {
          Some(folder) if folder.path.is_empty() => patch.scope = OverviewSettingsScope::Workspace,
          Some(_) => {}
          None if patch.clears_folder_scope() => {}
          None => return Err(AuthError::InvalidInput("overview folder does not exist".into())),
        }
      }
      if let Some(Some(ids)) = &patch.folder_ids {
        for id in ids {
          if !resolve_organizer_folder_id(snapshot, id).is_some_and(|folder| !folder.path.is_empty()) {
            return Err(AuthError::InvalidInput(
              "selected overview folder does not exist".into(),
            ));
          }
        }
      }
    }
    // Extract's structural root is the workspace scope, including root-only
    // folder selection. Validate the canonical scope rather than its old alias.
    patch.validate(workspace_id).map_err(AuthError::from)?;
    Ok(())
  }
}
