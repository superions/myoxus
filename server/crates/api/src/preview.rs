// SPDX-License-Identifier: AGPL-3.0-or-later
//! Request-scoped admission, resource preparation and caching for Page previews.

use std::{
  collections::BTreeSet,
  sync::Arc,
  time::{Duration, Instant},
};

use moka::future::Cache;
use myoxus_application::doc::{
  DocPreviewSourceIdentity, DocumentPreviewSourceService, PersistedPreviewExcerpt, PreviewSourceError,
  PreviewSourceRequest, asset_revision,
};
use myoxus_public_render::{
  PREVIEW_EXCERPT_VERSION, PreparedPreviewContext, PreviewExcerptDocument, PreviewFont, PreviewOutput,
  PreviewOutputFormat, PreviewPolicy, PreviewProjectionLimits, PreviewTheme, build_preview_excerpt,
  excerpt_requires_svg_context, render_page_preview_pair,
};
use sha2::{Digest, Sha256};
use tokio::sync::Semaphore;
use uuid::Uuid;

use crate::{config::PreviewConfig, state::ApiState};

// Invalidate prior artifacts when the renderer stack or resource policy changes.
pub const PREVIEW_RENDERER_VERSION: &str = "myoxus-page-preview-v9";

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum CachedPreviewFormat {
  Svg,
  Png,
}

#[derive(Debug, Clone, Copy)]
pub enum PreviewColorScheme {
  Light,
  Dark,
}

impl From<CachedPreviewFormat> for PreviewOutputFormat {
  fn from(value: CachedPreviewFormat) -> Self {
    match value {
      CachedPreviewFormat::Svg => Self::Svg,
      CachedPreviewFormat::Png => Self::Png,
    }
  }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct PreviewCacheKey {
  /// Locale, timezone, date format, time format. Same-presentation actors share
  /// artifacts; profile/reference facts are separately revalidated at delivery.
  pub field_format: [String; 4],
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub revision: i64,
  pub metadata_revision: i64,
  pub title: String,
  pub public_mode: String,
  pub theme_revision: String,
  pub policy_revision: String,
  pub format: CachedPreviewFormat,
}

#[derive(Debug, Clone)]
pub struct CachedPreview {
  /// Only descriptors admitted into the original bounded excerpt, for final
  /// freshness validation. No additional native source traversal on delivery.
  pub fields: Vec<yjs::document_field::DocumentField>,
  pub field_freshness: Option<myoxus_application::document_fields::context::FieldFreshness>,
  pub output: PreviewOutput,
  /// Includes absent/incomplete images so upload completion invalidates warm output.
  pub asset_revisions: Vec<(String, Option<String>)>,
  /// Representation digest is computed once, alongside the encoded artifact.
  pub etag: String,
  pub empty: bool,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct ExcerptCacheKey {
  /// Only present for documents whose bounded excerpt contains dynamic
  /// `DocumentField`s; ordinary documents share one actor-neutral entry.
  pub field_format: Option<[String; 4]>,
  pub workspace_id: Uuid,
  pub doc_id: Uuid,
  pub revision: i64,
  pub metadata_revision: i64,
  pub title: String,
  pub public_mode: String,
  pub policy_revision: String,
}

#[derive(Debug, Clone)]
pub struct CachedExcerpt {
  pub excerpt: PreviewExcerptDocument,
  pub fields: Vec<yjs::document_field::DocumentField>,
  pub field_freshness: Option<myoxus_application::document_fields::context::FieldFreshness>,
  pub asset_revisions: Vec<(String, Option<String>)>,
  pub empty: bool,
  pub weight_bytes: u64,
  /// True when the excerpt incorporates live actor-authorized spreadsheet or
  /// embedded calculation-table projections that must never be shared or persisted.
  pub has_private_embeds: bool,
}

#[derive(Debug, Clone)]
enum ExcerptCoalesceError {
  Operation(PreviewOperationError),
  Dynamic(Arc<CachedExcerpt>),
  PrivateEmbeds(Uuid, Arc<CachedExcerpt>),
}

#[derive(Clone)]
pub struct PreviewRuntime {
  pub output: Cache<PreviewCacheKey, Arc<CachedPreview>>,
  excerpt_output: Cache<ExcerptCacheKey, Arc<CachedExcerpt>>,
  dynamic_field_docs: Cache<(Uuid, Uuid, i64), ()>,
  private_embed_docs: Cache<(Uuid, Uuid, i64), ()>,
  failures: Cache<PreviewCacheKey, PreviewOperationError>,
  prepared_fonts: Cache<String, Arc<PreparedContextEntry>>,
  request_admission: Arc<Semaphore>,
  global_render_admission: Arc<Semaphore>,
  actor_render_admission: Cache<Uuid, Arc<Semaphore>>,
  max_active_renders_per_actor: usize,
}

impl PreviewRuntime {
  pub fn new(config: &PreviewConfig) -> Self {
    let output_entries = config.output_cache_max_entries;
    let minimum_output_weight = config.output_cache_max_bytes.div_ceil(output_entries.max(1));
    let output = Cache::builder()
      .max_capacity(config.output_cache_max_bytes)
      .weigher(move |key: &PreviewCacheKey, value: &Arc<CachedPreview>| {
        let identity_bytes = key
          .title
          .len()
          .saturating_add(key.public_mode.len())
          .saturating_add(key.theme_revision.len())
          .saturating_add(key.policy_revision.len())
          .saturating_add(key.field_format.iter().map(String::len).sum::<usize>())
          .saturating_add(serde_json::to_vec(&value.fields).map_or(0, |fields| fields.len()))
          .saturating_add(
            value
              .asset_revisions
              .iter()
              .map(|(source, revision)| source.len().saturating_add(revision.as_ref().map_or(0, String::len)))
              .sum(),
          );
        let weight = (value.output.bytes.len() as u64)
          .saturating_add(identity_bytes as u64)
          .saturating_add(value.etag.len() as u64)
          .max(minimum_output_weight);
        u32::try_from(weight).unwrap_or(u32::MAX)
      })
      .time_to_live(Duration::from_secs(config.output_cache_ttl_seconds))
      .build();
    let excerpt_max_entries = (output_entries.max(1)).saturating_mul(4);
    let minimum_excerpt_weight = config.output_cache_max_bytes.div_ceil(excerpt_max_entries);
    let excerpt_output = Cache::builder()
      .max_capacity(config.output_cache_max_bytes)
      .weigher(move |_key: &ExcerptCacheKey, value: &Arc<CachedExcerpt>| {
        u32::try_from(value.weight_bytes.max(minimum_excerpt_weight)).unwrap_or(u32::MAX)
      })
      .time_to_idle(Duration::from_secs(config.output_cache_ttl_seconds.max(1_800)))
      .build();
    let dynamic_field_docs = Cache::builder()
      .max_capacity(excerpt_max_entries)
      .time_to_idle(Duration::from_secs(config.output_cache_ttl_seconds.max(1_800)))
      .build();
    let private_embed_docs = Cache::builder()
      .max_capacity(excerpt_max_entries)
      .time_to_idle(Duration::from_secs(config.output_cache_ttl_seconds.max(1_800)))
      .build();
    let minimum_font_weight = config
      .prepared_font_cache_max_bytes
      .div_ceil(config.prepared_font_cache_max_entries.max(1));
    let prepared_fonts = Cache::builder()
      .max_capacity(config.prepared_font_cache_max_bytes)
      .weigher(move |_key: &String, value: &Arc<PreparedContextEntry>| {
        u32::try_from(value.weight_bytes.max(minimum_font_weight)).unwrap_or(u32::MAX)
      })
      .time_to_live(Duration::from_secs(config.prepared_font_cache_ttl_seconds))
      .build();
    let failures = Cache::builder()
      .max_capacity(output_entries.max(1))
      .time_to_live(Duration::from_secs(config.failure_expiry_seconds))
      .build();
    Self {
      output,
      excerpt_output,
      dynamic_field_docs,
      private_embed_docs,
      failures,
      prepared_fonts,
      request_admission: Arc::new(Semaphore::new(config.max_in_flight_requests)),
      global_render_admission: Arc::new(Semaphore::new(config.max_active_global_renders)),
      actor_render_admission: Cache::builder()
        .max_capacity(output_entries.max(1))
        .time_to_idle(Duration::from_secs(config.output_cache_ttl_seconds))
        .build(),
      max_active_renders_per_actor: config.max_active_renders_per_actor,
    }
  }

  pub fn try_admit_request(&self) -> Result<tokio::sync::OwnedSemaphorePermit, PreviewOperationError> {
    self
      .request_admission
      .clone()
      .try_acquire_owned()
      .map_err(|_| PreviewOperationError::Busy)
  }

  async fn render_permits(
    &self,
    actor_id: Uuid,
  ) -> Result<(tokio::sync::OwnedSemaphorePermit, tokio::sync::OwnedSemaphorePermit), PreviewOperationError> {
    let global = self
      .global_render_admission
      .clone()
      .try_acquire_owned()
      .map_err(|_| PreviewOperationError::Busy)?;
    let actor = self
      .actor_render_admission
      .get_with(actor_id, async {
        Arc::new(Semaphore::new(self.max_active_renders_per_actor))
      })
      .await
      .try_acquire_owned()
      .map_err(|_| PreviewOperationError::Busy)?;
    Ok((global, actor))
  }

  /// Acquire per-actor and global render permits for cold excerpt misses with a
  /// bounded wait so one user's 64-doc batch queues cleanly at
  /// `max_active_renders_per_actor` without starving the shared Yjs
  /// `decoder_semaphore` used by live document sync.
  async fn acquire_excerpt_render_permits(
    &self,
    actor_id: Uuid,
    wait_timeout: Duration,
  ) -> Result<(tokio::sync::OwnedSemaphorePermit, tokio::sync::OwnedSemaphorePermit), PreviewOperationError> {
    let actor_semaphore = self
      .actor_render_admission
      .get_with(actor_id, async {
        Arc::new(Semaphore::new(self.max_active_renders_per_actor))
      })
      .await;
    let deadline = tokio::time::Instant::now() + wait_timeout;
    let actor = tokio::time::timeout_at(deadline, actor_semaphore.acquire_owned())
      .await
      .map_err(|_| PreviewOperationError::Busy)?
      .map_err(|_| PreviewOperationError::Busy)?;
    let global = tokio::time::timeout_at(deadline, self.global_render_admission.clone().acquire_owned())
      .await
      .map_err(|_| PreviewOperationError::Busy)?
      .map_err(|_| PreviewOperationError::Busy)?;
    Ok((global, actor))
  }

  async fn prepared_context(
    &self,
    state: &ApiState,
    resources: ThemeDefinition,
    policy: &PreviewPolicy,
  ) -> Result<(String, Arc<PreparedPreviewContext>), PreviewOperationError> {
    let revision = resources.revision.clone();
    let cache_key = format!("{}:{}", revision, policy.max_font_bytes);
    let blob_store = state.pdf_blob_store();
    let max_font_bytes = policy.max_font_bytes;
    let context = self
      .prepared_fonts
      .try_get_with(cache_key, async move {
        let mut fonts = Vec::new();
        let mut weight_bytes = 0u64;
        for asset in resources.font_assets {
          let bytes = load_font_bytes(blob_store.as_ref(), &asset).await?;
          weight_bytes = weight_bytes.saturating_add(bytes.len() as u64);
          if weight_bytes > max_font_bytes as u64 {
            return Err(PreviewOperationError::Limit);
          }
          fonts.push(PreviewFont { bytes });
        }
        PreparedPreviewContext::prepare(resources.revision, resources.theme, fonts, policy)
          .map(|context| Arc::new(PreparedContextEntry { context, weight_bytes }))
          .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))
      })
      .await
      .map_err(|error| (*error).clone())?;
    Ok((revision, Arc::new(context.context.clone())))
  }

  /// Reuse revision-keyed theme/font materialization for full document figures;
  /// the format adapter owns its figure admission and complete-page capture.
  pub(crate) async fn document_figure_context(
    &self,
    state: &ApiState,
    workspace: Uuid,
  ) -> Result<(Arc<PreparedPreviewContext>, PreviewPolicy), PreviewOperationError> {
    let policy = preview_policy(&state.config.preview);
    let theme = resolve_theme_definition(state, workspace, Some(PreviewColorScheme::Light)).await?;
    let (_, context) = self.prepared_context(state, theme, &policy).await?;
    Ok((context, policy))
  }

  #[allow(clippy::too_many_arguments)]
  pub async fn render(
    &self,
    actor_id: Uuid,
    state: ApiState,
    workspace_id: Uuid,
    doc_id: Uuid,
    identity: DocPreviewSourceIdentity,
    config: PreviewConfig,
    format: CachedPreviewFormat,
    color_scheme: Option<PreviewColorScheme>,
  ) -> Result<(Arc<CachedPreview>, bool, PreviewCacheKey), PreviewOperationError> {
    let policy = preview_policy(&config);
    let theme = resolve_theme_definition(&state, workspace_id, color_scheme).await?;
    let preferences = state
      .auth()
      .get_user_preferences(actor_id)
      .await
      .map_err(|_| PreviewOperationError::Unavailable("preview formatting unavailable".into()))?
      .values
      .resolve(&state.user_preference_defaults().await);
    let key = PreviewCacheKey {
      field_format: [
        preferences.locale,
        preferences.timezone,
        preferences.date_format,
        preferences.time_format,
      ],
      workspace_id,
      doc_id,
      revision: identity.revision,
      metadata_revision: identity.metadata_revision,
      title: identity.title.clone(),
      public_mode: identity.public_mode.clone(),
      theme_revision: theme.revision.clone(),
      policy_revision: preview_policy_revision(&config),
      format,
    };
    let runtime = self.clone();
    let render_state = state.clone();
    if let Some(failure) = self.failures.get(&key).await {
      return Err(failure);
    }
    if let Some(result) = self.output.get(&key).await {
      self.validate_cached_assets(&state, workspace_id, &key, &result).await?;
      self.validate_cached_fields(&state, &key, &result, actor_id).await?;
      return Ok((result, true, key));
    }
    let result = self
      .output
      .entry(key.clone())
      .or_try_insert_with(async move {
        let operation_started = Instant::now();
        let (global_permit, actor_permit) = runtime.render_permits(actor_id).await?;
        let admitted_at = Instant::now();
        let (_theme_revision, context) = runtime.prepared_context(&render_state, theme, &policy).await?;
        let prepared_at = Instant::now();
        let service = DocumentPreviewSourceService::new(render_state.doc().load.clone(), render_state.blob_service())
          .with_field_source(Arc::new(render_state.clone()), actor_id);
        let source = service
          .prepare(PreviewSourceRequest {
            workspace_id,
            doc_id,
            identity,
            limits: policy.projection,
            max_media_bytes: policy.max_media_bytes,
            max_svg_input_bytes: policy.max_svg_input_bytes,
          })
          .await
          .map_err(PreviewOperationError::from)?;
        let source_prepared_at = Instant::now();
        let asset_revisions = myoxus_public_render::resolve_asset_candidates(&source.ir)
          .into_iter()
          .map(|candidate| {
            let revision = source
              .assets
              .iter()
              .find(|asset| asset.source == candidate.blob_key)
              .map(|asset| asset.revision.clone());
            (candidate.blob_key, revision)
          })
          .collect();
        let empty = source.empty;
        let fields = source.fields.clone();
        let field_freshness = source.field_freshness.clone();
        let include_png = format == CachedPreviewFormat::Png;
        let mut render = tokio::task::spawn_blocking(move || {
          let _permits = (global_permit, actor_permit);
          render_page_preview_pair(&source.ir, &source.assets, &context, &policy, include_png)
        });
        let pair = match tokio::time::timeout(Duration::from_millis(config.render_timeout_ms), &mut render).await {
          Ok(result) => result,
          Err(_) => {
            // `spawn_blocking` cannot be cancelled once running. Keep this
            // cache key and its permits occupied until CPU work really ends,
            // preventing a timed-out request from spawning replacement work.
            let _ = render.await;
            return Err(PreviewOperationError::Timeout);
          }
        }
        .map_err(|_| PreviewOperationError::Unavailable("preview render worker failed".to_string()))?
        .map_err(|error| PreviewOperationError::from_render(&error))?;
        let output = match format {
          CachedPreviewFormat::Svg => pair.svg,
          CachedPreviewFormat::Png => pair.png.ok_or(PreviewOperationError::Limit)?,
        };
        tracing::debug!(
          %workspace_id,
          %doc_id,
          ?format,
          admission_wait_ms = admitted_at.duration_since(operation_started).as_millis() as u64,
          resource_prepare_ms = prepared_at.duration_since(admitted_at).as_millis() as u64,
          source_prepare_ms = source_prepared_at.duration_since(prepared_at).as_millis() as u64,
          render_ms = source_prepared_at.elapsed().as_millis() as u64,
          output_bytes = output.bytes.len(),
          "generated private document preview"
        );
        // Transport compression may change encoded bytes; GET revalidation
        // compares the underlying representation across content codings.
        let etag = format!("W/\"{}\"", hex::encode(Sha256::digest(&output.bytes)));
        Ok(Arc::new(CachedPreview {
          fields,
          field_freshness,
          etag,
          output,
          asset_revisions,
          empty,
        }))
      })
      .await;
    let (result, cache_hit) = match result {
      Ok(entry) => {
        let cache_hit = !entry.is_fresh();
        (entry.into_value(), cache_hit)
      }
      Err(error) => {
        let error = (*error).clone();
        // Admission pressure belongs to the current actor/request, not to the
        // document cache key. Caching it defeats Retry-After even after permits
        // are free, and can deny another authorized actor the same document.
        // Likewise, unavailable field facts can recover without a content write.
        if !matches!(
          error,
          PreviewOperationError::Stale | PreviewOperationError::Busy | PreviewOperationError::Unavailable(_)
        ) {
          self.failures.insert(key.clone(), error.clone()).await;
        }
        return Err(error);
      }
    };
    self.validate_cached_assets(&state, workspace_id, &key, &result).await?;
    self.validate_cached_fields(&state, &key, &result, actor_id).await?;
    Ok((result, cache_hit, key))
  }

  /// Revalidate every mutable resource after the final ACL/source check and as
  /// close as possible to response delivery. This prevents a cached image or
  /// prepared theme that changed during the last authorization read from being
  /// served as current.
  pub async fn validate_delivery(
    &self,
    state: &ApiState,
    workspace_id: Uuid,
    key: &PreviewCacheKey,
    result: &CachedPreview,
    actor_id: Uuid,
    color_scheme: Option<PreviewColorScheme>,
  ) -> Result<(), PreviewOperationError> {
    self.validate_cached_assets(state, workspace_id, key, result).await?;
    self.validate_cached_fields(state, key, result, actor_id).await?;
    let theme = resolve_theme_definition(state, workspace_id, color_scheme).await?;
    if theme.revision != key.theme_revision {
      self.output.invalidate(key).await;
      return Err(PreviewOperationError::Stale);
    }
    Ok(())
  }

  async fn validate_cached_fields(
    &self,
    state: &ApiState,
    key: &PreviewCacheKey,
    result: &CachedPreview,
    actor_id: Uuid,
  ) -> Result<(), PreviewOperationError> {
    if !result.fields.is_empty() {
      use myoxus_application::document_fields::context::DocumentFieldContextSource;
      let context = state
        .resolve_authorized(
          key.workspace_id,
          key.doc_id,
          key.revision.to_string(),
          &result.fields,
          Some(actor_id),
        )
        .await
        .map_err(|_| PreviewOperationError::Unavailable("field context unavailable".into()))?;
      if result.field_freshness.as_ref() != Some(context.freshness()) {
        self.output.invalidate(key).await;
        return Err(PreviewOperationError::Stale);
      }
    }
    Ok(())
  }

  async fn validate_cached_assets(
    &self,
    state: &ApiState,
    workspace_id: Uuid,
    key: &PreviewCacheKey,
    result: &CachedPreview,
  ) -> Result<(), PreviewOperationError> {
    if !validate_asset_revisions_current(state, workspace_id, &result.asset_revisions).await? {
      self.output.invalidate(key).await;
      return Err(PreviewOperationError::Stale);
    }
    Ok(())
  }

  /// Resolve a compact, theme-independent structured preview excerpt for one
  /// already-authorized Page document using L1 RAM -> L2 persisted Postgres ->
  /// single-pass Yjs projection with request coalescing.
  #[allow(clippy::too_many_arguments)]
  pub async fn resolve_excerpt(
    &self,
    actor_id: Uuid,
    state: ApiState,
    workspace_id: Uuid,
    doc_id: Uuid,
    identity: DocPreviewSourceIdentity,
    persisted: Option<PersistedPreviewExcerpt>,
    config: &PreviewConfig,
    policy_revision: &str,
  ) -> Result<(Arc<CachedExcerpt>, &'static str), PreviewOperationError> {
    if !identity.public_mode.eq_ignore_ascii_case("page") {
      return Err(PreviewOperationError::Unsupported);
    }
    let neutral_key = ExcerptCacheKey {
      field_format: None,
      workspace_id,
      doc_id,
      revision: identity.revision,
      metadata_revision: identity.metadata_revision,
      title: identity.title.clone(),
      public_mode: identity.public_mode.clone(),
      policy_revision: policy_revision.to_string(),
    };

    // Fast path for documents with live spreadsheet / embedded calc-table
    // projections: always evaluate per actor without consulting or writing
    // shared RAM/DB caches.
    if self
      .private_embed_docs
      .get(&(workspace_id, doc_id, identity.revision))
      .await
      .is_some()
    {
      let built = self
        .build_excerpt_miss(actor_id, state, workspace_id, doc_id, identity, config, policy_revision)
        .await?;
      return Ok((built, "miss"));
    }

    // Fast path for known dynamic-field documents: check actor-formatted L1 cache.
    if self
      .dynamic_field_docs
      .get(&(workspace_id, doc_id, identity.revision))
      .await
      .is_some()
    {
      let actor_format = resolve_actor_field_format(&state, actor_id).await?;
      let actor_key = ExcerptCacheKey {
        field_format: Some(actor_format),
        ..neutral_key.clone()
      };
      if let Some(cached) = self.excerpt_output.get(&actor_key).await {
        let assets_ok = validate_asset_revisions_current(&state, workspace_id, &cached.asset_revisions).await?;
        let fields_ok = assets_ok
          && validate_excerpt_fields_current(&state, workspace_id, doc_id, identity.revision, &cached, actor_id)
            .await?;
        if fields_ok {
          return Ok((cached, "ram"));
        }
        self.excerpt_output.invalidate(&actor_key).await;
      }
      let built = self
        .build_excerpt_miss(
          actor_id,
          state.clone(),
          workspace_id,
          doc_id,
          identity,
          config,
          policy_revision,
        )
        .await?;
      if built.has_private_embeds {
        self
          .private_embed_docs
          .insert((workspace_id, doc_id, neutral_key.revision), ())
          .await;
      } else if built.fields.is_empty() {
        self.excerpt_output.insert(neutral_key, Arc::clone(&built)).await;
      } else {
        self.excerpt_output.insert(actor_key, Arc::clone(&built)).await;
      }
      return Ok((built, "miss"));
    }

    // Fast path L1 RAM hit (actor-neutral, zero DB queries for text-only docs).
    if let Some(cached) = self.excerpt_output.get(&neutral_key).await {
      if validate_asset_revisions_current(&state, workspace_id, &cached.asset_revisions).await? {
        return Ok((cached, "ram"));
      }
      self.excerpt_output.invalidate(&neutral_key).await;
    }

    // Fast path L2 persisted PostgreSQL hit (already fetched in the batch JOIN).
    if let Some(record) = persisted
      && record.revision == identity.revision
      && record.metadata_revision == identity.metadata_revision
      && record.title == identity.title
      && record.public_mode == identity.public_mode
      && record.excerpt_version == PREVIEW_EXCERPT_VERSION
      && record.policy_revision == policy_revision
      && let Ok(excerpt) = serde_json::from_value::<PreviewExcerptDocument>(record.payload)
      && validate_asset_revisions_current(&state, workspace_id, &record.asset_revisions).await?
    {
      let weight_bytes = serde_json::to_vec(&excerpt).map_or(256, |b| b.len() as u64);
      let cached = Arc::new(CachedExcerpt {
        excerpt,
        fields: Vec::new(),
        field_freshness: None,
        asset_revisions: record.asset_revisions,
        empty: record.empty,
        weight_bytes,
        has_private_embeds: false,
      });
      self.excerpt_output.insert(neutral_key, Arc::clone(&cached)).await;
      return Ok((cached, "db"));
    }

    // Cold miss: coalesce concurrent requests for the same actor-neutral key.
    let runtime = self.clone();
    let miss_state = state.clone();
    let miss_identity = identity.clone();
    let miss_config = config.clone();
    let miss_policy_rev = policy_revision.to_string();
    let coalesced = self
      .excerpt_output
      .try_get_with(neutral_key.clone(), async move {
        let built = runtime
          .build_excerpt_miss(
            actor_id,
            miss_state,
            workspace_id,
            doc_id,
            miss_identity,
            &miss_config,
            &miss_policy_rev,
          )
          .await
          .map_err(ExcerptCoalesceError::Operation)?;
        if built.has_private_embeds {
          // Never store actor-authorized live spreadsheet / calc-table
          // excerpts under the shared neutral cache key.
          return Err(ExcerptCoalesceError::PrivateEmbeds(actor_id, built));
        }
        if !built.fields.is_empty() {
          // Never store actor-formatted dynamic fields under the shared neutral key.
          return Err(ExcerptCoalesceError::Dynamic(built));
        }
        Ok(built)
      })
      .await;

    match coalesced {
      Ok(cached) => Ok((cached, "miss")),
      Err(error) => match error.as_ref() {
        ExcerptCoalesceError::PrivateEmbeds(owner, cached) => {
          self
            .private_embed_docs
            .insert((workspace_id, doc_id, identity.revision), ())
            .await;
          if *owner == actor_id {
            Ok((Arc::clone(cached), "miss"))
          } else {
            let built = self
              .build_excerpt_miss(actor_id, state, workspace_id, doc_id, identity, config, policy_revision)
              .await?;
            Ok((built, "miss"))
          }
        }
        ExcerptCoalesceError::Dynamic(cached) => {
          self
            .dynamic_field_docs
            .insert((workspace_id, doc_id, identity.revision), ())
            .await;
          let actor_format = resolve_actor_field_format(&state, actor_id).await?;
          let actor_key = ExcerptCacheKey {
            field_format: Some(actor_format),
            ..neutral_key
          };
          self.excerpt_output.insert(actor_key, Arc::clone(cached)).await;
          Ok((Arc::clone(cached), "miss"))
        }
        ExcerptCoalesceError::Operation(op_err) => Err(op_err.clone()),
      },
    }
  }

  #[allow(clippy::too_many_arguments)]
  async fn build_excerpt_miss(
    &self,
    actor_id: Uuid,
    state: ApiState,
    workspace_id: Uuid,
    doc_id: Uuid,
    identity: DocPreviewSourceIdentity,
    config: &PreviewConfig,
    policy_revision: &str,
  ) -> Result<Arc<CachedExcerpt>, PreviewOperationError> {
    let wait_timeout = Duration::from_millis(config.request_timeout_ms.max(1_000));
    let render_timeout = Duration::from_millis(config.render_timeout_ms.max(1_000));
    let _render_permits = self.acquire_excerpt_render_permits(actor_id, wait_timeout).await?;
    tokio::time::timeout(
      render_timeout,
      self.build_excerpt_miss_inner(actor_id, state, workspace_id, doc_id, identity, config, policy_revision),
    )
    .await
    .map_err(|_| PreviewOperationError::Busy)?
  }

  #[allow(clippy::too_many_arguments)]
  async fn build_excerpt_miss_inner(
    &self,
    actor_id: Uuid,
    state: ApiState,
    workspace_id: Uuid,
    doc_id: Uuid,
    identity: DocPreviewSourceIdentity,
    config: &PreviewConfig,
    policy_revision: &str,
  ) -> Result<Arc<CachedExcerpt>, PreviewOperationError> {
    let policy = preview_policy(config);
    let service = DocumentPreviewSourceService::new(state.doc().load.clone(), state.blob_service())
      .with_field_source(Arc::new(state.clone()), actor_id);
    let source = service
      .prepare(PreviewSourceRequest {
        workspace_id,
        doc_id,
        identity: identity.clone(),
        limits: policy.projection,
        max_media_bytes: policy.max_media_bytes,
        max_svg_input_bytes: policy.max_svg_input_bytes,
      })
      .await
      .map_err(PreviewOperationError::from)?;

    let asset_revisions: Vec<(String, Option<String>)> = myoxus_public_render::resolve_asset_candidates(&source.ir)
      .into_iter()
      .map(|candidate| {
        let revision = source
          .assets
          .iter()
          .find(|asset| asset.source == candidate.blob_key)
          .map(|asset| asset.revision.clone());
        (candidate.blob_key, revision)
      })
      .collect();

    // Only load theme/fonts if the document actually contains an SVG image or Mermaid block.
    let (light_svg_context, dark_svg_context) = if excerpt_requires_svg_context(&source.ir, &source.assets) {
      let light = match self.document_figure_context(&state, workspace_id).await {
        Ok((ctx, _)) => Some(ctx),
        Err(error) => {
          tracing::warn!(%workspace_id, %doc_id, %error, "light svg context unavailable for preview excerpt");
          None
        }
      };
      let dark = match resolve_theme_definition(&state, workspace_id, Some(PreviewColorScheme::Dark)).await {
        Ok(theme) => self
          .prepared_context(&state, theme, &policy)
          .await
          .ok()
          .map(|(_, ctx)| ctx),
        Err(_) => None,
      };
      (light, dark)
    } else {
      (None, None)
    };

    let mut empty = source.empty;
    let fields = source.fields;
    let field_freshness = source.field_freshness;
    let mut ir = source.ir;
    let assets = source.assets;
    let has_private_embeds =
      source.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook || !source.calc_links.is_empty();

    if source.editor_kind == myoxus_domain::entities::DocEditorKind::Workbook {
      let language = resolve_actor_workbook_language(&state, actor_id).await;
      let workbook_table = resolve_standalone_workbook_preview_table(
        &state,
        actor_id,
        workspace_id,
        doc_id,
        language,
        policy.projection.max_table_rows,
        policy.projection.max_table_columns,
      )
      .await;
      if let Some(table) = workbook_table {
        ir.document.blocks = vec![table];
        empty = false;
      } else {
        empty = true;
      }
    } else if !source.calc_links.is_empty() {
      let language = resolve_actor_workbook_language(&state, actor_id).await;
      let resolved = resolve_calc_table_preview_blocks(
        &state,
        actor_id,
        workspace_id,
        doc_id,
        &source.calc_links,
        language,
        policy.projection.max_table_rows,
        policy.projection.max_table_columns,
      )
      .await;
      if !resolved.is_empty() {
        replace_calc_table_blocks(&mut ir.document.blocks, &resolved);
      }
    }

    let excerpt = tokio::task::spawn_blocking(move || {
      build_preview_excerpt(
        &ir,
        &assets,
        light_svg_context.as_deref(),
        dark_svg_context.as_deref(),
        &policy,
      )
    })
    .await
    .map_err(|_| PreviewOperationError::Unavailable("preview excerpt worker failed".to_string()))?
    .map_err(|error| PreviewOperationError::from_render(&error))?;

    let payload =
      serde_json::to_value(&excerpt).map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?;
    let weight_bytes = serde_json::to_vec(&payload).map_or(256, |b| b.len() as u64);

    if fields.is_empty() && !has_private_embeds {
      let record = PersistedPreviewExcerpt {
        workspace_id,
        doc_id,
        revision: identity.revision,
        metadata_revision: identity.metadata_revision,
        title: identity.title,
        public_mode: identity.public_mode,
        excerpt_version: PREVIEW_EXCERPT_VERSION.to_string(),
        policy_revision: policy_revision.to_string(),
        payload,
        asset_revisions: asset_revisions.clone(),
        empty,
      };
      if let Err(error) = state.doc().store().upsert_persisted_preview_excerpt(&record).await {
        tracing::warn!(%workspace_id, %doc_id, %error, "failed to persist preview excerpt");
      }
    }

    Ok(Arc::new(CachedExcerpt {
      excerpt,
      fields,
      field_freshness,
      asset_revisions,
      empty,
      weight_bytes,
      has_private_embeds,
    }))
  }
}

async fn resolve_actor_field_format(state: &ApiState, actor_id: Uuid) -> Result<[String; 4], PreviewOperationError> {
  let preferences = state
    .auth()
    .get_user_preferences(actor_id)
    .await
    .map_err(|_| PreviewOperationError::Unavailable("preview formatting unavailable".into()))?
    .values
    .resolve(&state.user_preference_defaults().await);
  Ok([
    preferences.locale,
    preferences.timezone,
    preferences.date_format,
    preferences.time_format,
  ])
}

async fn resolve_actor_workbook_language(state: &ApiState, actor_id: Uuid) -> myoxus_application::xlsx::Language {
  let locale = resolve_actor_field_format(state, actor_id)
    .await
    .ok()
    .map(|format| format[0].clone());
  myoxus_application::xlsx::Language::from_tag(locale.as_deref())
}

const MAX_CALC_PREVIEW_EMBEDS: usize = 4;
const MAX_CALC_PREVIEW_CELL_CHARS: usize = 48;

async fn resolve_standalone_workbook_preview_table(
  state: &ApiState,
  actor_id: Uuid,
  workspace_id: Uuid,
  doc_id: Uuid,
  language: myoxus_application::xlsx::Language,
  max_rows: usize,
  max_cols: usize,
) -> Option<myoxus_public_render::Block> {
  use myoxus_application::{
    permission::DocResource,
    xlsx::{SheetVisibility, WorkbookService, view::ViewRevision},
  };
  use myoxus_domain::workbook::CellRange;

  let permission = state.permission_service();
  let service = WorkbookService {
    documents: state.doc(),
    permission: &permission,
  };
  let resource = DocResource {
    user_id: actor_id,
    workspace_id,
    doc_id,
  };
  let info = service.info(&resource, None).await.ok()?;
  let sheet = info
    .sheets
    .iter()
    .find(|sheet| sheet.active && sheet.visibility == SheetVisibility::Visible)
    .or_else(|| {
      info
        .sheets
        .iter()
        .find(|sheet| sheet.visibility == SheetVisibility::Visible)
    })?;
  let scan_rows = sheet.row_count.min(max_rows.max(20) as u32);
  let scan_cols = sheet.column_count.min(max_cols.max(12) as u32);
  if scan_rows == 0 || scan_cols == 0 {
    return None;
  }
  let area = CellRange {
    sheet_id: sheet.id,
    row: 0,
    column: 0,
    rows: scan_rows,
    columns: scan_cols,
  };
  let rev = ViewRevision {
    revision_id: info.pointer.revision_id,
    history_id: None,
    language,
  };
  let tile = service.tile(&resource, rev, area).await.ok()?;
  tile_to_preview_table("workbook-preview".to_string(), &tile, area, max_rows, max_cols)
}

#[allow(clippy::too_many_arguments)]
async fn resolve_calc_table_preview_blocks(
  state: &ApiState,
  actor_id: Uuid,
  workspace_id: Uuid,
  doc_id: Uuid,
  links: &[myoxus_application::xlsx::CalcLink],
  language: myoxus_application::xlsx::Language,
  max_rows: usize,
  max_cols: usize,
) -> std::collections::HashMap<String, myoxus_public_render::Block> {
  use myoxus_application::{
    permission::DocResource,
    xlsx::{WorkbookService, view::ViewRevision},
  };
  use myoxus_domain::workbook::CellRange;

  let permission = state.permission_service();
  let service = WorkbookService {
    documents: state.doc(),
    permission: &permission,
  };
  let page = DocResource {
    user_id: actor_id,
    workspace_id,
    doc_id,
  };
  let mut resolved = std::collections::HashMap::new();
  for link in links.iter().take(MAX_CALC_PREVIEW_EMBEDS) {
    let Ok(table) = service.calc_table(&page, link.clone()).await else {
      continue;
    };
    let Ok((binding, _info)) = table.info().await else {
      continue;
    };
    let bound = binding.selection.area;
    let scan_rows = bound.rows.min(max_rows.max(16) as u32);
    let scan_cols = bound.columns.min(max_cols.max(12) as u32);
    if scan_rows == 0 || scan_cols == 0 {
      continue;
    }
    let area = CellRange {
      sheet_id: bound.sheet_id,
      row: bound.row,
      column: bound.column,
      rows: scan_rows,
      columns: scan_cols,
    };
    let rev = ViewRevision {
      revision_id: binding.revision_id,
      history_id: None,
      language,
    };
    let Ok(tile) = table.tile(rev, area).await else {
      continue;
    };
    if let Some(block) = tile_to_preview_table(link.block_id.clone(), &tile, area, max_rows, max_cols) {
      resolved.insert(link.block_id.clone(), block);
    }
  }
  resolved
}

fn tile_to_preview_table(
  block_id: String,
  tile: &myoxus_application::xlsx::view::Tile,
  area: myoxus_domain::workbook::CellRange,
  max_rows: usize,
  max_cols: usize,
) -> Option<myoxus_public_render::Block> {
  use myoxus_public_render::{
    Block, InlineText,
    ir::{TableAppearance, TableDensity},
  };
  use std::collections::HashMap;

  let bold_by_style: HashMap<u32, bool> = tile.styles.iter().map(|style| (style.id, style.bold)).collect();
  let mut grid: HashMap<(u32, u32), (String, bool)> = HashMap::new();
  for cell in &tile.cells {
    let text = cell.display.trim();
    if text.is_empty() {
      continue;
    }
    if cell.row < area.row
      || cell.column < area.column
      || cell.row >= area.row.saturating_add(area.rows)
      || cell.column >= area.column.saturating_add(area.columns)
    {
      continue;
    }
    let dr = cell.row - area.row;
    let dc = cell.column - area.column;
    let bold = bold_by_style.get(&cell.style_id).copied().unwrap_or(false);
    grid.insert(
      (dr, dc),
      (truncate_preview_cell(text, MAX_CALC_PREVIEW_CELL_CHARS), bold),
    );
  }
  if grid.is_empty() {
    return None;
  }

  let selected_rows: Vec<u32> = (0..area.rows)
    .filter(|&dr| (0..area.columns).any(|dc| grid.contains_key(&(dr, dc))))
    .take(max_rows.max(1))
    .collect();
  let selected_cols: Vec<u32> = (0..area.columns)
    .filter(|&dc| selected_rows.iter().any(|&dr| grid.contains_key(&(dr, dc))))
    .take(max_cols.max(1))
    .collect();
  if selected_cols.is_empty() || selected_rows.is_empty() {
    return None;
  }

  let rows = selected_rows
    .iter()
    .map(|&dr| {
      selected_cols
        .iter()
        .map(|&dc| match grid.get(&(dr, dc)) {
          Some((text, bold)) => {
            let mut span = InlineText::plain(text.clone());
            span.bold = *bold;
            vec![span]
          }
          None => Vec::new(),
        })
        .collect::<Vec<_>>()
    })
    .collect::<Vec<_>>();

  Some(Block::Table {
    block_id,
    rows,
    header_rows: Some(1),
    appearance: Some(TableAppearance::Grid),
    density: Some(TableDensity::Compact),
    cell_spans: Vec::new(),
  })
}

fn truncate_preview_cell(text: &str, max_chars: usize) -> String {
  let mut chars = text.chars();
  let collected: String = chars.by_ref().take(max_chars).collect();
  if chars.next().is_some() {
    let trimmed: String = collected.chars().take(max_chars.saturating_sub(1)).collect();
    format!("{trimmed}…")
  } else {
    collected
  }
}

fn replace_calc_table_blocks(
  blocks: &mut [myoxus_public_render::Block],
  resolved: &std::collections::HashMap<String, myoxus_public_render::Block>,
) {
  use myoxus_public_render::Block;
  for block in blocks {
    match block {
      Block::OpaqueReference { block_id, flavour } if flavour == "myoxus:calc-table" => {
        if let Some(table) = resolved.get(block_id) {
          *block = table.clone();
        }
      }
      Block::Callout { children, .. } | Block::FootnoteDefinition { children, .. } => {
        replace_calc_table_blocks(children, resolved);
      }
      Block::List { list, .. } => {
        for item in &mut list.items {
          replace_calc_table_blocks(&mut item.children, resolved);
        }
      }
      _ => {}
    }
  }
}

async fn validate_asset_revisions_current(
  state: &ApiState,
  workspace_id: Uuid,
  asset_revisions: &[(String, Option<String>)],
) -> Result<bool, PreviewOperationError> {
  if asset_revisions.is_empty() {
    return Ok(true);
  }
  let mut unique_keys = Vec::with_capacity(asset_revisions.len());
  let mut seen = std::collections::HashSet::with_capacity(asset_revisions.len());
  for (source, _) in asset_revisions {
    if seen.insert(source.as_str()) {
      unique_keys.push(source.clone());
    }
  }
  let metadata_by_key = state
    .blob()
    .get_blob_metadata_bulk(workspace_id, &unique_keys)
    .await
    .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?;
  for (source, expected_revision) in asset_revisions {
    let revision = metadata_by_key
      .get(source)
      .filter(|metadata| {
        metadata.deleted_at.is_none()
          && metadata.status == myoxus_application::ports::blob::BlobStatus::Completed
          && metadata.mime.starts_with("image/")
      })
      .map(asset_revision);
    if revision != *expected_revision {
      return Ok(false);
    }
  }
  Ok(true)
}

async fn validate_excerpt_fields_current(
  state: &ApiState,
  workspace_id: Uuid,
  doc_id: Uuid,
  revision: i64,
  result: &CachedExcerpt,
  actor_id: Uuid,
) -> Result<bool, PreviewOperationError> {
  if result.fields.is_empty() {
    return Ok(true);
  }
  use myoxus_application::document_fields::context::DocumentFieldContextSource;
  let context = state
    .resolve_authorized(
      workspace_id,
      doc_id,
      revision.to_string(),
      &result.fields,
      Some(actor_id),
    )
    .await
    .map_err(|_| PreviewOperationError::Unavailable("field context unavailable".into()))?;
  Ok(result.field_freshness.as_ref() == Some(context.freshness()))
}

async fn load_font_bytes(
  blob_store: Option<&Arc<myoxus_infrastructure::pdf_export::PdfBlobStore>>,
  asset: &myoxus_domain::repositories::PdfThemeFontAsset,
) -> Result<Vec<u8>, PreviewOperationError> {
  let bytes = if !asset.asset_key.contains('/')
    && !asset.asset_key.contains('\\')
    && asset.asset_key != "."
    && asset.asset_key != ".."
  {
    tokio::fs::read(bundled_static_fonts_path().join(&asset.asset_key))
      .await
      .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?
  } else {
    blob_store
      .ok_or_else(|| PreviewOperationError::Unavailable("font blob store is not configured".to_string()))?
      .get_template_file(&asset.asset_key)
      .await
      .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?
  };
  if hex::encode(Sha256::digest(&bytes)) != asset.sha256 {
    return Err(PreviewOperationError::Unavailable(
      "font asset hash mismatch".to_string(),
    ));
  }
  Ok(bytes)
}

fn bundled_static_fonts_path() -> std::path::PathBuf {
  let relative = std::path::PathBuf::from("static/fonts");
  if relative.is_dir() {
    return relative;
  }
  std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
    .join("../..")
    .join(relative)
}

#[derive(Debug, Clone, thiserror::Error)]
pub enum PreviewOperationError {
  #[error("preview capacity is busy")]
  Busy,
  #[error("preview operation timed out")]
  Timeout,
  #[error("preview source changed")]
  Stale,
  #[error("preview source is unsupported")]
  Unsupported,
  #[error("preview source exceeds configured limits")]
  Limit,
  #[error("preview source is invalid")]
  Invalid,
  #[error("preview dependency is unavailable: {0}")]
  Unavailable(String),
}

impl PreviewOperationError {
  fn from_render(error: &myoxus_public_render::PreviewRenderError) -> Self {
    use myoxus_public_render::PreviewRenderError;
    match error {
      PreviewRenderError::UnsupportedMode => Self::Unsupported,
      PreviewRenderError::FontLimit | PreviewRenderError::OutputLimit | PreviewRenderError::PngPixelLimit => {
        Self::Limit
      }
      PreviewRenderError::InvalidTheme
      | PreviewRenderError::InvalidFont
      | PreviewRenderError::MissingFontFamily(_)
      | PreviewRenderError::Svg(_)
      | PreviewRenderError::Png(_) => Self::Invalid,
    }
  }
}

impl From<PreviewSourceError> for PreviewOperationError {
  fn from(value: PreviewSourceError) -> Self {
    match value {
      PreviewSourceError::Stale => Self::Stale,
      PreviewSourceError::Limit => Self::Limit,
      PreviewSourceError::Unsupported => Self::Unsupported,
      PreviewSourceError::Invalid => Self::Invalid,
      PreviewSourceError::Unavailable => Self::Unavailable("source load failed".to_string()),
    }
  }
}

struct ThemeDefinition {
  revision: String,
  theme: PreviewTheme,
  font_assets: Vec<myoxus_domain::repositories::PdfThemeFontAsset>,
}

struct PreparedContextEntry {
  context: PreparedPreviewContext,
  weight_bytes: u64,
}

async fn resolve_theme_definition(
  state: &ApiState,
  workspace_id: Uuid,
  color_scheme: Option<PreviewColorScheme>,
) -> Result<ThemeDefinition, PreviewOperationError> {
  let pool = state
    .metrics_pool()
    .ok_or_else(|| PreviewOperationError::Unavailable("database pool is not configured".to_string()))?;
  let profile = myoxus_infrastructure::branding::load_effective_theme_profile(&pool, Some(workspace_id))
    .await
    .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?;
  // Hydrated clients resolve light/dark just like the runtime CSS data-theme
  // selectors. Only the mode is a hint; palette and font ownership stay here.
  let mode = match color_scheme {
    Some(PreviewColorScheme::Light) => "light",
    Some(PreviewColorScheme::Dark) => "dark",
    None if profile.theme_mode == "dark" => "dark",
    None => "light",
  };
  let colors = profile
    .theme
    .colors
    .get(mode)
    .ok_or_else(|| PreviewOperationError::Unavailable("effective theme colors are incomplete".to_string()))?;
  let color = |key: &str| {
    colors
      .get(key)
      .cloned()
      .ok_or_else(|| PreviewOperationError::Unavailable(format!("effective theme color `{key}` is missing")))
  };
  let font_repo = state
    .pdf_font_repo()
    .ok_or_else(|| PreviewOperationError::Unavailable("font repository is not configured".to_string()))?;
  let mut revision = Sha256::new();
  revision.update(PREVIEW_RENDERER_VERSION.as_bytes());
  revision.update(profile.theme.slug.as_bytes());
  revision.update(mode.as_bytes());
  for (key, value) in colors {
    revision.update(key.as_bytes());
    revision.update(value.as_bytes());
  }
  let mut font_assets = Vec::new();
  let mut seen = BTreeSet::new();
  let mut families = Vec::new();
  for role in ["body", "heading", "mono"] {
    let style = profile
      .theme
      .typography_styles
      .iter()
      .find(|style| style.pdf_role.as_deref() == Some(role))
      .ok_or_else(|| PreviewOperationError::Unavailable(format!("theme typography role `{role}` is missing")))?;
    let asset = font_repo
      .resolve_theme_font_asset(&style.font_family_slug)
      .await
      .map_err(|error| PreviewOperationError::Unavailable(error.to_string()))?
      .ok_or_else(|| PreviewOperationError::Unavailable(format!("font asset for `{role}` is missing")))?;
    revision.update(role.as_bytes());
    revision.update(asset.sha256.as_bytes());
    families.push(asset.family.clone());
    if seen.insert(asset.sha256.clone()) {
      font_assets.push(asset);
    }
  }
  Ok(ThemeDefinition {
    revision: hex::encode(revision.finalize()),
    theme: PreviewTheme {
      background: color("paper")?,
      surface: color("background-code-block")?,
      text: color("ink")?,
      muted: color("ink-soft")?,
      border: color("rule")?,
      accent: color("accent-primary")?,
      body_font_family: families[0].clone(),
      heading_font_family: families[1].clone(),
      mono_font_family: families[2].clone(),
    },
    font_assets,
  })
}

pub fn preview_policy(config: &PreviewConfig) -> PreviewPolicy {
  PreviewPolicy {
    projection: PreviewProjectionLimits {
      max_input_bytes: config.max_input_bytes,
      max_source_blocks: config.max_source_blocks,
      max_projected_blocks: config.max_projected_blocks,
      max_text_chars: config.max_text_chars,
      max_depth: config.max_depth,
      max_table_rows: config.max_table_rows,
      max_table_columns: config.max_table_columns,
      max_visuals: config.max_visuals,
    },
    max_font_bytes: config.max_font_bytes,
    max_media_bytes: config.max_media_bytes,
    max_decoded_image_pixels: config.max_decoded_image_pixels,
    max_svg_input_bytes: config.max_svg_input_bytes,
    max_mermaid_source_bytes: config.max_mermaid_source_bytes,
    max_mermaid_elements: config.max_mermaid_elements,
    max_outlined_paths: config.max_outlined_paths,
    max_output_svg_bytes: config.max_output_svg_bytes,
    max_png_pixels: config.max_png_pixels,
  }
}

pub fn preview_policy_revision(config: &PreviewConfig) -> String {
  let encoded = serde_json::to_vec(config).expect("typed PreviewConfig must serialize");
  hex::encode(Sha256::digest(encoded))
}

#[cfg(test)]
mod tests {
  use super::*;

  #[tokio::test]
  async fn runtime_enforces_request_and_per_actor_admission() {
    let config = PreviewConfig {
      max_in_flight_requests: 1,
      max_active_global_renders: 2,
      max_active_renders_per_actor: 1,
      ..PreviewConfig::default()
    };
    let runtime = PreviewRuntime::new(&config);

    let request = runtime.try_admit_request().expect("first request admitted");
    assert!(matches!(runtime.try_admit_request(), Err(PreviewOperationError::Busy)));
    drop(request);
    drop(runtime.try_admit_request().expect("released request capacity reused"));

    let actor = Uuid::new_v4();
    let permits = runtime
      .render_permits(actor)
      .await
      .expect("first actor render admitted");
    assert!(matches!(
      runtime.render_permits(actor).await,
      Err(PreviewOperationError::Busy)
    ));
    drop(
      runtime
        .render_permits(Uuid::new_v4())
        .await
        .expect("another actor can use remaining global capacity"),
    );
    drop(permits);
  }
}
