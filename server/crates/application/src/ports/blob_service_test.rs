// SPDX-License-Identifier: AGPL-3.0-or-later

use super::*;
use crate::api_key::encode_base62;
use crate::ports::blob::{BlobStatus, BlobStore};
use crate::ports::{
  BlobReadResponse, BlobStoragePort, BlobWriteRequest, MultipartCompleteRequest, MultipartCreateRequest,
  MultipartCreateResponse, MultipartPartUrlRequest, MultipartPartUrlResponse, PortError, PortResult,
};
use async_trait::async_trait;
use bytes::Bytes;
use std::sync::{
  Arc,
  atomic::{AtomicUsize, Ordering},
};

#[derive(Default)]
struct DummyBlobStore {
  hard_delete_calls: AtomicUsize,
  listed_blobs: Vec<BlobMetadata>,
}

#[derive(Default)]
struct DummyBlobStorage {
  delete_calls: AtomicUsize,
  fail_delete: bool,
  bounded_payload: Option<Bytes>,
}

#[async_trait]
impl BlobStore for DummyBlobStore {
  async fn create_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _size: u64,
    _mime: &str,
    _checksum: Option<&str>,
  ) -> AuthResult<BlobMetadata> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn register_completed_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _size: u64,
    _mime: &str,
  ) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn get_blob_metadata(&self, workspace_id: Uuid, key: &BlobKey) -> AuthResult<Option<BlobMetadata>> {
    Ok(
      self
        .listed_blobs
        .iter()
        .find(|blob| blob.workspace_id == workspace_id && blob.key == key.as_str())
        .cloned(),
    )
  }
  async fn update_blob_status(&self, _workspace_id: Uuid, _key: &BlobKey, _status: BlobStatus) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn set_upload_id(&self, _workspace_id: Uuid, _key: &BlobKey, _upload_id: &str) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn delete_blob_metadata(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn upsert_multipart_part(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _upload_id: &str,
    _part_number: i32,
    _etag: &str,
  ) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn list_multipart_parts(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _upload_id: &str,
  ) -> AuthResult<Vec<crate::ports::blob::MultipartUploadedPart>> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn clear_multipart_parts(&self, _workspace_id: Uuid, _key: &BlobKey, _upload_id: &str) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn bind_comment_attachment(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _key: &BlobKey,
    _mime: &str,
    _size: u64,
    _created_by: Uuid,
  ) -> AuthResult<()> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn attach_comment_attachment_to_comment(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _comment_id: Uuid,
    _key: &BlobKey,
    _user_id: Uuid,
  ) -> AuthResult<bool> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn get_comment_attachment_download(
    &self,
    _workspace_id: Uuid,
    _doc_id: Uuid,
    _key: &BlobKey,
  ) -> AuthResult<Option<crate::ports::blob::CommentAttachmentDownload>> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn soft_delete_blob_metadata(
    &self,
    _workspace_id: Uuid,
    _key: &BlobKey,
    _when: chrono::DateTime<chrono::Utc>,
  ) -> AuthResult<bool> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn hard_delete_blob_metadata(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<bool> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn list_retention_gc_candidates(
    &self,
    _deleted_before: chrono::DateTime<chrono::Utc>,
    _limit: i64,
  ) -> AuthResult<Vec<crate::ports::blob::BlobGcCandidate>> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn list_workspace_blobs(
    &self,
    workspace_id: Uuid,
    limit: i64,
    offset: i64,
    include_deleted: bool,
  ) -> AuthResult<Vec<BlobMetadata>> {
    Ok(
      self
        .listed_blobs
        .iter()
        .filter(|blob| blob.workspace_id == workspace_id)
        .filter(|blob| include_deleted || blob.deleted_at.is_none())
        .skip(offset.max(0) as usize)
        .take(limit.clamp(1, 200) as usize)
        .cloned()
        .collect(),
    )
  }
  async fn list_workspace_blob_keys_for_deletion(&self, workspace_id: Uuid) -> AuthResult<Vec<String>> {
    Ok(
      self
        .listed_blobs
        .iter()
        .filter(|blob| blob.workspace_id == workspace_id)
        .map(|blob| blob.key.clone())
        .collect(),
    )
  }
  async fn sum_workspace_blob_size(&self, _workspace_id: Uuid, _include_deleted: bool) -> AuthResult<u64> {
    Err(AuthError::Storage("unused".into()))
  }
  async fn hard_delete_blob(&self, _workspace_id: Uuid, _key: &BlobKey) -> AuthResult<bool> {
    self.hard_delete_calls.fetch_add(1, Ordering::SeqCst);
    Ok(true)
  }
  async fn release_deleted_blobs_in_workspace(
    &self,
    _workspace_id: Uuid,
    _deleted_before: chrono::DateTime<chrono::Utc>,
    _limit: i64,
  ) -> AuthResult<Vec<BlobGcCandidate>> {
    Err(AuthError::Storage("unused".into()))
  }
}

#[async_trait]
impl BlobStoragePort for DummyBlobStorage {
  async fn write_blob(&self, _req: BlobWriteRequest) -> PortResult<()> {
    Ok(())
  }
  async fn read_blob(&self, _key: &str) -> PortResult<BlobReadResponse> {
    Ok(BlobReadResponse {
      key: "dummy".into(),
      content_type: None,
      data: Bytes::new(),
      last_modified: None,
      content_length: 0,
    })
  }
  async fn read_blob_bounded(&self, key: &str, max_bytes: u64) -> PortResult<BlobReadResponse> {
    let Some(data) = self.bounded_payload.clone() else {
      return Err(PortError::NotFound(key.to_string()));
    };
    if data.len() as u64 > max_bytes {
      return Err(PortError::InvalidInput(
        "blob exceeds the configured input limit".into(),
      ));
    }
    Ok(BlobReadResponse {
      key: key.to_string(),
      content_type: None,
      content_length: data.len() as u64,
      data,
      last_modified: None,
    })
  }
  async fn delete_blob(&self, _key: &str) -> PortResult<()> {
    self.delete_calls.fetch_add(1, Ordering::SeqCst);
    if self.fail_delete {
      Err(PortError::Transport("injected delete failure".into()))
    } else {
      Ok(())
    }
  }
  async fn put_avatar(&self, key: &str, _data: Bytes, _content_type: &str) -> PortResult<String> {
    Ok(key.to_string())
  }
  async fn get_avatar(&self, key: &str) -> PortResult<BlobReadResponse> {
    self.read_blob(key).await
  }
  async fn delete_avatar(&self, _key: &str) -> PortResult<()> {
    Ok(())
  }
  async fn create_multipart_upload(&self, _req: MultipartCreateRequest) -> PortResult<MultipartCreateResponse> {
    Err(PortError::InvalidInput(
      "NullBlobStorage does not support multipart uploads".to_string(),
    ))
  }
  async fn create_multipart_part_url(&self, _req: MultipartPartUrlRequest) -> PortResult<MultipartPartUrlResponse> {
    Err(PortError::InvalidInput(
      "NullBlobStorage does not support multipart uploads".to_string(),
    ))
  }
  async fn complete_multipart_upload(&self, _req: MultipartCompleteRequest) -> PortResult<()> {
    Err(PortError::InvalidInput(
      "NullBlobStorage does not support multipart uploads".to_string(),
    ))
  }
  async fn abort_multipart_upload(&self, _upload_id: Uuid) -> PortResult<()> {
    Err(PortError::InvalidInput(
      "NullBlobStorage does not support multipart uploads".to_string(),
    ))
  }
}

fn service() -> BlobService {
  BlobService::new(
    Arc::new(DummyBlobStore::default()),
    Arc::new(DummyBlobStorage::default()),
    "unit-test-sign-key".to_string(),
  )
}

fn service_with(store: Arc<DummyBlobStore>, storage: Arc<DummyBlobStorage>) -> BlobService {
  BlobService::new(store, storage, "unit-test-sign-key".to_string())
}

fn query_param<'a>(url: &'a str, key: &str) -> Option<&'a str> {
  let (_, query) = url.split_once('?')?;
  query.split('&').find_map(|pair| {
    let mut it = pair.splitn(2, '=');
    let k = it.next()?;
    let v = it.next().unwrap_or_default();
    if k == key { Some(v) } else { None }
  })
}

#[tokio::test]
async fn hard_delete_retains_metadata_when_storage_delete_fails() {
  let store = Arc::new(DummyBlobStore::default());
  let storage = Arc::new(DummyBlobStorage {
    fail_delete: true,
    ..Default::default()
  });
  let service = service_with(Arc::clone(&store), Arc::clone(&storage));

  let err = service
    .hard_delete_blob(Uuid::new_v4(), "folder/blob.bin")
    .await
    .expect_err("storage failure must prevent metadata purge");

  assert!(matches!(
    err,
    AuthError::Storage(message) if message == "blob content deletion failed; metadata retained"
  ));
  assert_eq!(storage.delete_calls.load(Ordering::SeqCst), 1);
  assert_eq!(store.hard_delete_calls.load(Ordering::SeqCst), 0);
}

#[tokio::test]
async fn hard_delete_purges_metadata_only_after_storage_delete_succeeds() {
  let store = Arc::new(DummyBlobStore::default());
  let storage = Arc::new(DummyBlobStorage::default());
  let service = service_with(Arc::clone(&store), Arc::clone(&storage));

  let deleted = service
    .hard_delete_blob(Uuid::new_v4(), "folder/blob.bin")
    .await
    .expect("successful content deletion must allow metadata purge");

  assert!(deleted);
  assert_eq!(storage.delete_calls.load(Ordering::SeqCst), 1);
  assert_eq!(store.hard_delete_calls.load(Ordering::SeqCst), 1);
}

#[tokio::test]
async fn deletion_inventory_is_not_limited_to_an_inventory_page() {
  let workspace_id = Uuid::new_v4();
  let now = chrono::Utc::now();
  let listed_blobs = (0..450)
    .map(|index| BlobMetadata {
      blob_id: Uuid::new_v4(),
      workspace_id,
      key: format!("objects/{index}.bin"),
      size: 1,
      mime: "application/octet-stream".to_string(),
      checksum: None,
      status: BlobStatus::Completed,
      upload_id: None,
      created_at: now,
      updated_at: now,
      deleted_at: None,
    })
    .collect();
  let service = service_with(
    Arc::new(DummyBlobStore {
      listed_blobs,
      ..Default::default()
    }),
    Arc::new(DummyBlobStorage::default()),
  );

  let keys = service
    .list_all_workspace_blob_keys(workspace_id)
    .await
    .expect("workspace deletion inventory");

  assert_eq!(keys.len(), 450);
  assert_eq!(keys.first().map(String::as_str), Some("objects/0.bin"));
  assert_eq!(keys.last().map(String::as_str), Some("objects/449.bin"));
}

#[test]
fn signed_upload_url_is_verifiable_and_expires() {
  let service = service();
  let workspace_id = Uuid::new_v4();
  let path = "/api/storage/upload";
  let key = "folder/object.bin";
  let signed = service
    .create_signed_upload_url(path, workspace_id, key, 60)
    .expect("signed upload url");

  let expires: i64 = query_param(&signed, "expires").unwrap().parse().unwrap();
  let token = urlencoding::decode(query_param(&signed, "token").unwrap())
    .unwrap()
    .into_owned();

  assert!(service.verify_signed_upload_url(path, workspace_id, key, expires, &token));
  assert!(!service.verify_signed_upload_url(path, workspace_id, key, expires - 120, &token));
}

#[test]
fn signed_download_url_rejects_upload_token_reuse() {
  let service = service();
  let workspace_id = Uuid::new_v4();
  let path = "/api/workspaces/w1/blobs/file";
  let key = "folder/file.txt";

  let upload_url = service
    .create_signed_upload_url(path, workspace_id, key, 300)
    .expect("signed upload");
  let download_url = service
    .create_signed_download_url(path, workspace_id, key, 300)
    .expect("signed download");

  let expires: i64 = query_param(&download_url, "expires").unwrap().parse().unwrap();
  let download_token = urlencoding::decode(query_param(&download_url, "token").unwrap())
    .unwrap()
    .into_owned();
  let upload_token = urlencoding::decode(query_param(&upload_url, "token").unwrap())
    .unwrap()
    .into_owned();

  assert!(service.verify_signed_download_url(path, workspace_id, key, expires, &download_token));
  assert!(!service.verify_signed_download_url(path, workspace_id, key, expires, &upload_token));
}

#[test]
fn workspace_import_part_signature_binds_every_staging_dimension() {
  let service = service();
  let actor_id = Uuid::new_v4();
  let import_id = Uuid::new_v4();
  let path = "/api/workspace-import/upload-part";
  let content_hash = "a".repeat(64);
  let signed = service
    .create_signed_workspace_import_part_upload_url(path, actor_id, import_id, 2, 4096, &content_hash, 300)
    .expect("signed workspace import part");
  let expires_at = query_param(&signed, "expires").unwrap().parse().unwrap();
  let token = urlencoding::decode(query_param(&signed, "token").unwrap())
    .unwrap()
    .into_owned();
  let verify = |actor_id, import_id, part_number, size_bytes, content_hash: &str| {
    service.verify_signed_workspace_import_part_upload_url(WorkspaceImportPartUploadSignature {
      path,
      actor_id,
      import_id,
      part_number,
      size_bytes,
      content_hash,
      expires_at,
      token: &token,
    })
  };

  assert!(verify(actor_id, import_id, 2, 4096, &content_hash));
  assert!(!verify(Uuid::new_v4(), import_id, 2, 4096, &content_hash));
  assert!(!verify(actor_id, Uuid::new_v4(), 2, 4096, &content_hash));
  assert!(!verify(actor_id, import_id, 3, 4096, &content_hash));
  assert!(!verify(actor_id, import_id, 2, 4097, &content_hash));
  assert!(!verify(actor_id, import_id, 2, 4096, &"b".repeat(64)));
}

/// APP-RV-02c: Wrong tokens are rejected uniformly — no early prefix matching.
#[test]
fn wrong_token_rejected_uniformly() {
  let service = service();
  let path = "/api/upload";
  let fields = &["ws1", "file.bin"];
  let token = service.sign_upload(path, fields, chrono::Utc::now().timestamp() + 300);

  // Completely wrong token
  assert!(!service.verify_token(path, fields, "999999-AAAAAAA"));
  // Same expiry but different signature
  let parts: Vec<&str> = token.split('-').collect();
  let wrong = format!("{}-WRONG{}", parts[0], &parts[1][5..]);
  assert!(!service.verify_token(path, fields, &wrong));
  // Prefix match (first chars identical, rest different)
  let prefix_wrong = format!("{}X", &token[..token.len() - 1]);
  assert!(!service.verify_token(path, fields, &prefix_wrong));
  // Correct token still works
  assert!(service.verify_token(path, fields, &token));
}

/// APP-RV-01b: Base62 encoding produces consistent length for 32-byte inputs.
#[test]
fn base62_consistent_length() {
  let a = [0u8; 32];
  let b = [0xFF; 32];
  let c = [0x80; 32];
  let ea = encode_base62(&a);
  let eb = encode_base62(&b);
  let ec = encode_base62(&c);
  // All should be exactly 43 characters (ceil(256 * ln2 / ln62))
  assert_eq!(ea.len(), 43, "zero input: {ea}");
  assert_eq!(eb.len(), 43, "max input: {eb}");
  assert_eq!(ec.len(), 43, "mid input: {ec}");
}

/// APP-RV-01c: Different 32-byte inputs produce different Base62 outputs.
#[test]
fn base62_no_trivial_collisions() {
  use std::collections::HashSet;
  let mut seen = HashSet::new();
  for i in 0u8..=255 {
    let mut input = [0u8; 32];
    input[0] = i;
    let encoded = encode_base62(&input);
    assert!(seen.insert(encoded), "collision at input[0]={i}");
  }
}

#[tokio::test]
async fn read_attachment_blob_bounded_enforces_prefix_lifecycle_and_storage_caps() {
  let workspace_id = Uuid::new_v4();
  let now = chrono::Utc::now();
  let make_meta = |key: &str, size: u64, status: BlobStatus, deleted_at| BlobMetadata {
    blob_id: Uuid::new_v4(),
    workspace_id,
    key: key.to_string(),
    size,
    mime: "application/vnd.openxmlformats-officedocument.presentationml.presentation".to_string(),
    checksum: None,
    status,
    upload_id: None,
    created_at: now,
    updated_at: now,
    deleted_at,
  };

  let store = Arc::new(DummyBlobStore {
    hard_delete_calls: AtomicUsize::new(0),
    listed_blobs: vec![
      make_meta("ok.pptx", 4, BlobStatus::Completed, None),
      make_meta("empty.pptx", 0, BlobStatus::Completed, None),
      make_meta("pending.pptx", 4, BlobStatus::Pending, None),
      make_meta("deleted.pptx", 4, BlobStatus::Completed, Some(now)),
      make_meta("too-big-meta.pptx", 16, BlobStatus::Completed, None),
      make_meta("drift.pptx", 4, BlobStatus::Completed, None),
    ],
  });
  let svc_ok = BlobService::new(
    store.clone(),
    Arc::new(DummyBlobStorage {
      bounded_payload: Some(Bytes::from_static(b"PK\x03\x04")),
      ..Default::default()
    }),
    "unit-test-sign-key".to_string(),
  );

  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("pdf-export/out.pdf").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::DisallowedKey)
  ));
  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("missing.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::NotFound)
  ));
  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("pending.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::NotFound)
  ));
  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("deleted.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::NotFound)
  ));
  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("empty.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::Empty)
  ));
  assert!(matches!(
    svc_ok
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("too-big-meta.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::TooLarge)
  ));

  let ok = svc_ok
    .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("ok.pptx").unwrap(), 8)
    .await
    .expect("bounded read succeeds");
  assert_eq!(ok.data.as_ref(), b"PK\x03\x04");
  assert_eq!(
    ok.content_type.as_deref(),
    Some("application/vnd.openxmlformats-officedocument.presentationml.presentation")
  );

  // Storage drift: metadata claims 4 bytes, but storage holds 12 bytes (> max_bytes = 8).
  let svc_drift = BlobService::new(
    store,
    Arc::new(DummyBlobStorage {
      bounded_payload: Some(Bytes::from_static(b"0123456789ab")),
      ..Default::default()
    }),
    "unit-test-sign-key".to_string(),
  );
  assert!(matches!(
    svc_drift
      .read_attachment_blob_bounded(workspace_id, &BlobKey::parse("drift.pptx").unwrap(), 8)
      .await,
    Err(AttachmentBlobError::TooLarge)
  ));
}
