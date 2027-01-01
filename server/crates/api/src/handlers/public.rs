//! Anonymous public publishing routes.
//!
//! Public reads are not workspace reads. These handlers use the public ACL
//! service and return 404 for all anonymous denials.

use axum::{
  extract::{Path, Query, State},
  http::{HeaderMap, StatusCode, header},
  response::{IntoResponse, Redirect, Response},
};
use myoxus_application::auth::AuthError;
use myoxus_application::doc::DocSpaceKind;
use myoxus_application::document_metadata::DocumentMetadataProjectionMode;
use myoxus_application::public::{
  DEFAULT_PUBLIC_THEME_VERSION, PUBLIC_RENDERER_VERSION, PUBLIC_REVOCABLE_CACHE_CONTROL, PublicAllow, PublicService,
  document_metadata_badges,
};
use myoxus_domain::document_key::DocumentKey;
use myoxus_domain::repositories::PageRequest;
use myoxus_infrastructure::public::{PgPublicRepository, asset_manifest_entry};
use myoxus_public_render::{
  HtmlRenderOptions, PublicBreadcrumb, PublicDocIr, PublicSiteShellOptions, WorkspaceIndex, WorkspaceIndexFolder,
  WorkspaceIndexItem, apply_public_asset_url, document_from_yjs, public_document_path, public_folder_path,
  render_document_html, render_workspace_index_html, resolve_asset_candidates,
};
use serde::Deserialize;
use tracing::{debug, info, instrument, warn};
use uuid::Uuid;

use crate::state::ApiState;

fn public_service(state: &ApiState) -> Result<PublicService<PgPublicRepository>, StatusCode> {
  let pool = state.metrics_pool().ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  Ok(PublicService::new(PgPublicRepository::new(pool)))
}

fn parse_uuid(value: &str) -> Result<Uuid, StatusCode> {
  Uuid::parse_str(value).map_err(|_| StatusCode::NOT_FOUND)
}

async fn resolve_public_route_doc_id(
  state: &ApiState,
  workspace_id: Uuid,
  route_doc_id: &str,
) -> Result<Uuid, StatusCode> {
  let document_key = DocumentKey::parse(route_doc_id).map_err(|_| StatusCode::NOT_FOUND)?;
  let doc_id = state
    .doc()
    .resolve_document_key(workspace_id, DocSpaceKind::Workspace, &document_key)
    .await
    .map_err(|err| {
      warn!(%workspace_id, route_doc_id, error = %err, "public route doc id resolution failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .ok_or(StatusCode::NOT_FOUND)?;
  let metadata = state
    .doc()
    .get_metadata(doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .ok_or(StatusCode::NOT_FOUND)?;
  if metadata.deleted_at.is_some() {
    return Err(StatusCode::NOT_FOUND);
  }
  Ok(doc_id)
}

fn canonical_url(state: &ApiState, path: &str) -> String {
  format!("{}{}", state.config.server.origin.trim_end_matches('/'), path)
}

fn public_theme_css_url(workspace_id: Uuid) -> String {
  format!("/api/branding/theme.css?workspaceId={workspace_id}")
}

fn html_options(state: &ApiState, workspace_id: Uuid, path: &str, noindex: bool) -> HtmlRenderOptions {
  let public = &state.config.public_publishing;
  HtmlRenderOptions {
    canonical_url: canonical_url(state, path),
    theme_css_url: public_theme_css_url(workspace_id),
    favicon_url: "/favicon.ico".to_string(),
    noindex,
    locale: state.config.i18n.default_locale.clone(),
    snapshot_relative_links: false,
    site_shell: PublicSiteShellOptions {
      breadcrumbs_enabled: public.site_shell.breadcrumbs_enabled,
      toc_enabled: public.site_shell.toc_enabled,
      max_toc_depth: public.site_shell.max_toc_depth,
      previous_next_enabled: public.site_shell.previous_next_enabled,
      code_copy_enabled: public.site_shell.code_copy_enabled,
      syntax_highlighting_enabled: public.site_shell.syntax_highlighting_enabled,
      search_enabled: false,
      asset_base_url: None,
      search_bundle_url: None,
      social_card_url: None,
      breadcrumbs: Vec::new(),
      previous: None,
      next: None,
      footer_note: None,
    },
  }
}

fn public_html_csp(state: &ApiState) -> String {
  use base64::Engine as _;
  use sha2::{Digest as _, Sha256};

  let script_src = match state.html_renderer() {
    Ok(renderer) if !renderer.public_js().is_empty() => {
      let digest = Sha256::digest(renderer.public_js().as_bytes());
      format!("'sha256-{}'", base64::engine::general_purpose::STANDARD.encode(digest))
    }
    _ => "'none'".to_string(),
  };
  format!(
    "default-src 'none'; script-src {script_src}; style-src 'self' 'unsafe-inline'; img-src 'self' data: https:; font-src 'self' data:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'self'"
  )
}

fn html_response(state: &ApiState, html: String, noindex: bool) -> Response {
  let robots = if noindex { "noindex,nofollow" } else { "index,follow" };
  let csp = public_html_csp(state);
  let mut response = (StatusCode::OK, html).into_response();
  let headers = response.headers_mut();
  headers.insert(
    header::CONTENT_TYPE,
    "text/html; charset=utf-8".parse().expect("static header"),
  );
  headers.insert(
    header::CACHE_CONTROL,
    PUBLIC_REVOCABLE_CACHE_CONTROL.parse().expect("static header"),
  );
  headers.insert(
    header::X_CONTENT_TYPE_OPTIONS,
    "nosniff".parse().expect("static header"),
  );
  headers.insert(
    header::REFERRER_POLICY,
    "strict-origin-when-cross-origin".parse().expect("static header"),
  );
  headers.insert(
    header::HeaderName::from_static("x-robots-tag"),
    robots.parse().expect("static header"),
  );
  if let Ok(csp_val) = csp.parse() {
    headers.insert(header::CONTENT_SECURITY_POLICY, csp_val);
  }
  response
}

#[derive(Default, Deserialize)]
pub(crate) struct PublicWorkspaceQuery {
  folder: Option<String>,
  first: Option<i64>,
  offset: Option<i64>,
}

#[instrument(skip_all, fields(workspace_id = %workspace_id, route = "/public/{workspace_id}"))]
pub(crate) async fn public_workspace_handler(
  State(state): State<ApiState>,
  Path(workspace_id): Path<String>,
  Query(query): Query<PublicWorkspaceQuery>,
) -> Result<Response, StatusCode> {
  if !state.config.public_publishing.enabled || !state.config.public_publishing.dynamic_routes_enabled {
    return Err(StatusCode::NOT_FOUND);
  }
  let workspace_id = parse_uuid(&workspace_id)?;
  let service = public_service(&state)?;
  let overview = state
    .workspace_overview_service()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
  let read = overview
    .read_public(
      &service,
      workspace_id,
      query.folder.as_deref(),
      PageRequest {
        limit: query.first.unwrap_or(50),
        offset: query.offset.unwrap_or(0),
      },
    )
    .await
    .map_err(|err| match err {
      AuthError::NotFound(_) | AuthError::ActionForbidden => StatusCode::NOT_FOUND,
      _ => {
        warn!(%workspace_id, folder_id = ?query.folder, error = %err, "public overview read failed");
        StatusCode::INTERNAL_SERVER_ERROR
      }
    })?;
  let mut introduction = None;
  if let Some(document) = &read.page.introduction {
    match load_public_document(&state, &service, workspace_id, document.doc_id).await {
      Ok(loaded) => {
        introduction = Some(loaded.ir);
      }
      // The binding does not override the document's current publication state.
      Err(StatusCode::NOT_FOUND) => {
        if read.page.folder.is_some() && read.page.children.is_empty() && read.page.documents.is_empty() {
          return Err(StatusCode::NOT_FOUND);
        }
      }
      Err(status) => return Err(status),
    }
  }
  let allow = service
    .decide_workspace(workspace_id)
    .await
    .map_err(|err| {
      warn!(%workspace_id, error = %err, "public workspace ACL failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .allowed()
    .ok_or(StatusCode::NOT_FOUND)?;
  let path = read.page.folder.as_ref().map_or_else(
    || format!("/public/{workspace_id}"),
    |folder| public_folder_path(workspace_id, &folder.id),
  );
  let page_link = |offset: i64| {
    format!(
      "{path}{}first={}&offset={offset}",
      if path.contains('?') { '&' } else { '?' },
      read.register_page.limit
    )
  };
  let index = WorkspaceIndex {
    document_count: read.document_count as usize,
    previous_page: (read.register_page.offset > 0)
      .then(|| page_link((read.register_page.offset - read.register_page.limit).max(0))),
    next_page: (read.register_page.offset.saturating_add(read.register_page.limit) < read.document_count)
      .then(|| page_link(read.register_page.offset + read.register_page.limit)),
    register_columns: myoxus_application::workspace_overview::public_register_columns(&read.page),
    workspace_id,
    title: allow.title.clone().unwrap_or_else(|| "Public workspace".to_string()),
    description: if read.page.folder.is_none() {
      allow.workspace_description
    } else {
      String::new()
    },
    folder_title: read.page.folder.as_ref().map(|folder| folder.name.clone()),
    introduction,
    folders: read
      .page
      .children
      .iter()
      .map(|folder| WorkspaceIndexFolder {
        title: folder.name.clone(),
        href: public_folder_path(workspace_id, &folder.id),
      })
      .collect(),
    items: read
      .page
      .documents
      .iter()
      .map(|doc| WorkspaceIndexItem {
        register: myoxus_application::workspace_overview::public_register_values(doc, &read.page),
        href: Some(public_document_path(
          doc.reference.workspace_id(),
          doc.reference.resource_id(),
        )),
        doc_id: doc.doc_id,
        route_key: doc.reference.resource_id().to_string(),
        title: doc.title.clone(),
        public_mode: doc.public_mode.clone().unwrap_or_else(|| "Page".to_string()),
      })
      .collect(),
  };
  let mut options = html_options(&state, workspace_id, &path, allow.noindex);
  if read.page.folder.is_some() {
    options.site_shell.breadcrumbs.push(PublicBreadcrumb {
      label: index.title.clone(),
      href: Some(format!("/public/{workspace_id}")),
    });
    for (position, folder) in read.page.breadcrumbs.iter().enumerate() {
      options.site_shell.breadcrumbs.push(PublicBreadcrumb {
        label: folder.name.clone(),
        href: (position + 1 < read.page.breadcrumbs.len()).then(|| public_folder_path(workspace_id, &folder.id)),
      });
    }
  }
  let renderer = state.html_renderer().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  let rendered = render_workspace_index_html(&renderer, &index, &options).map_err(|err| {
    warn!(%workspace_id, error = %err, "public workspace render failed");
    StatusCode::INTERNAL_SERVER_ERROR
  })?;
  info!(%workspace_id, outcome = "allow", cache_status = "rendered", "public workspace route served");
  Ok(html_response(&state, rendered.html, allow.noindex))
}

#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id, route = "/public/{workspace_id}/{doc_id}"))]
pub(crate) async fn public_document_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id)): Path<(String, String)>,
) -> Result<Response, StatusCode> {
  if !state.config.public_publishing.enabled || !state.config.public_publishing.dynamic_routes_enabled {
    return Err(StatusCode::NOT_FOUND);
  }
  let workspace_id = parse_uuid(&workspace_id)?;
  let resolved_doc_id = resolve_public_route_doc_id(&state, workspace_id, &doc_id).await?;
  render_public_document(&state, workspace_id, resolved_doc_id, &doc_id).await
}

async fn render_public_document(
  state: &ApiState,
  workspace_id: Uuid,
  doc_id: Uuid,
  route_doc_id: &str,
) -> Result<Response, StatusCode> {
  let service = public_service(state)?;
  let allow = service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public doc ACL failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .allowed()
    .ok_or(StatusCode::NOT_FOUND)?;
  // Overview documents are published exclusively inside `/public/{ws}` and
  // `/public/{ws}?folder={id}` — never as standalone document URLs; owned
  // `database_row` documents are never directly publicly addressable.
  if matches!(
    allow.doc_kind,
    Some(myoxus_domain::entities::DocKind::Overview | myoxus_domain::entities::DocKind::DatabaseRow)
  ) || allow.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook
  {
    return Err(StatusCode::NOT_FOUND);
  }
  if allow.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument {
    if allow
      .public_mode
      .as_deref()
      .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
    {
      return Err(StatusCode::NOT_FOUND);
    }
    return render_public_word_document(state, &service, &allow, workspace_id, doc_id, route_doc_id).await;
  }
  let LoadedPublicDocument { ir, allow } = load_public_document(state, &service, workspace_id, doc_id).await?;
  let public_mode = allow.public_mode.as_deref().unwrap_or("Page");
  let path = public_document_path(workspace_id, route_doc_id);
  let mut options = html_options(state, workspace_id, &path, allow.noindex);
  options.site_shell.breadcrumbs = vec![
    PublicBreadcrumb {
      label: allow
        .workspace_title
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Workspace".to_string()),
      href: Some(format!("/public/{workspace_id}")),
    },
    PublicBreadcrumb {
      label: ir.document.title.clone(),
      href: None,
    },
  ];
  let renderer = state.html_renderer().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  let rendered = render_document_html(&renderer, &ir, &options).map_err(|err| {
    warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public doc render failed");
    StatusCode::INTERNAL_SERVER_ERROR
  })?;
  info!(
    %workspace_id,
    %doc_id,
    public_mode,
    renderer_version = renderer.renderer_version(PUBLIC_RENDERER_VERSION),
    theme_version = DEFAULT_PUBLIC_THEME_VERSION,
    outcome = "allow",
    cache_status = "rendered",
    "public document route served"
  );
  Ok(html_response(state, rendered.html, allow.noindex))
}

/// Anonymous read-only SSR HTML viewer for a publicly published `WordDocument`.
/// Always renders in `NoMarkup` + `show_comments = false` with zero `.docx` link.
async fn render_public_word_document(
  state: &ApiState,
  service: &PublicService<PgPublicRepository>,
  allow: &PublicAllow,
  workspace_id: Uuid,
  doc_id: Uuid,
  route_doc_id: &str,
) -> Result<Response, StatusCode> {
  let (meta, _) = load_or_render_public_word_meta(state, service, workspace_id, doc_id).await?;
  let path = public_document_path(workspace_id, route_doc_id);
  let mut options = html_options(state, workspace_id, &path, allow.noindex);
  options.site_shell.breadcrumbs = vec![
    PublicBreadcrumb {
      label: allow
        .workspace_title
        .clone()
        .filter(|value| !value.trim().is_empty())
        .unwrap_or_else(|| "Workspace".to_string()),
      href: Some(format!("/public/{workspace_id}")),
    },
    PublicBreadcrumb {
      label: meta.title.clone(),
      href: None,
    },
  ];
  let pages = meta
    .pages
    .iter()
    .enumerate()
    .map(|(idx, p)| myoxus_public_render::word_doc::PublicWordPage {
      page_index: idx,
      width_pt: p.width_pt,
      height_pt: p.height_pt,
      image_url: format!("{path}/word-pages/{idx}"),
    })
    .collect();
  let outline = meta
    .outline
    .iter()
    .map(|o| myoxus_public_render::word_doc::PublicWordOutlineItem {
      title: o.title.clone(),
      level: o.level,
      page_index: o.page_index,
    })
    .collect();
  let metadata_badges = load_public_word_metadata_badges(state, workspace_id, doc_id).await;
  let public_word = myoxus_public_render::word_doc::PublicWordDocument {
    workspace_id,
    doc_id,
    title: meta.title.clone(),
    metadata_badges,
    pages,
    outline,
    pdf_url: format!("{path}/export/pdf"),
  };
  let renderer = state.html_renderer().map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  let rendered =
    myoxus_public_render::word_doc::render_word_document_html(&renderer, &public_word, &options).map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public word doc render failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?;
  // Re-verify public ACL immediately before releasing bytes.
  let final_allow = service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .allowed()
    .filter(|a| {
      a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
        && !a
          .public_mode
          .as_deref()
          .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
    })
    .ok_or(StatusCode::NOT_FOUND)?;
  info!(
    %workspace_id,
    %doc_id,
    page_count = meta.page_count,
    outcome = "allow",
    "public word document SSR page served"
  );
  Ok(html_response(state, rendered.html, final_allow.noindex))
}

async fn load_public_word_metadata_badges(
  state: &ApiState,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Vec<myoxus_public_render::DocumentBadge> {
  let (Some(metadata_service), Some(policy_repo)) =
    (state.document_metadata_service(), state.document_metadata_policy_repo())
  else {
    return Vec::new();
  };
  let Ok(projection) = metadata_service
    .get_projection(doc_id, workspace_id, DocumentMetadataProjectionMode::MyoxusNative)
    .await
  else {
    return Vec::new();
  };
  let Ok(definitions) = policy_repo.list_metadata_field_definitions().await else {
    return Vec::new();
  };
  document_metadata_badges(&projection, &definitions)
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicWordPageSize {
  width_pt: f32,
  height_pt: f32,
}

#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicWordOutlineEntry {
  title: String,
  level: u8,
  page_index: usize,
}

/// Strictly sanitized anonymous metadata payload (zero comments, revisions,
/// diagnostics, or `.docx` references).
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct PublicWordMetaResponse {
  title: String,
  page_count: usize,
  pages: Vec<PublicWordPageSize>,
  outline: Vec<PublicWordOutlineEntry>,
}

async fn authorize_public_word_doc(
  state: &ApiState,
  workspace_id: &str,
  doc_id: &str,
) -> Result<(PublicService<PgPublicRepository>, Uuid, Uuid, PublicAllow), StatusCode> {
  if !state.config.public_publishing.enabled || !state.config.public_publishing.dynamic_routes_enabled {
    return Err(StatusCode::NOT_FOUND);
  }
  let ws_id = parse_uuid(workspace_id)?;
  let resolved_doc_id = resolve_public_route_doc_id(state, ws_id, doc_id).await?;
  let service = public_service(state)?;
  let allow = service
    .decide_document(ws_id, resolved_doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .allowed()
    .ok_or(StatusCode::NOT_FOUND)?;
  if matches!(
    allow.doc_kind,
    Some(myoxus_domain::entities::DocKind::Overview | myoxus_domain::entities::DocKind::DatabaseRow)
  ) || allow.editor_kind != myoxus_domain::entities::DocEditorKind::WordDocument
    || allow
      .public_mode
      .as_deref()
      .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
  {
    return Err(StatusCode::NOT_FOUND);
  }
  Ok((service, ws_id, resolved_doc_id, allow))
}

async fn capture_public_word_snapshot(
  state: &ApiState,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<
  (
    myoxus_application::word_doc::WordDocPreviewCacheKey,
    myoxus_application::word_doc::WordDocStoredRecord,
    Vec<u8>,
  ),
  StatusCode,
> {
  let wd = state.word_doc_service();
  let record = wd
    .read_record_for_verified_public_doc(workspace_id, doc_id)
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?;
  let yjs_bytes = state
    .doc()
    .load
    .load_full_doc(workspace_id, doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  let content_revision_sha256 = myoxus_application::word_doc::sha256_hex(&yjs_bytes);
  let head_package_sha256_if_unedited = (!record.edited).then(|| hex::encode(record.selected_package.package_sha256));
  let font_catalog_epoch = crate::handlers::docx::compute_word_doc_font_catalog_epoch(state).await;
  let key = myoxus_application::word_doc::WordDocPreviewCacheKey::for_meta(
    workspace_id,
    doc_id,
    &record.title,
    content_revision_sha256,
    head_package_sha256_if_unedited,
    myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
    false,
    None,
    font_catalog_epoch,
  );
  Ok((key, record, yjs_bytes))
}

async fn load_or_render_public_word_meta(
  state: &ApiState,
  service: &PublicService<PgPublicRepository>,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<(std::sync::Arc<myoxus_application::word_doc::WordDocPreviewMeta>, bool), StatusCode> {
  let (key, record, yjs_bytes) = capture_public_word_snapshot(state, workspace_id, doc_id).await?;
  if let Some(cached) = state.word_doc_preview_cache.get_meta(&key) {
    let allow = service
      .decide_document(workspace_id, doc_id)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
      .allowed()
      .filter(|a| {
        a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
          && !a
            .public_mode
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
      })
      .ok_or(StatusCode::NOT_FOUND)?;
    return Ok((cached, allow.noindex));
  }
  let _permit = state
    .word_doc_semaphores
    .public_preview
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
  let state_clone = state.clone();
  let key_clone = key.clone();
  let title = record.title.clone();
  let task = tokio::spawn(async move {
    let _p = _permit;
    let (fonts, all_fonts_ok) = crate::handlers::docx::load_approved_word_doc_font_blobs(&state_clone).await;
    let wd_doc = state_clone
      .word_doc_service()
      .load_word_model_for_verified_public_doc(workspace_id, doc_id, &record, yjs_bytes)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let metrics = tokio::task::spawn_blocking(move || {
      let _ = myoxus_application::word_doc::register_approved_server_fonts(&fonts);
      myoxus_application::word_doc::inspect_layout_metrics(
        &wd_doc,
        myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
        false,
      )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let meta = std::sync::Arc::new(myoxus_application::word_doc::WordDocPreviewMeta::from_layout(
      title, metrics, &key_clone,
    ));
    if all_fonts_ok {
      state_clone.word_doc_preview_cache.insert_meta(key_clone, meta.clone());
    }
    Ok::<_, StatusCode>(meta)
  });
  let meta = tokio::time::timeout(std::time::Duration::from_secs(30), task)
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
  let final_allow = service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .allowed()
    .filter(|a| {
      a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
        && !a
          .public_mode
          .as_deref()
          .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
    })
    .ok_or(StatusCode::NOT_FOUND)?;
  Ok((meta, final_allow.noindex))
}

fn public_binary_headers(
  content_type: &'static str,
  noindex: bool,
  disposition: Option<String>,
) -> axum::http::HeaderMap {
  let mut headers = axum::http::HeaderMap::new();
  headers.insert(header::CONTENT_TYPE, content_type.parse().expect("static header"));
  headers.insert(
    header::CACHE_CONTROL,
    PUBLIC_REVOCABLE_CACHE_CONTROL.parse().expect("static header"),
  );
  headers.insert(
    header::X_CONTENT_TYPE_OPTIONS,
    "nosniff".parse().expect("static header"),
  );
  headers.insert(
    header::HeaderName::from_static("x-robots-tag"),
    if noindex { "noindex,nofollow" } else { "index,follow" }
      .parse()
      .expect("static header"),
  );
  if let Some(disp) = disposition
    && let Ok(val) = disp.parse()
  {
    headers.insert(header::CONTENT_DISPOSITION, val);
  }
  headers
}

/// `GET /public/{workspace_id}/{doc_id}/word-meta`
#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id))]
pub(crate) async fn public_word_meta_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id)): Path<(String, String)>,
) -> Result<Response, StatusCode> {
  let (service, ws_id, resolved_doc_id, _allow) = authorize_public_word_doc(&state, &workspace_id, &doc_id).await?;
  let (meta, noindex) = load_or_render_public_word_meta(&state, &service, ws_id, resolved_doc_id).await?;
  let body = PublicWordMetaResponse {
    title: meta.title.clone(),
    page_count: meta.page_count,
    pages: meta
      .pages
      .iter()
      .map(|p| PublicWordPageSize {
        width_pt: p.width_pt,
        height_pt: p.height_pt,
      })
      .collect(),
    outline: meta
      .outline
      .iter()
      .map(|o| PublicWordOutlineEntry {
        title: o.title.clone(),
        level: o.level,
        page_index: o.page_index,
      })
      .collect(),
  };
  let json = serde_json::to_vec(&body).map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
  Ok((public_binary_headers("application/json", noindex, None), json).into_response())
}

/// `GET /public/{workspace_id}/{doc_id}/word-pages/{page_index}`
#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id, page_index))]
pub(crate) async fn public_word_page_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id, page_index)): Path<(String, String, String)>,
) -> Result<Response, StatusCode> {
  let (service, ws_id, resolved_doc_id, _allow) = authorize_public_word_doc(&state, &workspace_id, &doc_id).await?;
  if page_index.is_empty() || !page_index.bytes().all(|b| b.is_ascii_digit()) {
    return Err(StatusCode::BAD_REQUEST);
  }
  let page_idx = page_index.parse::<usize>().map_err(|_| StatusCode::BAD_REQUEST)?;
  if page_idx >= myoxus_application::word_doc::MAX_LAYOUT_PAGES {
    return Err(StatusCode::NOT_FOUND);
  }
  let (meta_key, record, yjs_bytes) = capture_public_word_snapshot(&state, ws_id, resolved_doc_id).await?;
  let dpi = myoxus_application::word_doc::DEFAULT_PREVIEW_DPI;
  let page_key = meta_key.for_page(page_idx, dpi);
  if let Some(cached_png) = state.word_doc_preview_cache.get_page(&page_key) {
    let final_allow = service
      .decide_document(ws_id, resolved_doc_id)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
      .allowed()
      .filter(|a| {
        a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
          && !a
            .public_mode
            .as_deref()
            .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
      })
      .ok_or(StatusCode::NOT_FOUND)?;
    return Ok(
      (
        public_binary_headers("image/png", final_allow.noindex, None),
        (*cached_png.png_bytes).clone(),
      )
        .into_response(),
    );
  }
  let _permit = state
    .word_doc_semaphores
    .public_preview
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
  let state_clone = state.clone();
  let page_key_clone = page_key.clone();
  let revision_key = meta_key.revision_key();
  let task = tokio::spawn(async move {
    let _p = _permit;
    let (fonts, all_fonts_ok) = crate::handlers::docx::load_approved_word_doc_font_blobs(&state_clone).await;
    let wd_doc = state_clone
      .word_doc_service()
      .load_word_model_for_verified_public_doc(ws_id, resolved_doc_id, &record, yjs_bytes)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let rendered = tokio::task::spawn_blocking(move || {
      let _ = myoxus_application::word_doc::register_approved_server_fonts(&fonts);
      myoxus_application::word_doc::render_page_png(
        &wd_doc,
        page_idx,
        &myoxus_application::word_doc::WordDocPreviewOptions {
          markup_mode: myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
          show_comments: false,
          dpi,
          dark_mode: false,
        },
      )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|err| match err {
      myoxus_application::word_doc::WordDocLayoutError::PageOutOfBounds { .. } => StatusCode::NOT_FOUND,
      _ => StatusCode::INTERNAL_SERVER_ERROR,
    })?;
    let png_bytes = rendered.png_bytes;
    if all_fonts_ok {
      state_clone.word_doc_preview_cache.insert_page(
        page_key_clone,
        std::sync::Arc::new(myoxus_application::word_doc::WordDocRenderedPagePng {
          png_bytes: std::sync::Arc::new(png_bytes.clone()),
          width_px: rendered.width_px,
          height_px: rendered.height_px,
          page_index: page_idx,
          revision_key,
        }),
      );
    }
    Ok::<_, StatusCode>(png_bytes)
  });
  let png_bytes = tokio::time::timeout(std::time::Duration::from_secs(30), task)
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
  let final_allow = service
    .decide_document(ws_id, resolved_doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .allowed()
    .filter(|a| {
      a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
        && !a
          .public_mode
          .as_deref()
          .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
    })
    .ok_or(StatusCode::NOT_FOUND)?;
  Ok((public_binary_headers("image/png", final_allow.noindex, None), png_bytes).into_response())
}

/// `GET /public/{workspace_id}/{doc_id}/export/pdf` (strictly `NoMarkup`, zero comments,
/// ZERO public `.docx` route).
#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id))]
pub(crate) async fn public_word_pdf_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id)): Path<(String, String)>,
) -> Result<Response, StatusCode> {
  let (service, ws_id, resolved_doc_id, _allow) = authorize_public_word_doc(&state, &workspace_id, &doc_id).await?;
  let (_key, record, yjs_bytes) = capture_public_word_snapshot(&state, ws_id, resolved_doc_id).await?;
  let _permit = state
    .word_doc_semaphores
    .public_export
    .clone()
    .try_acquire_owned()
    .map_err(|_| StatusCode::TOO_MANY_REQUESTS)?;
  let state_clone = state.clone();
  let title = record.title.clone();
  let title_for_pdf = title.clone();
  let task = tokio::spawn(async move {
    let _p = _permit;
    let (fonts, _all_fonts_ok) = crate::handlers::docx::load_approved_word_doc_font_blobs(&state_clone).await;
    let wd_doc = state_clone
      .word_doc_service()
      .load_word_model_for_verified_public_doc(ws_id, resolved_doc_id, &record, yjs_bytes)
      .await
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    let pdf_bytes = tokio::task::spawn_blocking(move || {
      let _ = myoxus_application::word_doc::register_approved_server_fonts(&fonts);
      myoxus_application::word_doc::export_pdf_bytes(
        &wd_doc,
        &myoxus_application::word_doc::WordDocPdfOptions {
          markup_mode: myoxus_domain::word_doc::WordDocMarkupViewMode::NoMarkup,
          show_comments: false,
          title: Some(title_for_pdf),
          author: None,
          tagged: true,
        },
      )
    })
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?;
    Ok::<_, StatusCode>(pdf_bytes)
  });
  let pdf_bytes = tokio::time::timeout(std::time::Duration::from_secs(60), task)
    .await
    .map_err(|_| StatusCode::GATEWAY_TIMEOUT)?
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)??;
  let final_allow = service
    .decide_document(ws_id, resolved_doc_id)
    .await
    .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
    .allowed()
    .filter(|a| {
      a.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
        && !a
          .public_mode
          .as_deref()
          .is_some_and(|m| m.eq_ignore_ascii_case("edgeless"))
    })
    .ok_or(StatusCode::NOT_FOUND)?;
  let disp = crate::handlers::docx::office_content_disposition(&title, "pdf");
  Ok(
    (
      public_binary_headers("application/pdf", final_allow.noindex, Some(disp)),
      pdf_bytes,
    )
      .into_response(),
  )
}

struct LoadedPublicDocument {
  ir: PublicDocIr,
  allow: PublicAllow,
}

/// Introductions use the same native body, current document ACL and media
/// manifest as standalone public documents; overview bindings grant no access.
async fn load_public_document(
  state: &ApiState,
  service: &PublicService<PgPublicRepository>,
  workspace_id: Uuid,
  doc_id: Uuid,
) -> Result<LoadedPublicDocument, StatusCode> {
  let doc = state
    .doc()
    .load_full_doc_with_meta(workspace_id, doc_id)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public doc load failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?;
  if !doc.exists {
    return Err(StatusCode::NOT_FOUND);
  }
  let allow = service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public doc ACL failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .allowed()
    .ok_or(StatusCode::NOT_FOUND)?;
  let public_mode = allow.public_mode.as_deref().unwrap_or("Page");
  let fallback_title = allow.title.as_deref().unwrap_or("Untitled public document");
  myoxus_application::document_fields::validate_snapshot(&doc.payload).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let fields = yjs::document_field::content::inspect(&doc.payload).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let field_context = if fields.is_empty() {
    None
  } else {
    Some(
      state
        .document_field_resolver()
        .await
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
        .resolve_authorized(
          workspace_id,
          doc_id,
          myoxus_application::doc::canonical_yjs_revision(&doc.payload).map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
          &fields.into_iter().map(|field| field.run.descriptor).collect::<Vec<_>>(),
          None,
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    )
  };
  let projected = field_context
    .as_ref()
    .map(|context| myoxus_application::document_fields::output::current_snapshot(&doc.payload, context))
    .transpose()
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let source = projected.as_deref().unwrap_or(&doc.payload);
  let directory_payload = if yjs::document_index::inspect(source)
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
    .is_empty()
  {
    None
  } else {
    Some(
      state
        .workspace_overview_service()
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
        .public_directory_snapshot(
          service,
          source,
          workspace_id,
          doc_id,
          &state.config.server.origin,
          &state.config.i18n.default_locale,
        )
        .await
        .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?,
    )
  };
  let source = directory_payload.as_deref().unwrap_or(source);
  let embed_output = state
    .prepare_document_embeds(
      source,
      workspace_id,
      doc_id,
      None,
      None,
      Some(&state.config.i18n.default_locale),
    )
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let embed_payload = embed_output
    .as_ref()
    .map(|prepared| prepared.apply(source, workspace_id, doc_id))
    .transpose()
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
  let mut ir = document_from_yjs(
    workspace_id,
    doc_id,
    fallback_title,
    public_mode,
    embed_payload.as_deref().unwrap_or(source),
  )
  .map_err(|err| {
    warn!(%workspace_id, %doc_id, error = %err, outcome = "error", "public doc IR extraction failed");
    StatusCode::INTERNAL_SERVER_ERROR
  })?;
  if let Some(prepared) = &embed_output {
    for source in prepared.image_sources() {
      apply_public_asset_url(&mut ir, source, source);
    }
  }
  let metadata_projection = if let Some(metadata) = field_context.as_ref().and_then(|context| context.metadata()) {
    metadata.clone()
  } else {
    state
      .document_metadata_service()
      .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
      .get_projection(doc_id, workspace_id, DocumentMetadataProjectionMode::MyoxusNative)
      .await
      .map_err(|err| {
        warn!(%workspace_id, %doc_id, error = %err, "public document metadata projection failed");
        StatusCode::INTERNAL_SERVER_ERROR
      })?
  };
  let metadata_definitions = state
    .document_metadata_policy_repo()
    .ok_or(StatusCode::SERVICE_UNAVAILABLE)?
    .list_metadata_field_definitions()
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, "public document metadata definitions failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?;
  ir.document.metadata_badges = document_metadata_badges(&metadata_projection, &metadata_definitions);
  materialize_public_assets(state, service, workspace_id, doc_id, &mut ir).await?;
  Ok(LoadedPublicDocument { ir, allow })
}

async fn materialize_public_assets(
  state: &ApiState,
  service: &PublicService<PgPublicRepository>,
  workspace_id: Uuid,
  doc_id: Uuid,
  ir: &mut myoxus_public_render::PublicDocIr,
) -> Result<(), StatusCode> {
  let mut manifest = Vec::new();
  for candidate in resolve_asset_candidates(ir) {
    let metadata = state
      .blob()
      .get_blob_metadata(workspace_id, &candidate.blob_key)
      .await
      .map_err(|err| {
        warn!(
          %workspace_id,
          %doc_id,
          blob_key = %candidate.blob_key,
          error = %err,
          "public asset metadata lookup failed"
        );
        StatusCode::INTERNAL_SERVER_ERROR
      })?;
    let Some(metadata) = metadata else {
      warn!(%workspace_id, %doc_id, blob_key = %candidate.blob_key, "public asset referenced but not found");
      continue;
    };
    let public_url = format!(
      "/public-assets/{workspace_id}/{doc_id}/{}/{}",
      candidate.asset_hash, candidate.filename
    );
    apply_public_asset_url(ir, &candidate.blob_key, &public_url);
    manifest.push(asset_manifest_entry(
      workspace_id,
      doc_id,
      candidate.asset_hash,
      candidate.filename,
      candidate.blob_key,
      metadata.mime,
      metadata.size as i64,
      Some(metadata.updated_at),
    ));
  }
  service
    .replace_asset_manifest(workspace_id, doc_id, &manifest)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, "public asset manifest write failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?;
  Ok(())
}

#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id, asset_hash = %asset_hash))]
pub(crate) async fn public_asset_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id, asset_hash, filename)): Path<(String, String, String, String)>,
) -> Result<Response, StatusCode> {
  if !state.config.public_publishing.enabled || !state.config.public_publishing.dynamic_routes_enabled {
    return Err(StatusCode::NOT_FOUND);
  }
  let workspace_id = parse_uuid(&workspace_id)?;
  // Asset manifests own the internal document ID, independently of the public external route key.
  let doc_id = parse_uuid(&doc_id)?;
  let service = public_service(&state)?;
  if service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, error = %err, "public asset ACL failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .allowed()
    .is_none()
  {
    return Err(StatusCode::NOT_FOUND);
  }
  let asset = service
    .get_asset(workspace_id, doc_id, &asset_hash, &filename)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, %asset_hash, %filename, error = %err, "public asset manifest lookup failed");
      StatusCode::INTERNAL_SERVER_ERROR
    })?
    .ok_or(StatusCode::NOT_FOUND)?;
  let blob = state
    .blob()
    .get_blob(workspace_id, &asset.blob_key)
    .await
    .map_err(|err| {
      warn!(%workspace_id, %doc_id, blob_key = %asset.blob_key, error = %err, "public asset blob read failed");
      StatusCode::NOT_FOUND
    })?;
  let mut response = blob.data.to_vec().into_response();
  let safe_filename: String = asset
    .filename
    .chars()
    .map(|c| {
      if c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_') {
        c
      } else {
        '_'
      }
    })
    .collect();
  let safe_filename = if safe_filename.is_empty() {
    "asset".to_string()
  } else {
    safe_filename
  };
  crate::handlers::blob::secure_download_headers(response.headers_mut(), &asset.content_type, &safe_filename)?;
  response.headers_mut().insert(
    header::CONTENT_TYPE,
    asset
      .content_type
      .parse()
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  response.headers_mut().insert(
    header::CACHE_CONTROL,
    asset
      .cache_control
      .parse()
      .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?,
  );
  Ok(response)
}

#[instrument(skip_all, fields(workspace_id = %workspace_id, doc_id = %doc_id, route = "/share/{workspace_id}/{doc_id}"))]
pub(crate) async fn legacy_share_redirect_handler(
  State(state): State<ApiState>,
  Path((workspace_id, doc_id)): Path<(String, String)>,
) -> Result<Response, StatusCode> {
  let workspace_id = parse_uuid(&workspace_id)?;
  let route_doc_id = doc_id;
  let doc_id = resolve_public_route_doc_id(&state, workspace_id, &route_doc_id).await?;
  let service = public_service(&state)?;
  let allow = service
    .decide_document(workspace_id, doc_id)
    .await
    .map_err(|_| StatusCode::NOT_FOUND)?
    .allowed()
    .ok_or(StatusCode::NOT_FOUND)?;
  if matches!(
    allow.doc_kind,
    Some(myoxus_domain::entities::DocKind::Overview | myoxus_domain::entities::DocKind::DatabaseRow)
  ) || allow.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook
    || (allow.editor_kind == myoxus_domain::entities::DocEditorKind::WordDocument
      && allow
        .public_mode
        .as_deref()
        .is_some_and(|m| m.eq_ignore_ascii_case("edgeless")))
  {
    return Err(StatusCode::NOT_FOUND);
  }
  debug!(
    %workspace_id,
    %doc_id,
    public_mode = ?allow.public_mode,
    outcome = "redirect",
    "legacy share route redirected to public route"
  );
  Ok(Redirect::temporary(&public_document_path(workspace_id, &route_doc_id)).into_response())
}

#[allow(dead_code)]
fn _header_map_does_not_log_sensitive_headers(_: &HeaderMap) {}
