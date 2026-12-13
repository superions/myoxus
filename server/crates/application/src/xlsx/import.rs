// SPDX-License-Identifier: AGPL-3.0-or-later

use bytes::Bytes;
use myoxus_domain::permission::{DocAction, WorkspaceAction};
use sha2::{Digest, Sha256};
use uuid::Uuid;

use crate::{
  auth::{AuthError, AuthResult},
  doc::PageLifecycleResult,
  permission::{AccessController, DocResource, WorkspaceResource},
  ports::{
    blob::{BlobKey, BlobStatus},
    blob_service::BlobService,
  },
};

use super::{MAX_XLSX_BYTES, WorkbookError, WorkbookPreview, WorkbookSeed, WorkbookService, prepare_xlsx};

#[derive(Debug, thiserror::Error)]
pub enum WorkbookImportError {
  #[error(transparent)]
  Access(#[from] AuthError),
  #[error(transparent)]
  Package(#[from] WorkbookError),
}

pub enum ImportSource {
  Upload { data: Bytes, mime: Option<String> },
  Attachment(BlobKey),
}

pub struct WorkbookImport {
  pub operation_id: Uuid,
  pub filename: String,
  pub folder_id: Option<String>,
  pub source: ImportSource,
}

#[derive(Clone)]
pub struct ImportReceipt {
  pub operation_id: Uuid,
  pub request_sha256: [u8; 32],
}

impl WorkbookImport {
  /// Digest the transport request, independent of multipart ordering and boundaries.
  /// A replay of an attachment request never re-imports a replacement object.
  fn receipt(&self) -> AuthResult<ImportReceipt> {
    if self.operation_id.is_nil()
      || self.filename.len() > 1024
      || self.filename.contains(['/', '\\'])
      || self.filename.chars().any(char::is_control)
      || self
        .folder_id
        .as_ref()
        .is_some_and(|s| s.trim().is_empty() || s.len() > 256)
    {
      return Err(AuthError::InvalidInput("MIX_WORKBOOK_INVALID_REQUEST".into()));
    }
    let (kind, source, mime) = match &self.source {
      ImportSource::Upload { data, mime } => ("upload", Sha256::digest(data).to_vec(), mime.as_deref()),
      ImportSource::Attachment(key) => ("attachment", key.as_str().as_bytes().to_vec(), None),
    };
    let input = serde_json::to_vec(&(kind, source, mime, &self.filename, &self.folder_id))
      .map_err(|_| AuthError::InvalidInput("MIX_WORKBOOK_INVALID_REQUEST".into()))?;
    Ok(ImportReceipt {
      operation_id: self.operation_id,
      request_sha256: Sha256::digest(input).into(),
    })
  }
}

impl WorkbookService<'_> {
  async fn check_import(&self, destination: &WorkspaceResource, attachment: bool, folder: bool) -> AuthResult<()> {
    self.permission.assert(destination, WorkspaceAction::CreateDoc).await?;
    if attachment {
      self.permission.assert(destination, WorkspaceAction::BlobsRead).await?;
    }
    if folder {
      self
        .permission
        .assert(destination, WorkspaceAction::OrganizeUpdate)
        .await?;
    }
    Ok(())
  }

  async fn attachment(
    &self,
    scope: &WorkspaceResource,
    blobs: &BlobService,
    key: &BlobKey,
  ) -> Result<(Bytes, Option<String>), WorkbookImportError> {
    if key.as_str().starts_with("pdf-export/") {
      return Err(AuthError::InvalidInput("invalid blob key".into()).into());
    }
    self.permission.assert(scope, WorkspaceAction::BlobsRead).await?;
    let meta = blobs
      .get_blob_metadata(scope.workspace_id, key.as_str())
      .await?
      .filter(|m| m.workspace_id == scope.workspace_id && m.status == BlobStatus::Completed && m.deleted_at.is_none())
      .ok_or_else(|| AuthError::NotFound("attachment".into()))?;
    if meta.size > MAX_XLSX_BYTES as u64 {
      return Err(WorkbookError::LimitExceeded.into());
    }
    let response = blobs
      .get_blob_bounded(scope.workspace_id, key.as_str(), MAX_XLSX_BYTES as u64)
      .await?;
    Ok((response.data, response.content_type))
  }

  #[tracing::instrument(skip_all)]
  pub async fn preview_attachment(
    &self,
    scope: &WorkspaceResource,
    blobs: &BlobService,
    key: &BlobKey,
    filename: &str,
  ) -> Result<WorkbookPreview, WorkbookImportError> {
    let (data, mime) = self.attachment(scope, blobs, key).await?;
    let prepared = prepare_xlsx(data, filename, mime.as_deref()).await?;
    self.permission.assert(scope, WorkspaceAction::BlobsRead).await?;
    Ok(prepared.preview)
  }

  /// The fast path handles a lost response even if the attachment has gone.
  /// The lifecycle transaction closes the race between lookup and creation.
  #[tracing::instrument(skip_all)]
  pub async fn import(
    &self,
    scope: &WorkspaceResource,
    blobs: &BlobService,
    request: WorkbookImport,
  ) -> Result<PageLifecycleResult, WorkbookImportError> {
    let attachment = matches!(request.source, ImportSource::Attachment(_));
    let folder = request.folder_id.is_some();
    self.check_import(scope, attachment, folder).await?;
    let receipt = request.receipt()?;
    let (workspace, actor) = (scope.workspace_id, scope.user_id);
    let result = if let Some(doc) = self
      .documents
      .store()
      .workbook_import_receipt(workspace, actor, &receipt)
      .await?
    {
      PageLifecycleResult::Replay(doc)
    } else {
      let (data, mime) = match request.source {
        ImportSource::Attachment(key) => self.attachment(scope, blobs, &key).await?,
        ImportSource::Upload { data, mime } => (data, mime),
      };
      let prepared = prepare_xlsx(data, &request.filename, mime.as_deref()).await?;
      let title = request.filename.rsplit_once('.').ok_or(WorkbookError::WrongFormat)?.0;
      let mut seed = WorkbookSeed::new(prepared, request.folder_id);
      seed.receipt = Some(receipt);
      self.check_import(scope, attachment, folder).await?;
      self
        .documents
        .page_lifecycle
        .commit_workbook(workspace, Uuid::new_v4(), actor, title, seed)
        .await?
    };
    let doc = match &result {
      PageLifecycleResult::Committed(c) => &c.document,
      PageLifecycleResult::Replay(d) => d,
    };
    self.check_import(scope, attachment, folder).await?;
    self
      .permission
      .assert(
        &DocResource {
          doc_id: doc.id,
          workspace_id: workspace,
          user_id: actor,
        },
        DocAction::Read,
      )
      .await?;
    Ok(result)
  }
}
