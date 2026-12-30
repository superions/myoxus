// SPDX-License-Identifier: AGPL-3.0-or-later
//! GraphQL input/output types and domain conversions for [`super::AdminRoot`].

use async_graphql::{ID, InputObject, Result, SimpleObject};
use chrono::{DateTime, Utc};
use serde_json::Value as JsonValue;
use uuid::Uuid;

use myoxus_domain::entities::{
  DocumentMetadataFieldDefinitionPatch, DocumentMetadataValueDefinition, DocumentRuntimeAggregateBucket,
  DocumentRuntimeOverview, DocumentStatusSchema, DocumentStatusTransition, DocumentStatusValue, DocumentTypeDefinition,
  DocumentVersionKind, DocumentVersionPolicy,
};

use super::helpers::{
  bool_map_to_json, f32_map_to_json, opt_u64_to_i64, parse_admin_auto_version_trigger, parse_admin_optional_uuid,
  parse_admin_uuid, u64_to_i64,
};

/// Admin-only server information type. Superset of `ServerConfigType`,
/// additionally exposing fields that should not be visible to unauthenticated users.
/// Accessible only via `admin { serverInfo { ... } }`.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct AdminServerInfoType {
  /// All public server config fields (inlined via flatten).
  #[graphql(flatten)]
  pub base: crate::graphql::auth::ServerConfigType,
  /// Available server upgrade (admin-only — not exposed on public serverConfig).
  pub available_upgrade: Option<crate::graphql::auth::ReleaseVersionType>,
  /// Available user feature flags (admin-only).
  pub available_user_features: Vec<crate::graphql::auth::FeatureType>,
  /// Available workspace feature flags (admin-only).
  pub available_workspace_features: Vec<crate::graphql::auth::FeatureType>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminMetricsTopSeriesType {
  pub category: String,
  pub name: String,
  pub labels: JsonValue,
  pub value: f64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminMetricsCountersType {
  pub offered_total: i64,
  pub accepted_total: i64,
  pub rejected_disabled_total: i64,
  pub cardinality_drops_total: i64,
  pub snapshots_total: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminMetricsStatusType {
  pub enabled: bool,
  pub prometheus_enabled: bool,
  pub persistence_enabled: bool,
  pub categories: JsonValue,
  pub flush_interval_seconds: i64,
  pub retention_raw_days: i32,
  pub retention_daily_days: i32,
  pub cardinality_limit_per_metric: i32,
  pub label_workspace_id_enabled: bool,
  pub active_series: i64,
  #[graphql(name = "persisted24h")]
  pub persisted_24h: Option<i64>,
  #[graphql(name = "dailyRollups7d")]
  pub daily_rollups_7d: Option<i64>,
  pub last_flush_at: Option<DateTime<Utc>>,
  pub last_flush_count: i64,
  pub counters: AdminMetricsCountersType,
  pub top_series: Vec<AdminMetricsTopSeriesType>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminOidcProviderTestResult {
  pub discovery_ok: bool,
  pub jwks_ok: bool,
  pub issuer: Option<String>,
  pub authorization_endpoint_present: bool,
  pub token_endpoint_present: bool,
  pub userinfo_endpoint_present: bool,
  pub jwks_key_count: i32,
  pub groups_claim_present: bool,
  pub groups_count: i32,
  pub mapped_groups_count: i32,
  pub unknown_groups_count: i32,
  pub warnings: Vec<String>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminCopilotProviderTestInput {
  #[graphql(name = "providerId")]
  pub provider_id: String,
  pub model: String,
  pub kind: Option<String>,
  pub endpoint: Option<String>,
  #[graphql(name = "apiKey")]
  pub api_key: Option<String>,
  #[graphql(name = "timeoutMs")]
  pub timeout_ms: Option<i64>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminCopilotCapabilityCheck {
  pub supported: bool,
  #[graphql(name = "latencyMs")]
  pub latency_ms: Option<i64>,
  pub message: Option<String>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminCopilotReasoningCapabilityCheck {
  pub supported: bool,
  #[graphql(name = "controlType")]
  pub control_type: Option<String>,
  pub levels: Vec<String>,
  #[graphql(name = "latencyMs")]
  pub latency_ms: Option<i64>,
  pub message: Option<String>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminCopilotProviderTestResult {
  #[graphql(name = "providerId")]
  pub provider_id: String,
  pub model: String,
  pub chat: AdminCopilotCapabilityCheck,
  pub tools: AdminCopilotCapabilityCheck,
  pub vision: AdminCopilotCapabilityCheck,
  pub reasoning: AdminCopilotReasoningCapabilityCheck,
  #[graphql(name = "availableTools")]
  pub available_tools: Vec<String>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminMetricsFlushResultType {
  pub buffered: i64,
  pub inserted: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminTelemetryCountersType {
  pub offered_total: i64,
  pub accepted_total: i64,
  pub rejected_disabled_total: i64,
  pub rejected_category_total: i64,
  pub rejected_sampled_total: i64,
  pub rejected_duplicate_total: i64,
  pub rejected_invalid_total: i64,
  pub buffer_overflow_total: i64,
  pub flushed_total: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminTelemetryStatusType {
  pub enabled: bool,
  pub categories: JsonValue,
  pub sampling_rates: JsonValue,
  pub retention_raw_days: i32,
  pub retention_daily_days: i32,
  pub flush_interval_seconds: i64,
  pub batch_max_events: i32,
  pub dedupe_ttl_hours: i64,
  pub ingest_rate_limit_per_ip_per_min: i32,
  pub counters: AdminTelemetryCountersType,
  pub hot_buffer_len: i64,
  #[graphql(name = "persisted24h")]
  pub persisted_24h: Option<i64>,
  #[graphql(name = "dailyRollups7d")]
  pub daily_rollups_7d: Option<i64>,
  pub last_flush_at: Option<DateTime<Utc>>,
  pub last_flush_count: i64,
  pub dedupe_hit_rate: f64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminTelemetryFlushResultType {
  pub buffered: i64,
  pub inserted: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueCountsType {
  pub waiting: i64,
  pub active: i64,
  pub completed: i64,
  pub failed: i64,
  pub delayed: i64,
  pub stalled: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueHistoryPointType {
  pub timestamp: i64,
  pub pending: i64,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueType {
  pub name: String,
  pub display_name: String,
  pub paused: bool,
  pub degraded: bool,
  pub counts: AdminQueueCountsType,
  pub history: Option<Vec<AdminQueueHistoryPointType>>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueStatusType {
  pub redis_available: bool,
  pub degraded: bool,
  pub queues: Vec<AdminQueueType>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueJobType {
  pub id: String,
  pub name: String,
  pub timestamp: Option<i64>,
  pub attempts_made: i32,
  pub finished_on: Option<i64>,
  pub failed_reason: Option<String>,
  pub data: JsonValue,
  pub return_value: Option<JsonValue>,
  pub workspace_content_operation: Option<crate::graphql::auth::WorkspaceContentOperationType>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueJobsType {
  pub total_count: i64,
  pub num_of_pages: i64,
  pub next_cursor: Option<i64>,
  pub jobs: Vec<AdminQueueJobType>,
}

#[derive(SimpleObject, Clone, Debug)]
pub struct AdminQueueMutationResultType {
  pub ok: bool,
  pub name: Option<String>,
  pub job_id: Option<String>,
  pub removed: Option<i64>,
  pub failed: Option<i64>,
  pub error: Option<String>,
}

impl TryFrom<crate::admin_runtime_status::AdminMetricsStatusResponse> for AdminMetricsStatusType {
  type Error = async_graphql::Error;

  fn try_from(value: crate::admin_runtime_status::AdminMetricsStatusResponse) -> Result<Self> {
    Ok(Self {
      enabled: value.enabled,
      prometheus_enabled: value.prometheus_enabled,
      persistence_enabled: value.persistence_enabled,
      categories: bool_map_to_json(value.categories),
      flush_interval_seconds: u64_to_i64(value.flush_interval_seconds, "flushIntervalSeconds")?,
      retention_raw_days: i32::try_from(value.retention_raw_days)
        .map_err(|_| async_graphql::Error::new("retentionRawDays exceeds GraphQL Int range"))?,
      retention_daily_days: i32::try_from(value.retention_daily_days)
        .map_err(|_| async_graphql::Error::new("retentionDailyDays exceeds GraphQL Int range"))?,
      cardinality_limit_per_metric: i32::try_from(value.cardinality_limit_per_metric)
        .map_err(|_| async_graphql::Error::new("cardinalityLimitPerMetric exceeds GraphQL Int range"))?,
      label_workspace_id_enabled: value.label_workspace_id_enabled,
      active_series: u64_to_i64(value.active_series, "activeSeries")?,
      persisted_24h: opt_u64_to_i64(value.persisted_24h, "persisted24h")?,
      daily_rollups_7d: opt_u64_to_i64(value.daily_rollups_7d, "dailyRollups7d")?,
      last_flush_at: value.last_flush_at,
      last_flush_count: u64_to_i64(value.last_flush_count, "lastFlushCount")?,
      counters: AdminMetricsCountersType {
        offered_total: u64_to_i64(value.counters.offered_total, "offeredTotal")?,
        accepted_total: u64_to_i64(value.counters.accepted_total, "acceptedTotal")?,
        rejected_disabled_total: u64_to_i64(value.counters.rejected_disabled_total, "rejectedDisabledTotal")?,
        cardinality_drops_total: u64_to_i64(value.counters.cardinality_drops_total, "cardinalityDropsTotal")?,
        snapshots_total: u64_to_i64(value.counters.snapshots_total, "snapshotsTotal")?,
      },
      top_series: value
        .top_series
        .into_iter()
        .map(|series| AdminMetricsTopSeriesType {
          category: series.category,
          name: series.name,
          labels: series.labels,
          value: series.value,
        })
        .collect(),
    })
  }
}

impl TryFrom<crate::admin_runtime_status::AdminMetricsFlushResponse> for AdminMetricsFlushResultType {
  type Error = async_graphql::Error;

  fn try_from(value: crate::admin_runtime_status::AdminMetricsFlushResponse) -> Result<Self> {
    Ok(Self {
      buffered: u64_to_i64(value.buffered, "buffered")?,
      inserted: u64_to_i64(value.inserted, "inserted")?,
    })
  }
}

impl TryFrom<crate::admin_runtime_status::AdminTelemetryStatusResponse> for AdminTelemetryStatusType {
  type Error = async_graphql::Error;

  fn try_from(value: crate::admin_runtime_status::AdminTelemetryStatusResponse) -> Result<Self> {
    Ok(Self {
      enabled: value.enabled,
      categories: bool_map_to_json(value.categories),
      sampling_rates: f32_map_to_json(value.sampling_rates),
      retention_raw_days: i32::try_from(value.retention_raw_days)
        .map_err(|_| async_graphql::Error::new("retentionRawDays exceeds GraphQL Int range"))?,
      retention_daily_days: i32::try_from(value.retention_daily_days)
        .map_err(|_| async_graphql::Error::new("retentionDailyDays exceeds GraphQL Int range"))?,
      flush_interval_seconds: u64_to_i64(value.flush_interval_seconds, "flushIntervalSeconds")?,
      batch_max_events: i32::try_from(value.batch_max_events)
        .map_err(|_| async_graphql::Error::new("batchMaxEvents exceeds GraphQL Int range"))?,
      dedupe_ttl_hours: u64_to_i64(value.dedupe_ttl_hours, "dedupeTtlHours")?,
      ingest_rate_limit_per_ip_per_min: i32::try_from(value.ingest_rate_limit_per_ip_per_min)
        .map_err(|_| async_graphql::Error::new("ingestRateLimitPerIpPerMin exceeds GraphQL Int range"))?,
      counters: AdminTelemetryCountersType {
        offered_total: u64_to_i64(value.counters.offered_total, "offeredTotal")?,
        accepted_total: u64_to_i64(value.counters.accepted_total, "acceptedTotal")?,
        rejected_disabled_total: u64_to_i64(value.counters.rejected_disabled_total, "rejectedDisabledTotal")?,
        rejected_category_total: u64_to_i64(value.counters.rejected_category_total, "rejectedCategoryTotal")?,
        rejected_sampled_total: u64_to_i64(value.counters.rejected_sampled_total, "rejectedSampledTotal")?,
        rejected_duplicate_total: u64_to_i64(value.counters.rejected_duplicate_total, "rejectedDuplicateTotal")?,
        rejected_invalid_total: u64_to_i64(value.counters.rejected_invalid_total, "rejectedInvalidTotal")?,
        buffer_overflow_total: u64_to_i64(value.counters.buffer_overflow_total, "bufferOverflowTotal")?,
        flushed_total: u64_to_i64(value.counters.flushed_total, "flushedTotal")?,
      },
      hot_buffer_len: u64_to_i64(value.hot_buffer_len, "hotBufferLen")?,
      persisted_24h: opt_u64_to_i64(value.persisted_24h, "persisted24h")?,
      daily_rollups_7d: opt_u64_to_i64(value.daily_rollups_7d, "dailyRollups7d")?,
      last_flush_at: value.last_flush_at,
      last_flush_count: u64_to_i64(value.last_flush_count, "lastFlushCount")?,
      dedupe_hit_rate: f64::from(value.dedupe_hit_rate),
    })
  }
}

impl TryFrom<crate::admin_runtime_status::AdminTelemetryFlushResponse> for AdminTelemetryFlushResultType {
  type Error = async_graphql::Error;

  fn try_from(value: crate::admin_runtime_status::AdminTelemetryFlushResponse) -> Result<Self> {
    Ok(Self {
      buffered: u64_to_i64(value.buffered, "buffered")?,
      inserted: u64_to_i64(value.inserted, "inserted")?,
    })
  }
}

impl From<crate::admin_queue::AdminQueueCounts> for AdminQueueCountsType {
  fn from(value: crate::admin_queue::AdminQueueCounts) -> Self {
    Self {
      waiting: value.waiting,
      active: value.active,
      completed: value.completed,
      failed: value.failed,
      delayed: value.delayed,
      stalled: value.stalled,
    }
  }
}

impl From<crate::admin_queue::AdminQueue> for AdminQueueType {
  fn from(value: crate::admin_queue::AdminQueue) -> Self {
    Self {
      name: value.name,
      display_name: value.display_name,
      paused: value.paused,
      degraded: value.degraded,
      counts: value.counts.into(),
      history: value.history.map(|points| {
        points
          .into_iter()
          .map(|point| AdminQueueHistoryPointType {
            timestamp: point.timestamp,
            pending: point.pending,
          })
          .collect()
      }),
    }
  }
}

impl From<crate::admin_queue::AdminQueueStatus> for AdminQueueStatusType {
  fn from(value: crate::admin_queue::AdminQueueStatus) -> Self {
    Self {
      redis_available: value.redis_available,
      degraded: value.degraded,
      queues: value.queues.into_iter().map(Into::into).collect(),
    }
  }
}

impl From<crate::admin_queue::AdminQueueJob> for AdminQueueJobType {
  fn from(value: crate::admin_queue::AdminQueueJob) -> Self {
    Self {
      id: value.id,
      name: value.name,
      timestamp: value.timestamp,
      attempts_made: value.attempts_made,
      finished_on: value.finished_on,
      failed_reason: value.failed_reason,
      data: value.data,
      return_value: value.return_value,
      workspace_content_operation: value
        .workspace_content_operation
        .map(|record| crate::graphql::auth::WorkspaceContentOperationType::from_record(record, None)),
    }
  }
}

impl From<crate::admin_queue::AdminQueueJobs> for AdminQueueJobsType {
  fn from(value: crate::admin_queue::AdminQueueJobs) -> Self {
    Self {
      total_count: value.total_count,
      num_of_pages: value.num_of_pages,
      next_cursor: value.next_cursor,
      jobs: value.jobs.into_iter().map(Into::into).collect(),
    }
  }
}

impl From<crate::admin_queue::AdminQueueMutationResult> for AdminQueueMutationResultType {
  fn from(value: crate::admin_queue::AdminQueueMutationResult) -> Self {
    Self {
      ok: value.ok,
      name: value.name,
      job_id: value.job_id,
      removed: value.removed,
      failed: value.failed,
      error: value.error,
    }
  }
}

#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct AdminDocumentVersioningDefaultsType {
  pub default_enabled: bool,
  pub default_auto_version_on_pdf_export: bool,
  pub default_retention_count: i32,
  pub default_edit_capture_enabled: bool,
  pub default_edit_capture_interval_ms: i64,
}

#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct AdminDocumentVersioningWorkspaceSettingsType {
  pub workspace_id: ID,
  pub workspace_name: Option<String>,
  pub enabled: Option<bool>,
  pub auto_version_on_pdf_export: Option<bool>,
  pub retention_count: Option<i32>,
  pub effective_enabled: bool,
  pub effective_auto_version_on_pdf_export: bool,
  pub effective_retention_count: i32,
  pub edit_capture_enabled: Option<bool>,
  pub edit_capture_interval_ms: Option<i64>,
  pub effective_edit_capture_enabled: bool,
  pub effective_edit_capture_interval_ms: i64,
  pub legacy_interval_normalized: bool,
  pub edit_capture_runtime_available: bool,
  pub updated_at: Option<DateTime<Utc>>,
}

#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct AdminDocumentRuntimeAggregateBucketType {
  /// Technical bucket key. `null` means the document has no value for that axis.
  pub key: Option<String>,
  /// Server-managed display label for configured values; synthetic buckets are localized by clients.
  pub label: Option<String>,
  pub count: i64,
}

impl From<DocumentRuntimeAggregateBucket> for AdminDocumentRuntimeAggregateBucketType {
  fn from(bucket: DocumentRuntimeAggregateBucket) -> Self {
    Self {
      key: bucket.key,
      label: bucket.label,
      count: bucket.count,
    }
  }
}

#[derive(async_graphql::SimpleObject, Clone, Debug)]
pub struct AdminDocumentRuntimeOverviewType {
  pub total_documents: i64,
  pub by_status: Vec<AdminDocumentRuntimeAggregateBucketType>,
  pub by_document_type: Vec<AdminDocumentRuntimeAggregateBucketType>,
  pub by_classification: Vec<AdminDocumentRuntimeAggregateBucketType>,
  pub by_review_due: Vec<AdminDocumentRuntimeAggregateBucketType>,
  pub by_version_state: Vec<AdminDocumentRuntimeAggregateBucketType>,
}

impl From<DocumentRuntimeOverview> for AdminDocumentRuntimeOverviewType {
  fn from(overview: DocumentRuntimeOverview) -> Self {
    Self {
      total_documents: overview.total_documents,
      by_status: overview.by_status.into_iter().map(Into::into).collect(),
      by_document_type: overview.by_document_type.into_iter().map(Into::into).collect(),
      by_classification: overview.by_classification.into_iter().map(Into::into).collect(),
      by_review_due: overview.by_review_due.into_iter().map(Into::into).collect(),
      by_version_state: overview.by_version_state.into_iter().map(Into::into).collect(),
    }
  }
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpdateDocumentVersioningWorkspaceSettingsInput {
  pub workspace_id: ID,
  /// `null` clears the workspace override and inherits the global default.
  pub enabled: Option<bool>,
  /// `null` inherits; `false` persists an empty trigger list for this workspace.
  pub auto_version_on_pdf_export: Option<bool>,
  /// `null` inherits; values must be in the same 1..=50 envelope as per-doc settings.
  pub retention_count: Option<i32>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpdateDocumentMetadataFieldDefinitionInput {
  pub key: String,
  pub label: Option<String>,
  pub enabled: Option<bool>,
  pub required_mode: Option<String>,
  pub editable_by: Option<String>,
  pub visible_in_header: Option<bool>,
  pub visible_in_properties: Option<bool>,
  pub visible_in_lists: Option<bool>,
  pub export_mode: Option<String>,
  pub validation_config: Option<serde_json::Value>,
  pub metadata: Option<serde_json::Value>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentMetadataValueDefinitionInput {
  pub id: Option<ID>,
  pub field_key: String,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub color: Option<String>,
  pub icon: Option<String>,
  pub sort_order: Option<i32>,
  pub is_active: Option<bool>,
  pub metadata: Option<serde_json::Value>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentStatusSchemaInput {
  pub id: Option<ID>,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub complexity: String,
  pub is_preset: Option<bool>,
  pub is_active: Option<bool>,
  pub metadata: Option<serde_json::Value>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentStatusValueInput {
  pub id: Option<ID>,
  pub schema_id: ID,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub color: Option<String>,
  pub icon: Option<String>,
  pub sort_order: Option<i32>,
  pub terminal: Option<bool>,
  pub is_active: Option<bool>,
  pub metadata: Option<serde_json::Value>,
  pub okf_status: Option<String>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentStatusTransitionInput {
  pub from_status_id: ID,
  pub to_status_id: ID,
  pub required_roles: Option<Vec<String>>,
  pub required_metadata_fields: Option<Vec<String>>,
  pub creates_version: Option<String>,
  pub sets_version_kind: Option<String>,
  pub date_enforcement: Option<String>,
  pub metadata: Option<serde_json::Value>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentTypeInput {
  pub id: Option<ID>,
  pub key: String,
  pub label: String,
  pub description: Option<String>,
  pub icon: Option<String>,
  pub color: Option<String>,
  pub is_active: Option<bool>,
  pub is_suggested: Option<bool>,
}

#[derive(InputObject, Clone, Debug)]
pub struct AdminUpsertDocumentVersionPolicyInput {
  pub id: Option<ID>,
  pub scope: String,
  pub workspace_id: Option<ID>,
  pub name: String,
  pub is_default: Option<bool>,
  pub enabled_by_default: Option<bool>,
  pub scheme_preset: Option<String>,
  pub custom_pattern: Option<String>,
  pub timezone_mode: Option<String>,
  pub auto_version_on: Option<Vec<String>>,
  pub retention_count: Option<i32>,
  pub pin_manual_versions: Option<bool>,
  pub pin_publish_versions: Option<bool>,
  pub published_versions_protected: Option<bool>,
  pub export_versions_protected: Option<bool>,
  pub metadata_schema: Option<serde_json::Value>,
}

// ─── User search result (P-AR-0-S02) ─────────────────────────────────────────

/// Admin-surface user search hit returned by `adminSearchUsers`.
///
/// Powers the admin user-picker (`P-AR-0-S02`). Includes the activated
/// user-feature names plus the `is_admin` / `disabled` flags so the admin
/// UI can render badges. The manager surface uses a different output type
/// ([`ManagerUserSearchResult`]) that omits these fields.
#[derive(Debug, async_graphql::SimpleObject)]
pub struct UserSearchResult {
  /// User id.
  pub id: ID,
  /// Email snapshot.
  pub email: String,
  /// Display name.
  pub name: String,
  /// Activated user features (e.g. `manager`, `early_access`).
  pub features: Vec<String>,
  /// Whether the user holds server-admin privileges.
  pub is_admin: bool,
  /// Whether the account is disabled (status = 'disabled').
  pub disabled: bool,
}

// ─── User OU memberships (P-AR-2-S02) ────────────────────────────────────────

/// One OU-membership row for a single user — returned by
/// `userOrganizationMemberships`.
///
/// Powers the admin-surface user-detail panel (`P-AR-2-S02`). Carries the
/// OU identity snapshot (id, display name, slug), the membership role
/// (`reader` / `member` / `manager`), the membership source
/// (`manual` / `import` / `oidc` / `ldap` / `scim`) and the join
/// timestamp (=`organization_unit_member.created_at`).
#[derive(Debug, async_graphql::SimpleObject)]
pub struct UserOrganizationMembershipResult {
  /// OU id.
  pub unit_id: ID,
  /// OU display name.
  pub unit_name: String,
  /// OU slug.
  pub unit_slug: String,
  /// Membership role: `reader` / `member` / `manager`.
  pub role: String,
  /// Membership source: `manual` / `import` / `oidc` / `ldap` / `scim`.
  pub source: String,
  /// Timestamp when the membership row was created.
  pub joined_at: DateTime<Utc>,
}

// ─── Workspace search result (P-AR-0-S03) ────────────────────────────────────

/// Lightweight workspace search hit returned by `adminSearchWorkspaces`.
///
/// Powers the admin workspace-picker (`P-AR-0-S03`). Includes the owner
/// snapshot (id + email) and every OU id this workspace is linked to —
/// regardless of relationship (`owner` / `managed` / `linked`).
#[derive(Debug, async_graphql::SimpleObject)]
pub struct WorkspaceSearchResult {
  /// Workspace id.
  pub id: ID,
  /// Workspace display name.
  pub name: String,
  /// Owner user id (nullable for orphaned/system-owned workspaces).
  pub owner_user_id: Option<ID>,
  /// Owner email snapshot (nullable when the owner user row was deleted).
  pub owner_email: Option<String>,
  /// All OU ids this workspace is linked to (any relationship).
  pub linked_ou_ids: Vec<ID>,
}

// ─── Server directory info ────────────────────────────────────────────────────

/// Info about a server-managed directory (storage, logs, git-sync repos, etc.).
#[derive(Debug, async_graphql::SimpleObject)]
pub struct ServerDirectory {
  /// Human-readable name, e.g. "Blob Storage".
  pub name: String,
  /// Absolute path on the server filesystem.
  pub path: String,
  /// Whether the directory currently exists.
  pub exists: bool,
  /// Total size of all files under this directory in bytes (0 if not exists).
  pub total_bytes: i64,
  /// Number of immediate subdirectories under this path (0 if not exists).
  pub entry_count: i64,
  /// Free bytes on the filesystem partition containing this path (0 if not exists).
  pub free_bytes: i64,
  /// Total capacity of the partition in bytes (0 if not exists).
  pub capacity_bytes: i64,
}

#[derive(async_graphql::Enum, Debug, Clone, Copy, PartialEq, Eq)]
pub enum AdminOidcDirectoryEntryState {
  Available,
  Ambiguous,
  Unavailable,
}

#[derive(SimpleObject)]
pub struct AdminOidcDirectoryEntry {
  /// Provider catalog identity, not the persisted providerGroup claim value.
  pub id: String,
  pub display_name: String,
  pub path: Option<String>,
  pub claim_value: Option<String>,
  pub state: AdminOidcDirectoryEntryState,
}

/// Entire catalog visible to the read account, not an audit of its permissions.
#[derive(SimpleObject)]
pub struct AdminOidcGroupDirectory {
  pub entries: Vec<AdminOidcDirectoryEntry>,
}

impl AdminUpdateDocumentMetadataFieldDefinitionInput {
  pub(super) fn into_patch(self, actor_id: Uuid) -> DocumentMetadataFieldDefinitionPatch {
    DocumentMetadataFieldDefinitionPatch {
      label: self.label,
      enabled: self.enabled,
      required_mode: self.required_mode,
      editable_by: self.editable_by,
      visible_in_header: self.visible_in_header,
      visible_in_properties: self.visible_in_properties,
      visible_in_lists: self.visible_in_lists,
      export_mode: self.export_mode,
      validation_config: self.validation_config,
      metadata: self.metadata,
      updated_by: Some(actor_id),
    }
  }
}

impl AdminUpsertDocumentMetadataValueDefinitionInput {
  pub(super) fn into_value(self) -> Result<DocumentMetadataValueDefinition> {
    Ok(DocumentMetadataValueDefinition {
      id: parse_admin_optional_uuid(self.id, "id")?.unwrap_or_else(Uuid::new_v4),
      field_key: self.field_key,
      key: self.key,
      label: self.label,
      description: self.description,
      color: self.color,
      icon: self.icon,
      sort_order: self.sort_order.unwrap_or(0),
      is_active: self.is_active.unwrap_or(true),
      metadata: self.metadata.unwrap_or_else(|| serde_json::json!({})),
    })
  }
}

impl AdminUpsertDocumentStatusSchemaInput {
  pub(super) fn into_schema(self) -> Result<DocumentStatusSchema> {
    Ok(DocumentStatusSchema {
      id: parse_admin_optional_uuid(self.id, "id")?.unwrap_or_else(Uuid::new_v4),
      key: self.key,
      label: self.label,
      description: self.description,
      complexity: self.complexity,
      // Admin-created schemas are custom unless explicitly marked as preset by seed/migration tooling.
      is_preset: self.is_preset.unwrap_or(false),
      is_active: self.is_active.unwrap_or(true),
      metadata: self.metadata.unwrap_or_else(|| serde_json::json!({})),
    })
  }
}

impl AdminUpsertDocumentStatusValueInput {
  pub(super) fn into_value(self) -> Result<DocumentStatusValue> {
    Ok(DocumentStatusValue {
      id: parse_admin_optional_uuid(self.id, "id")?.unwrap_or_else(Uuid::new_v4),
      schema_id: parse_admin_uuid(&self.schema_id, "schemaId")?,
      key: self.key,
      label: self.label,
      description: self.description,
      color: self.color,
      icon: self.icon,
      sort_order: self.sort_order.unwrap_or(0),
      terminal: self.terminal.unwrap_or(false),
      is_active: self.is_active.unwrap_or(true),
      okf_status: Default::default(),
      metadata: self.metadata.unwrap_or_else(|| serde_json::json!({})),
    })
  }
}

impl AdminUpsertDocumentStatusTransitionInput {
  pub(super) fn into_transition(self) -> Result<DocumentStatusTransition> {
    let sets_version_kind = self.sets_version_kind.as_deref().map(DocumentVersionKind::from);
    Ok(DocumentStatusTransition {
      from_status_id: parse_admin_uuid(&self.from_status_id, "fromStatusId")?,
      to_status_id: parse_admin_uuid(&self.to_status_id, "toStatusId")?,
      required_roles: self.required_roles.unwrap_or_default(),
      required_metadata_fields: self.required_metadata_fields.unwrap_or_default(),
      creates_version: self.creates_version.unwrap_or_else(|| "never".to_string()),
      sets_version_kind,
      date_enforcement: self.date_enforcement.unwrap_or_else(|| "warn".to_string()),
      metadata: self.metadata.unwrap_or_else(|| serde_json::json!({})),
    })
  }
}

impl AdminUpsertDocumentTypeInput {
  pub(super) fn into_type(self) -> Result<DocumentTypeDefinition> {
    Ok(DocumentTypeDefinition {
      id: parse_admin_optional_uuid(self.id, "id")?.unwrap_or_else(Uuid::new_v4),
      key: self.key,
      label: self.label,
      description: self.description,
      icon: self.icon,
      color: self.color,
      is_active: self.is_active.unwrap_or(true),
      is_suggested: self.is_suggested.unwrap_or(false),
    })
  }
}

impl AdminUpsertDocumentVersionPolicyInput {
  pub(super) fn into_policy(self, actor_id: Uuid) -> Result<DocumentVersionPolicy> {
    let workspace_id = parse_admin_optional_uuid(self.workspace_id, "workspaceId")?;
    if self.scope == "global" && workspace_id.is_some() {
      return Err(async_graphql::Error::new(
        "global document version policies must not set workspaceId",
      ));
    }
    if self.scope == "workspace" && workspace_id.is_none() {
      return Err(async_graphql::Error::new(
        "workspace document version policies require workspaceId",
      ));
    }
    let auto_version_on = self
      .auto_version_on
      .unwrap_or_default()
      .into_iter()
      .map(parse_admin_auto_version_trigger)
      .collect::<Result<Vec<_>>>()?;
    Ok(DocumentVersionPolicy {
      id: parse_admin_optional_uuid(self.id, "id")?.unwrap_or_else(Uuid::new_v4),
      scope: self.scope,
      workspace_id,
      name: self.name,
      is_default: self.is_default.unwrap_or(false),
      enabled_by_default: self.enabled_by_default.unwrap_or(false),
      scheme_preset: self.scheme_preset.unwrap_or_else(|| "simple_counter".to_string()),
      custom_pattern: self.custom_pattern,
      timezone_mode: self.timezone_mode.unwrap_or_else(|| "utc".to_string()),
      auto_version_on,
      retention_count: self.retention_count.unwrap_or(10),
      pin_manual_versions: self.pin_manual_versions.unwrap_or(false),
      pin_publish_versions: self.pin_publish_versions.unwrap_or(true),
      published_versions_protected: self.published_versions_protected.unwrap_or(true),
      export_versions_protected: self.export_versions_protected.unwrap_or(false),
      metadata_schema: self.metadata_schema.unwrap_or_else(|| serde_json::json!({})),
      created_by: Some(actor_id),
      created_at: Utc::now(),
      updated_by: Some(actor_id),
      updated_at: Utc::now(),
    })
  }
}
