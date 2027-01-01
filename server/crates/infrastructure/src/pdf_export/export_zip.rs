// SPDX-License-Identifier: AGPL-3.0-or-later
//! Deterministic canonical `.zip` export for system and custom PDF templates.
//!
//! Shared between the Admin REST endpoint
//! (`GET /api/admin/pdf-templates/export/{template_id}`) and the CLI
//! (`myoxus-cli pdf templates export`). Exported archives contain `manifest.json`
//! plus every manifest-declared bundle file at its exact relative path so they
//! can be inspected, modified, and re-uploaded cleanly.

use std::collections::BTreeMap;
use std::future::Future;
use std::io::{Cursor, Write};

use myoxus_application::feature_bundle::CapturedPdfCatalog;
use myoxus_domain::entities::PdfTemplate;
use myoxus_domain::repositories::RepositoryError;
use sha2::{Digest, Sha256};
use sqlx::PgPool;
use zip::write::SimpleFileOptions;
use zip::{CompressionMethod, DateTime, ZipWriter};

use super::registry::is_system_pdf_template_row;
use super::templates_repo::list_files_for_template;

/// Byte-deterministic exported PDF template ZIP archive.
#[derive(Debug, Clone)]
pub struct ExportedPdfTemplateZip {
  pub filename: String,
  pub bytes: Vec<u8>,
  pub sha256: String,
  pub file_count: usize,
}

fn sanitize_filename_token(raw: &str, fallback: &str) -> String {
  let clean: String = raw
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
        c
      } else {
        '-'
      }
    })
    .collect();
  let trimmed = clean.trim_matches(['.', '-', '_']);
  if trimmed.is_empty() {
    fallback.to_owned()
  } else {
    trimmed.to_owned()
  }
}

fn validate_export_member_path(path: &str) -> Result<(), RepositoryError> {
  if path.is_empty()
    || path == "manifest.json"
    || path.len() > 256
    || path.starts_with('/')
    || path.contains('\\')
    || path.split('/').any(|seg| seg.is_empty() || seg == "." || seg == "..")
    || path.chars().any(|c| !c.is_ascii_alphanumeric() && !"/._-".contains(c))
  {
    return Err(RepositoryError::Validation(format!(
      "invalid PDF template export member path: `{path}`"
    )));
  }
  Ok(())
}

/// Package `manifest.json` and `files` into a deterministic canonical `.zip`.
pub fn build_pdf_template_export_zip(
  slug: &str,
  version: &str,
  manifest_bytes: &[u8],
  files: &BTreeMap<String, Vec<u8>>,
) -> Result<ExportedPdfTemplateZip, RepositoryError> {
  if manifest_bytes.is_empty() {
    return Err(RepositoryError::Validation("PDF template manifest is empty".into()));
  }
  for path in files.keys() {
    validate_export_member_path(path)?;
  }

  let mut buffer = Vec::new();
  {
    let mut writer = ZipWriter::new(Cursor::new(&mut buffer));
    let options = SimpleFileOptions::default()
      .compression_method(CompressionMethod::Deflated)
      .last_modified_time(DateTime::default())
      .unix_permissions(0o644);

    writer
      .start_file("manifest.json", options)
      .and_then(|_| writer.write_all(manifest_bytes).map_err(Into::into))
      .map_err(|e| RepositoryError::Storage(format!("write manifest.json to PDF export zip: {e}")))?;

    for (path, bytes) in files {
      writer
        .start_file(path, options)
        .and_then(|_| writer.write_all(bytes).map_err(Into::into))
        .map_err(|e| RepositoryError::Storage(format!("write `{path}` to PDF export zip: {e}")))?;
    }
    writer
      .finish()
      .map_err(|e| RepositoryError::Storage(format!("finalize PDF export zip: {e}")))?;
  }

  let sha256 = hex::encode(Sha256::digest(&buffer));
  let safe_slug = sanitize_filename_token(slug, "pdf-template");
  let safe_version = sanitize_filename_token(version, "0.0.0");
  let filename = format!("{safe_slug}-{safe_version}.pdf-template.zip");
  Ok(ExportedPdfTemplateZip {
    filename,
    bytes: buffer,
    sha256,
    file_count: files.len() + 1,
  })
}

/// Export a persisted system or custom PDF template into a deterministic `.zip`.
///
/// System rows (`created_by IS NULL` and deterministic system UUID) are served
/// directly from `system_catalog` in memory with zero `pdf_template_files` or
/// blob-store reads. Custom uploads read their files through `read_blob`
/// (without requiring current Typst engine compatibility so admins can export
/// and migrate incompatible custom bundles).
pub async fn export_pdf_template_zip<F, Fut>(
  pool: &PgPool,
  tpl: &PdfTemplate,
  system_catalog: Option<&CapturedPdfCatalog>,
  mut read_blob: F,
) -> Result<ExportedPdfTemplateZip, RepositoryError>
where
  F: FnMut(String) -> Fut,
  Fut: Future<Output = Result<Vec<u8>, RepositoryError>>,
{
  let (manifest_bytes, files) = if is_system_pdf_template_row(tpl) {
    let bundle = system_catalog
      .and_then(|catalog| catalog.get(&tpl.slug))
      .ok_or_else(|| {
        RepositoryError::Storage(format!(
          "system PDF template catalog does not contain slug `{}`",
          tpl.slug
        ))
      })?;
    (bundle.manifest_bytes.clone(), bundle.files.clone())
  } else {
    let manifest_bytes = serde_json::to_vec_pretty(&tpl.manifest)
      .map_err(|e| RepositoryError::Storage(format!("serialize PDF manifest for export: {e}")))?;
    let rows = list_files_for_template(pool, tpl.id).await?;
    let mut files = BTreeMap::new();
    for row in rows {
      let bytes = read_blob(row.blob_key).await?;
      files.insert(row.file_path, bytes);
    }
    (manifest_bytes, files)
  };

  build_pdf_template_export_zip(&tpl.slug, &tpl.version, &manifest_bytes, &files)
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::io::Read;
  use zip::ZipArchive;

  #[test]
  fn build_pdf_template_export_zip_is_deterministic_and_rejects_bad_paths() {
    let manifest = br#"{"id":"report","version":"1.2.0"}"#;
    let files = BTreeMap::from([
      ("i18n/en.json".to_owned(), b"{}".to_vec()),
      ("main.typ".to_owned(), b"= Report\n".to_vec()),
    ]);

    let first = build_pdf_template_export_zip("report", "1.2.0", manifest, &files).expect("first zip");
    let second = build_pdf_template_export_zip("report", "1.2.0", manifest, &files).expect("second zip");
    assert_eq!(first.bytes, second.bytes, "export ZIP bytes must be deterministic");
    assert_eq!(first.sha256, second.sha256);
    assert_eq!(first.filename, "report-1.2.0.pdf-template.zip");
    assert_eq!(first.file_count, 3);

    let mut archive = ZipArchive::new(Cursor::new(&first.bytes)).expect("open zip");
    assert_eq!(archive.len(), 3);
    let mut names = Vec::new();
    for idx in 0..archive.len() {
      let mut entry = archive.by_index(idx).expect("entry");
      let name = entry.name().expect("valid entry name").into_owned();
      let mut content = Vec::new();
      entry.read_to_end(&mut content).expect("read entry");
      if name == "manifest.json" {
        assert_eq!(content, manifest);
      } else {
        assert_eq!(content, files[&name]);
      }
      names.push(name);
    }
    assert_eq!(names, vec!["manifest.json", "i18n/en.json", "main.typ"]);

    let bad_files = BTreeMap::from([("manifest.json".to_owned(), b"dup".to_vec())]);
    assert!(build_pdf_template_export_zip("report", "1.2.0", manifest, &bad_files).is_err());

    let traversal = BTreeMap::from([("../secret.typ".to_owned(), b"x".to_vec())]);
    assert!(build_pdf_template_export_zip("report", "1.2.0", manifest, &traversal).is_err());
  }
}
