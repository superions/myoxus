//! Integration tests for MinIO/S3 blob storage via the opendal backend.
use bytes::Bytes;
use myoxus_application::ports::{
  BlobListRequest, BlobPathWriteRequest, BlobReadResponse, BlobStoragePort, BlobWriteRequest, PortError,
};
use myoxus_infrastructure::storage::{S3StorageConfig, StorageAdapter};
use std::sync::Arc;

fn env_var(name: &str) -> Option<String> {
  std::env::var(name).ok().filter(|v| !v.trim().is_empty())
}

#[tokio::test]
async fn minio_s3_adapter_roundtrip_and_idempotent_delete() {
  let endpoint = match env_var("MINIO_ENDPOINT") {
    Some(v) => v,
    None => {
      eprintln!("MINIO_ENDPOINT not set, skipping minio integration test");
      return;
    }
  };
  let bucket = env_var("MINIO_BUCKET").unwrap_or_else(|| "myoxus-ci".to_string());
  let access_key = env_var("MINIO_ACCESS_KEY").unwrap_or_else(|| "minioadmin".to_string());
  let secret_key = env_var("MINIO_SECRET_KEY").unwrap_or_else(|| "minioadmin".to_string());
  let region = env_var("MINIO_REGION").unwrap_or_else(|| "us-east-1".to_string());

  let adapter = StorageAdapter::new_s3(
    S3StorageConfig {
      bucket: &bucket,
      prefix: Some("integration-tests"),
      endpoint: Some(&endpoint),
      region: Some(&region),
      access_key: Some(&access_key),
      secret_key: Some(&secret_key),
      io_timeout_seconds: None,
      max_retries: None,
    },
    None,
  )
  .expect("s3 adapter should initialize against minio");

  let key = format!("workspace-{}/blob.bin", uuid::Uuid::new_v4());
  let body = Bytes::from_static(b"minio-roundtrip-payload");
  adapter
    .write_blob(BlobWriteRequest {
      key: key.clone(),
      body: body.clone(),
      content_type: Some("application/octet-stream".to_string()),
    })
    .await
    .expect("write to minio should succeed");

  let read: BlobReadResponse = adapter.read_blob(&key).await.expect("read from minio should succeed");
  assert_eq!(read.data, body);

  adapter
    .delete_blob(&key)
    .await
    .expect("first minio delete should succeed");
  adapter
    .delete_blob(&key)
    .await
    .expect("second minio delete should be idempotent");
}

#[tokio::test]
async fn minio_s3_list_prefix_stat_and_streaming_path_roundtrip() {
  let endpoint = match env_var("MINIO_ENDPOINT") {
    Some(v) => v,
    None => {
      eprintln!("MINIO_ENDPOINT not set, skipping minio integration test");
      return;
    }
  };
  let bucket = env_var("MINIO_BUCKET").unwrap_or_else(|| "myoxus-ci".to_string());
  let access_key = env_var("MINIO_ACCESS_KEY").unwrap_or_else(|| "minioadmin".to_string());
  let secret_key = env_var("MINIO_SECRET_KEY").unwrap_or_else(|| "minioadmin".to_string());
  let region = env_var("MINIO_REGION").unwrap_or_else(|| "us-east-1".to_string());

  let adapter: Arc<dyn BlobStoragePort> = Arc::new(
    StorageAdapter::new_s3(
      S3StorageConfig {
        bucket: &bucket,
        prefix: Some("integration-tests"),
        endpoint: Some(&endpoint),
        region: Some(&region),
        access_key: Some(&access_key),
        secret_key: Some(&secret_key),
        io_timeout_seconds: None,
        max_retries: None,
      },
      None,
    )
    .expect("s3 adapter should initialize against minio"),
  );

  let run_prefix = format!("v1p2-01-{}/", uuid::Uuid::new_v4());
  let keys = [
    format!("{run_prefix}z/last.bin"),
    format!("{run_prefix}a/01.bin"),
    format!("{run_prefix}a/nested/02.bin"),
    format!("{run_prefix}m/large.bin"),
  ];

  // Seed small objects + one multi-MiB streamed object.
  for key in &keys[..3] {
    adapter
      .write_blob(BlobWriteRequest {
        key: key.clone(),
        body: Bytes::from(key.as_bytes().to_vec()),
        content_type: Some("application/octet-stream".to_string()),
      })
      .await
      .expect("seed small s3 object");
  }

  let work = tempfile::tempdir().expect("temp dir");
  let payload_len = 2 * 1024 * 1024 + 511;
  let large_payload: Vec<u8> = (0..payload_len).map(|i| ((i * 17) % 251) as u8).collect();
  let src_path = work.path().join("upload.bin");
  std::fs::write(&src_path, &large_payload).expect("write upload source");
  adapter
    .write_blob_from_path(BlobPathWriteRequest {
      key: keys[3].clone(),
      content_type: Some("application/octet-stream".to_string()),
      path: src_path,
      expected_size: payload_len as u64,
    })
    .await
    .expect("streaming write_blob_from_path to s3");

  // Paginated deterministic listing (page size 2).
  let mut listed = Vec::new();
  let mut cursor = None;
  let mut pages = 0;
  loop {
    let page = adapter
      .list_prefix(BlobListRequest {
        prefix: run_prefix.clone(),
        cursor: cursor.clone(),
        limit: 2,
      })
      .await
      .expect("list s3 prefix page");
    pages += 1;
    assert!(page.objects.len() <= 2);
    for obj in &page.objects {
      assert!(obj.last_modified.is_some(), "s3 list should include last_modified");
      assert!(obj.etag.is_some(), "s3 list should include etag");
    }
    listed.extend(page.objects.into_iter().map(|o| o.key));
    cursor = page.next_cursor;
    if cursor.is_none() {
      break;
    }
  }
  assert_eq!(pages, 2);
  let mut expected_keys = keys.to_vec();
  expected_keys.sort();
  assert_eq!(listed, expected_keys);

  // Stat + streaming download of multi-MiB object.
  let stat = adapter.stat_object(&keys[3]).await.expect("stat large s3 object");
  assert_eq!(stat.size, payload_len as u64);
  assert!(stat.last_modified.is_some());
  assert!(stat.etag.is_some());

  let dest_path = work.path().join("downloaded.bin");
  let read_meta = adapter
    .read_blob_to_path(&keys[3], &dest_path)
    .await
    .expect("stream large s3 object to path");
  assert_eq!(read_meta.size, payload_len as u64);
  assert_eq!(std::fs::read(&dest_path).expect("read downloaded"), large_payload);

  // Traversal rejection fails closed before touching S3.
  assert!(matches!(
    adapter.stat_object("../escape").await,
    Err(PortError::InvalidInput(_))
  ));
  assert!(matches!(
    adapter
      .list_prefix(BlobListRequest {
        prefix: "../escape".to_string(),
        cursor: None,
        limit: 10,
      })
      .await,
    Err(PortError::InvalidInput(_))
  ));

  // Cleanup every seeded key.
  for key in &keys {
    adapter.delete_blob(key).await.expect("cleanup s3 test object");
  }
}
