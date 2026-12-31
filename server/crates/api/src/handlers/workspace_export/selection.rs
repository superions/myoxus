// SPDX-License-Identifier: AGPL-3.0-or-later
use super::{map_export_error, stream_zip, verify_same_origin_post};
use crate::{
  handlers::{docx, pptx},
  state::ApiState,
};
use axum::{
  Json,
  extract::{Path, State},
  http::{HeaderMap, StatusCode},
  response::{IntoResponse, Response},
};
use myoxus_application::{
  docx::{ConversionWarning, OfficeExportFormat},
  pdf_export::service::{PdfExportCreateRequest, PdfExportService},
  permission::WorkspaceResource,
  workspace_export::selection::{Selection, SelectionArchive, Source},
};
use serde::Deserialize;
use std::sync::{Arc, LazyLock};
use tokio::sync::Semaphore;
use uuid::Uuid;

static EXPORTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(2)));

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "lowercase")]
enum PageFormat {
  Docx,
  Markdown,
  Pdf,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Request {
  doc_ids: Vec<String>,
  page_format: PageFormat,
}

#[tracing::instrument(skip_all)]
pub async fn export_selection(
  State(state): State<ApiState>,
  Path(workspace): Path<Uuid>,
  headers: HeaderMap,
  Json(input): Json<Request>,
) -> Result<Response, StatusCode> {
  verify_same_origin_post(&state, &headers).await?;
  let actor =
    crate::document_access::require_workspace_read_user_or_mcp_bearer(&state, &headers, workspace, "read:docs").await?;
  if input.doc_ids.is_empty()
    || input
      .doc_ids
      .iter()
      .any(|id| crate::handlers::rpc::parse_document_key_or_pseudo_not_found(id).is_err())
  {
    return Err(StatusCode::BAD_REQUEST);
  }
  let permit = EXPORTS
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
  let metadata = state
    .document_metadata_service()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let permissions = state.permission_service();
  let count = input.doc_ids.len();
  let selection = Selection::capture(
    state.doc(),
    &permissions,
    WorkspaceResource {
      user_id: actor,
      workspace_id: workspace,
    },
    input.doc_ids,
  )
  .await
  .map_err(map_export_error)?;
  let mut archive = SelectionArchive::new().map_err(map_export_error)?;
  let origin = state.effective_config().await.server_origin();
  let mut pdf = None;
  for index in 0..count {
    let source = selection.source(index, &metadata).await.map_err(map_export_error)?;
    let (title, ext, bytes, warnings) = match source {
      Source::Workbook { title, package } => (title, "xlsx", package, vec![]),
      Source::Page(_) if matches!(input.page_format, PageFormat::Markdown) => {
        let (title, bytes, warnings) = selection.markdown(index, &origin).await.map_err(map_export_error)?;
        (title, "md", bytes, warnings)
      }
      Source::Page(id) if matches!(input.page_format, PageFormat::Pdf) => {
        // A workbook-only selection needs no PDF template, even if the user
        // picked PDF for Pages.
        if pdf.is_none() {
          pdf = Some(PagePdf::new(&state, workspace).await?);
        }
        let renderer = pdf.as_ref().ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
        let title = selection.title(index).map_err(map_export_error)?;
        let (data, warnings) = renderer.render(&state, actor, id, title).await?;
        (title.to_owned(), "pdf", data, warnings)
      }
      Source::Page(id) => {
        let output = match docx::render_authorized(state.clone(), actor, workspace, id, OfficeExportFormat::Docx).await
        {
          Ok(out) => out,
          Err(response) => return Ok(response),
        };
        (output.title, "docx", output.bytes.into(), output.warnings)
      }
      Source::Presentation(id) => {
        let output = match pptx::render_authorized(state.clone(), actor, workspace, id, Default::default()).await {
          Ok(out) => out,
          Err(response) => return Ok(response),
        };
        (output.title, "pptx", output.bytes.into(), output.warnings)
      }
      Source::WordDocument(id) if matches!(input.page_format, PageFormat::Pdf) => {
        let (bytes, title) = match crate::handlers::word_doc::render_word_pdf_authorized(
          &state,
          actor,
          workspace,
          id,
          myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
          false,
        )
        .await
        {
          Ok(out) => out,
          Err(response) => return Ok(response),
        };
        (title, "pdf", bytes.into(), vec![])
      }
      Source::WordDocument(id) => {
        let source = myoxus_application::permission::DocResource {
          user_id: actor,
          workspace_id: workspace,
          doc_id: id,
        };
        let (record, bytes) = match state
          .word_doc_service()
          .export_package_bytes(
            &source,
            myoxus_application::word_doc::WordDocPackageSelection::Current,
            false,
            None,
          )
          .await
        {
          Ok(out) => out,
          Err(err) => return Ok(crate::handlers::word_doc::map_word_doc_service_error(err)),
        };
        (
          record.title,
          record.selected_package.package_flavor.extension(),
          bytes.into(),
          vec![],
        )
      }
    };
    archive = tokio::task::spawn_blocking(move || {
      archive.add(index, &title, ext, &bytes, warnings)?;
      Ok(archive)
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(map_export_error)?;
  }
  let (zip, warning_count) = tokio::task::spawn_blocking(move || archive.finish())
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(map_export_error)?;
  selection.verify().await.map_err(map_export_error)?;
  let response = stream_zip(zip, "Myoxus.zip", permit)?;
  Ok(([("x-myoxus-export-warnings", warning_count.to_string())], response).into_response())
}

/// Use the same admission, version capture, audit, renderer and durable
/// artifacts as individual Page exports. Pin the workspace default once.
struct PagePdf {
  service: PdfExportService,
  workspace_id: Uuid,
  template_id: String,
  accepts_title: bool,
}

impl PagePdf {
  async fn new(state: &ApiState, workspace_id: Uuid) -> Result<Self, StatusCode> {
    let service = crate::pdf_export_adapter::create_get_service(Arc::new(state.clone()));
    let template_id = service
      .pdf_assignment_repo
      .as_ref()
      .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
      .list_for_workspace(workspace_id)
      .await
      .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
      .into_iter()
      .find(|a| a.is_default)
      .ok_or(StatusCode::PRECONDITION_FAILED)?
      .template_id
      .to_string();
    // Only send declared template fields. A strict schema can reject extra
    // properties, while the standard cover requires the Page title.
    let accepts_title = service
      .backend
      .template(&template_id)
      .await
      .map_err(|_| StatusCode::PRECONDITION_FAILED)?
      .manifest
      .inputs_schema
      .pointer("/properties/title")
      .is_some();
    Ok(Self {
      accepts_title,
      service,
      workspace_id,
      template_id,
    })
  }

  async fn render(
    &self,
    state: &ApiState,
    actor: Uuid,
    doc_id: Uuid,
    title: &str,
  ) -> Result<(axum::body::Bytes, Vec<ConversionWarning>), StatusCode> {
    use tokio::time::{Duration, sleep, timeout};
    let request = PdfExportCreateRequest {
      workspace_id: self.workspace_id,
      doc_id,
      template_id: self.template_id.clone(),
      locale: None,
      paper_size: None,
      orientation: None,
      image_quality: None,
      compliance_profile: None,
      cover_page: None,
      toc_behavior: None,
      footer_style: None,
      page_numbering: None,
      color_variant: None,
      confidentiality_label: None,
      typed_inputs: self.accepts_title.then(|| serde_json::json!({"title":title})),
      document_version_id: None,
    };
    let job = timeout(Duration::from_secs(120), async {
      let mut job = self
        .service
        .create(myoxus_domain::audit::AuditActor::user(actor, None), actor, request)
        .await?;
      while matches!(job.status.as_str(), "queued" | "running") {
        sleep(Duration::from_millis(500)).await;
        job = self.service.get(actor, job.id).await?;
      }
      Ok::<_, myoxus_application::pdf_export::error::PdfExportError>(job)
    })
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|e| {
      if e.authorization.is_some() {
        StatusCode::FORBIDDEN
      } else if e
        .extensions
        .as_ref()
        .and_then(|d| d.0.get("renderer_diagnostics"))
        .and_then(|v| v.as_array())
        .is_some_and(|issues| issues.iter().any(|issue| issue["code"] == "missing_asset"))
      {
        StatusCode::FAILED_DEPENDENCY
      } else {
        StatusCode::UNPROCESSABLE_ENTITY
      }
    })?;
    if job.status != "done"
      || job.workspace_id != self.workspace_id
      || job.doc_id != doc_id
      || job.expires_at.is_some_and(|t| t <= chrono::Utc::now())
    {
      return Err(StatusCode::UNPROCESSABLE_ENTITY);
    }
    let id = job.output_blob_id.ok_or(StatusCode::INTERNAL_SERVER_ERROR)?;
    let blob_key = myoxus_application::pdf_export::jobs::pdf_export_blob_key(id);
    let bytes = state
      .blob()
      .get_blob(self.workspace_id, &blob_key)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
      .data;
    let mut warnings = Vec::new();
    if !job.unmapped_font_families.is_empty() {
      warnings.push(ConversionWarning {
        code: "unmapped_font_families",
        count: job.unmapped_font_families.len(),
      });
    }
    Ok((bytes, warnings))
  }
}
