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
    blob::BlobKey,
    blob_service::{AttachmentBlobError, BlobService},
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
  Blank,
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
      ImportSource::Blank => ("blank", Vec::new(), None),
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
    if BlobService::is_disallowed_attachment_blob_key(key) {
      return Err(AuthError::InvalidInput("invalid blob key".into()).into());
    }
    self.permission.assert(scope, WorkspaceAction::BlobsRead).await?;
    let response = blobs
      .read_attachment_blob_bounded(scope.workspace_id, key, MAX_XLSX_BYTES as u64)
      .await
      .map_err(|error| match error {
        AttachmentBlobError::DisallowedKey => {
          WorkbookImportError::Access(AuthError::InvalidInput("invalid blob key".into()))
        }
        AttachmentBlobError::NotFound => WorkbookImportError::Access(AuthError::NotFound("attachment".into())),
        AttachmentBlobError::Empty => WorkbookImportError::Package(WorkbookError::InvalidPackage),
        AttachmentBlobError::TooLarge => WorkbookImportError::Package(WorkbookError::LimitExceeded),
        AttachmentBlobError::Storage(err) => WorkbookImportError::Access(err),
      })?;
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
      let prepared = match request.source {
        ImportSource::Blank => {
          super::run_worker(&super::WORKERS, std::time::Duration::from_secs(12), || {
            super::adapter::prepare(super::blank_workbook()?.into())
          })
          .await?
        }
        ImportSource::Attachment(key) => {
          let (data, mime) = self.attachment(scope, blobs, &key).await?;
          prepare_xlsx(data, &request.filename, mime.as_deref()).await?
        }
        ImportSource::Upload { data, mime } => prepare_xlsx(data, &request.filename, mime.as_deref()).await?,
      };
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
