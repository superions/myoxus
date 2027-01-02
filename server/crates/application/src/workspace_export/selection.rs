// SPDX-License-Identifier: AGPL-3.0-or-later
//! Flat, ordered export of explicitly selected live documents. No recursive
//! folder traversal and no fallback to workspace-wide scope.
use std::collections::BTreeMap;

use bytes::Bytes;
use myoxus_domain::entities::{Doc, DocKind};
use uuid::Uuid;

use super::{
  WorkspaceExportError as Error,
  archive::{FinishedZipTempFile, StreamingZipBuilder},
};
use crate::{
  auth::AuthError,
  doc::DocService,
  document_metadata::DocumentMetadataService,
  docx::ConversionWarning,
  markdown::{
    AuthorizedMarkdownDocument, MarkdownProjectionPolicy, MarkdownReferenceLookup, project_document_with_references,
  },
  permission::{PermissionService, WorkspaceResource},
  xlsx::WorkbookSelection,
};

pub enum Source {
  Page(Uuid),
  Presentation(Uuid),
  TextDocument(Uuid),
  Workbook { title: String, package: Bytes },
}

pub struct Selection<'a> {
  docs: &'a DocService,
  permissions: &'a PermissionService,
  scope: WorkspaceResource,
  records: Vec<Doc>,
  keys: Vec<String>,
}

impl<'a> Selection<'a> {
  #[tracing::instrument(skip_all)]
  pub async fn capture(
    docs: &'a DocService,
    permissions: &'a PermissionService,
    scope: WorkspaceResource,
    keys: Vec<String>,
  ) -> Result<Self, Error> {
    if keys.is_empty() || keys.len() > 100 {
      return Err(Error::InventoryLimit);
    }
    let records = Self::authorized_records(docs, permissions, &scope, &keys).await?;
    Ok(Self {
      docs,
      permissions,
      scope,
      records,
      keys,
    })
  }

  async fn authorized_records(
    docs: &DocService,
    permissions: &PermissionService,
    scope: &WorkspaceResource,
    keys: &[String],
  ) -> Result<Vec<Doc>, Error> {
    let mut records = docs.metadata_by_external_keys(scope.workspace_id, keys).await?;
    let selected = keys
      .iter()
      .map(|key| {
        records
          .remove(key)
          .filter(|doc| eligible(scope.workspace_id, doc))
          .ok_or(AuthError::ActionForbidden)
      })
      .collect::<Result<Vec<_>, _>>()?;
    let ids = selected.iter().map(|d| d.id).collect::<Vec<_>>();
    let readable = permissions
      .readable_doc_ids(scope.user_id, scope.workspace_id, &ids)
      .await?;
    if readable.len() != ids.len() {
      return Err(AuthError::ActionForbidden.into());
    }
    Ok(selected)
  }

  /// Materialize only one member at a time. Workbook identity takes precedence
  /// over ordinary Page/Edgeless display preferences.
  pub async fn source(&self, index: usize, metadata: &DocumentMetadataService) -> Result<Source, Error> {
    let record = self.records.get(index).ok_or(Error::Projection)?;
    let id = record.id;
    let ws = self.scope.workspace_id;
    if record.editor_kind == myoxus_domain::entities::DocEditorKind::TextDocument {
      return Ok(Source::TextDocument(id));
    }
    if self.docs.load.workbook_pointer(ws, id, None).await?.is_some() {
      let revision = self
        .docs
        .load
        .workbook_revision(ws, id, WorkbookSelection::Current)
        .await?;
      return Ok(Source::Workbook {
        title: revision.title,
        package: revision.package,
      });
    }
    let projection = metadata
      .get_projection_uncached(id, ws)
      .await
      .map_err(|_| Error::Projection)?;
    match projection.presentation.and_then(|p| p.primary_mode).as_deref() {
      Some("edgeless") | Some("presentation") => Ok(Source::Presentation(id)),
      None | Some("page") => Ok(Source::Page(id)),
      _ => Err(Error::Projection),
    }
  }

  /// Keep reference resolution inside the authorized selection. A link does
  /// not extend export scope or grant access to the target title.
  pub async fn markdown(&self, index: usize, origin: &str) -> Result<(String, Bytes, Vec<ConversionWarning>), Error> {
    let doc = self.records.get(index).ok_or(Error::Projection)?;
    let ws = self.scope.workspace_id;
    let source = self
      .docs
      .load
      .load_full_doc_with_revision_bounded(ws, doc.id, self.docs.snapshot_ingress_max_bytes())
      .await?;
    let lookup = MarkdownReferenceLookup::new(
      &format!("{}/workspace/{ws}", origin.trim_end_matches('/')),
      self.records.iter().map(|doc| AuthorizedMarkdownDocument {
        external_id: doc.external_id.clone(),
        title: doc.title.clone(),
      }),
    )
    .map_err(|_| Error::Projection)?;
    let title = doc.title.clone();
    tokio::task::spawn_blocking(move || {
      let projected =
        project_document_with_references(&source.payload, title, MarkdownProjectionPolicy::default(), &lookup)
          .map_err(|_| Error::Projection)?;
      let mut warnings = Vec::new();
      if projected.partial || !projected.diagnostics.is_empty() {
        warnings.push(ConversionWarning {
          code: "markdown_conversion_limited",
          count: projected.diagnostics.len().max(1),
        });
      }
      // Some Pages already start with the title as a level-one heading.
      // Keep that authored heading intact, including a following anchor.
      let heading = format!(
        "# {}",
        crate::markdown::escape_markdown_literal_text(&projected.title.replace(['\n', '\r'], " "))
      );
      let markdown = if projected.title.trim().is_empty() || projected.markdown.lines().next() == Some(heading.as_str())
      {
        projected.markdown
      } else {
        format!("{heading}\n\n{}", projected.markdown)
      };
      Ok((projected.title, markdown.into(), warnings))
    })
    .await
    .map_err(|_| Error::Projection)?
  }

  pub fn title(&self, index: usize) -> Result<&str, Error> {
    self
      .records
      .get(index)
      .map(|d| d.title.as_str())
      .ok_or(Error::Projection)
  }

  /// Re-resolve the same keys before releasing bytes, including trash, ACL
  /// changes and a replaced document under a previously selected key.
  pub async fn verify(&self) -> Result<(), Error> {
    let current = Self::authorized_records(self.docs, self.permissions, &self.scope, &self.keys).await?;
    if self.records.iter().zip(current).any(|(old, new)| old.id != new.id) {
      return Err(AuthError::ActionForbidden.into());
    }
    Ok(())
  }
}

fn eligible(workspace: Uuid, doc: &Doc) -> bool {
  doc.workspace_id == Some(workspace)
    && doc.doc_kind == DocKind::Content
    && !doc.is_workspace_root
    && !doc.blocked
    && doc.deleted_at.is_none()
}

/// Numeric prefixes preserve selection order, disambiguate equal titles on
/// case-insensitive filesystems, and keep Windows device names harmless.
fn filename(index: usize, title: &str, extension: &str) -> String {
  let segment = super::paths::portable_segment(title);
  let name = segment
    .get(..segment.len().saturating_sub(extension.len() + 1))
    .filter(|_| segment.to_ascii_lowercase().ends_with(&format!(".{extension}")))
    .unwrap_or(&segment);
  let sanitized: String = name
    .chars()
    .take(200)
    .map(|c| match c {
      ':' | '*' | '?' | '"' | '<' | '>' | '|' | '\u{202a}'..='\u{202e}' | '\u{2066}'..='\u{2069}' => '-',
      _ => c,
    })
    .collect();
  format!(
    "{:03} - {}.{}",
    index + 1,
    sanitized[..sanitized.floor_char_boundary(200)].trim_end_matches([' ', '.']),
    extension
  )
}

pub struct SelectionArchive {
  zip: StreamingZipBuilder,
  warnings: BTreeMap<String, Vec<ConversionWarning>>,
  total: usize,
}

impl SelectionArchive {
  pub fn new() -> Result<Self, Error> {
    Ok(Self {
      zip: StreamingZipBuilder::new()?,
      warnings: BTreeMap::new(),
      total: 0,
    })
  }

  pub fn add(
    &mut self,
    index: usize,
    title: &str,
    extension: &str,
    bytes: &[u8],
    warnings: Vec<ConversionWarning>,
  ) -> Result<(), Error> {
    self.total = self.total.checked_add(bytes.len()).ok_or(Error::OutputLimit)?;
    if self.total > 256 * 1024 * 1024 {
      return Err(Error::OutputLimit);
    }
    if !matches!(
      extension,
      "xlsx" | "docx" | "docm" | "dotx" | "dotm" | "pptx" | "md" | "pdf"
    ) {
      return Err(Error::Projection);
    }
    let path = filename(index, title, extension);
    self.zip.add_file(&path, bytes)?;
    if !warnings.is_empty() {
      self.warnings.insert(path, warnings);
    }
    Ok(())
  }

  pub fn finish(mut self) -> Result<(FinishedZipTempFile, usize), Error> {
    if !self.warnings.is_empty() {
      let report = serde_json::to_vec_pretty(&self.warnings).map_err(|_| Error::Archive)?;
      self.zip.add_file("conversion-warnings.json", &report)?;
    }
    let file = self.zip.finish()?;
    if file.size_bytes > 256 * 1024 * 1024 {
      return Err(Error::OutputLimit);
    }
    Ok((file, self.warnings.len()))
  }
}
