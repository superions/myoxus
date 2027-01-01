//! async-graphql schema definition for the Myoxus API.
//!
//! Declares [`ApiSchema`] (the root async-graphql [`Schema`] type), the
//! [`ApiQueryRoot`] and [`ApiMutationRoot`] resolver roots, and all GraphQL
//! object/input/enum types used in the public API surface. Sub-modules handle
//! auth/user resolvers ([`auth`]), admin resolvers ([`admin`]), organization
//! resolvers ([`organization`]), and shared utilities ([`utils`]).

pub mod admin;
pub mod admin_config;
pub(crate) mod admin_dashboard;
pub mod api_key;
pub mod audit_types;
pub mod auth;
pub mod branding;
pub(crate) mod config;
pub(crate) mod copilot_context;
pub(crate) mod copilot_helpers;
pub mod dashboard_types;
pub(crate) mod doc_compat;
pub mod document_audit;
pub mod document_metadata;
pub mod document_metadata_policy;
pub mod document_version;
pub(crate) mod embedding;
pub mod error_types;
pub mod git_sync;
pub(crate) mod git_sync_helpers;
pub(crate) mod logging_helpers;
pub mod logging_types;
pub mod organization;
pub mod organization_lifecycle;
pub mod pdf_export;
pub mod pdf_font;
pub mod pdf_icc;
pub mod pdf_template_admin;
pub mod pdf_workspace;
pub mod template_registry;
pub mod template_slot_overrides;
mod transcription;
pub(crate) mod user_features;
pub mod utils;
pub mod workspace_types;

// Re-export moved types so existing `use crate::graphql::FooType` paths keep working.
pub use admin_dashboard::*;
pub use copilot_context::*;
use copilot_helpers::{create_copilot_system_job, fetch_transcription_job_for_owner, persist_workspace_file_removal};
pub use dashboard_types::*;
pub use doc_compat::*;
pub use embedding::*;
pub use logging_helpers::*;
pub use logging_types::*;
pub use user_features::*;
pub use workspace_types::*;

use async_graphql::{Context, EmptySubscription, ID, Result, Schema, Upload};
use chrono::{DateTime, Utc};
use std::sync::Arc;

use serde_json::json;
use uuid::Uuid;

pub type ApiSchema = Schema<ApiQueryRoot, ApiMutationRoot, EmptySubscription>;

// Billing types are defined for schema compatibility but not actively used.
// Per project rules, billing is permanently out of scope. These types exist
// solely so that the GraphQL schema matches what the client expects — the
// resolvers return neutral/stub values (see `neutral_subscription()`).
#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
pub enum SubscriptionPlanType {
  #[graphql(name = "AI")]
  AI,
  #[graphql(name = "Enterprise")]
  Enterprise,
  #[graphql(name = "Free")]
  Free,
  #[graphql(name = "Pro")]
  Pro,
  #[graphql(name = "SelfHosted")]
  SelfHosted,
  #[graphql(name = "SelfHostedTeam")]
  SelfHostedTeam,
  #[graphql(name = "Team")]
  Team,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
pub enum SubscriptionRecurringType {
  #[graphql(name = "Lifetime")]
  Lifetime,
  #[graphql(name = "Monthly")]
  Monthly,
  #[graphql(name = "Yearly")]
  Yearly,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
pub enum SubscriptionStatusType {
  #[graphql(name = "Active")]
  Active,
  #[graphql(name = "Canceled")]
  Canceled,
  #[graphql(name = "Incomplete")]
  Incomplete,
  #[graphql(name = "IncompleteExpired")]
  IncompleteExpired,
  #[graphql(name = "PastDue")]
  PastDue,
  #[graphql(name = "Paused")]
  Paused,
  #[graphql(name = "Trialing")]
  Trialing,
  #[graphql(name = "Unpaid")]
  Unpaid,
}

#[derive(async_graphql::Enum, Copy, Clone, Eq, PartialEq)]
pub enum SubscriptionVariantType {
  #[graphql(name = "EA")]
  EA,
  #[graphql(name = "Onetime")]
  Onetime,
}

#[derive(async_graphql::SimpleObject, Clone)]
pub struct SubscriptionPriceType {
  pub r#type: String,
  pub plan: SubscriptionPlanType,
  pub currency: String,
  pub amount: Option<i32>,
  pub yearly_amount: Option<i32>,
  pub lifetime_amount: Option<i32>,
}

#[derive(async_graphql::SimpleObject, Clone)]
pub struct SubscriptionType {
  pub id: String,
  pub status: SubscriptionStatusType,
  pub plan: SubscriptionPlanType,
  pub recurring: SubscriptionRecurringType,
  pub start: DateTime<Utc>,
  pub end: Option<DateTime<Utc>>,
  pub next_bill_at: Option<DateTime<Utc>>,
  pub canceled_at: Option<DateTime<Utc>>,
  pub variant: Option<SubscriptionVariantType>,
  pub created_at: DateTime<Utc>,
  pub updated_at: DateTime<Utc>,
}

#[derive(async_graphql::SimpleObject, Clone)]
pub struct LicenseType {
  pub expired_at: Option<DateTime<Utc>>,
  pub installed_at: DateTime<Utc>,
  pub quantity: i32,
  pub recurring: SubscriptionRecurringType,
  pub validated_at: DateTime<Utc>,
  pub variant: Option<SubscriptionVariantType>,
}

/// One authentication method in the server-owned setup diagnosis.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct AuthMethodCapabilityType {
  pub method: String,
  pub supported: bool,
  pub usable: bool,
  pub reason_code: Option<String>,
}

/// Locale-neutral operational finding. Clients own visible translations.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct ServerSetupFindingType {
  pub code: String,
  pub severity: String,
}

/// Persisted wizard completion and current operational readiness.
#[derive(async_graphql::SimpleObject, Clone)]
pub struct ServerSetupStatusType {
  pub setup_completed: bool,
  pub operational_ready: bool,
  pub bootstrap_available: bool,
  pub auth_methods: Vec<AuthMethodCapabilityType>,
  pub findings: Vec<ServerSetupFindingType>,
  /// Compatibility alias for clients predating setup/readiness separation.
  #[graphql(deprecation = "use setupCompleted")]
  pub is_configured: bool,
  /// Compatibility code projection; new clients should consume findings.
  #[graphql(deprecation = "use findings")]
  pub missing_critical: Vec<String>,
  /// Compatibility code projection; new clients should consume findings.
  #[graphql(deprecation = "use findings")]
  pub warnings: Vec<String>,
}

#[derive(async_graphql::InputObject)]
pub struct CreateCheckoutSessionInput {
  pub args: Option<serde_json::Value>,
  pub coupon: Option<String>,
  pub idempotency_key: Option<String>,
  pub plan: Option<SubscriptionPlanType>,
  pub recurring: Option<SubscriptionRecurringType>,
  pub success_callback_link: String,
  pub variant: Option<SubscriptionVariantType>,
}

fn subscription_plan_from_config(plan: &crate::config::BillingPlan) -> SubscriptionPlanType {
  match plan {
    crate::config::BillingPlan::AI => SubscriptionPlanType::AI,
    crate::config::BillingPlan::Enterprise => SubscriptionPlanType::Enterprise,
    crate::config::BillingPlan::Free => SubscriptionPlanType::Free,
    crate::config::BillingPlan::Pro => SubscriptionPlanType::Pro,
    crate::config::BillingPlan::SelfHosted => SubscriptionPlanType::SelfHosted,
    crate::config::BillingPlan::SelfHostedTeam => SubscriptionPlanType::SelfHostedTeam,
    crate::config::BillingPlan::Team => SubscriptionPlanType::Team,
  }
}

fn subscription_recurring_from_config(recurring: &crate::config::BillingRecurring) -> SubscriptionRecurringType {
  match recurring {
    crate::config::BillingRecurring::Lifetime => SubscriptionRecurringType::Lifetime,
    crate::config::BillingRecurring::Monthly => SubscriptionRecurringType::Monthly,
    crate::config::BillingRecurring::Yearly => SubscriptionRecurringType::Yearly,
  }
}

fn subscription_status_from_config(status: &crate::config::BillingStatus) -> SubscriptionStatusType {
  match status {
    crate::config::BillingStatus::Active => SubscriptionStatusType::Active,
    crate::config::BillingStatus::Canceled => SubscriptionStatusType::Canceled,
    crate::config::BillingStatus::Incomplete => SubscriptionStatusType::Incomplete,
    crate::config::BillingStatus::IncompleteExpired => SubscriptionStatusType::IncompleteExpired,
    crate::config::BillingStatus::PastDue => SubscriptionStatusType::PastDue,
    crate::config::BillingStatus::Paused => SubscriptionStatusType::Paused,
    crate::config::BillingStatus::Trialing => SubscriptionStatusType::Trialing,
    crate::config::BillingStatus::Unpaid => SubscriptionStatusType::Unpaid,
  }
}

fn subscription_variant_from_config(
  variant: &Option<crate::config::BillingVariant>,
) -> Option<SubscriptionVariantType> {
  match variant {
    Some(crate::config::BillingVariant::EA) => Some(SubscriptionVariantType::EA),
    Some(crate::config::BillingVariant::Onetime) => Some(SubscriptionVariantType::Onetime),
    None => None,
  }
}

fn join_origin_url(origin: &str, path: &str) -> String {
  if path.starts_with("http://") || path.starts_with("https://") {
    return path.to_string();
  }
  let origin = origin.trim_end_matches('/');
  let path = if path.starts_with('/') {
    path.to_string()
  } else {
    format!("/{path}")
  };
  format!("{origin}{path}")
}

/// L-03: Creates a synthetic SubscriptionType stub for client compatibility.
///
/// Billing/payment/subscription mechanics are permanently out of scope for this
/// project, but the frontend clients expect `subscription` fields on UserType
/// and WorkspaceType.  This function returns a neutral stub object with
/// plausible-looking values so the client schema contract is satisfied without
/// any real billing backend.
fn neutral_subscription(
  id: String,
  plan: SubscriptionPlanType,
  recurring: SubscriptionRecurringType,
  status: SubscriptionStatusType,
  variant: Option<SubscriptionVariantType>,
) -> SubscriptionType {
  let now = Utc::now();
  SubscriptionType {
    id,
    status,
    plan,
    recurring,
    start: now,
    end: None,
    next_bill_at: None,
    canceled_at: if status == SubscriptionStatusType::Canceled {
      Some(now)
    } else {
      None
    },
    variant,
    created_at: now,
    updated_at: now,
  }
}

pub struct ApiQueryRoot;

#[async_graphql::Object]
impl ApiQueryRoot {
  #[graphql(name = "gitSyncSchedulePreview")]
  async fn git_sync_schedule_preview(
    &self,
    ctx: &Context<'_>,
    cron: String,
    #[graphql(name = "cronTimezone")] cron_timezone: String,
    count: Option<i32>,
  ) -> Result<Vec<git_sync::GitSyncScheduleOccurrenceType>> {
    git_sync_helpers::git_sync_schedule_preview(ctx, cron, cron_timezone, count).await
  }

  #[graphql(name = "gitSyncTimezones")]
  async fn git_sync_timezones(&self, ctx: &Context<'_>) -> Result<Vec<String>> {
    let _ = crate::graphql::utils::require_session(ctx).await?;
    Ok(myoxus_domain::timezone::IanaZone::names().map(str::to_owned).collect())
  }

  async fn auth(&self) -> auth::QueryRoot {
    auth::QueryRoot
  }

  /// Read authoritative metadata and protection state for a native `WordDocument`.
  async fn word_doc_info(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
  ) -> Result<auth::word_doc::WordDocInfoType> {
    auth::word_doc::word_doc_info(ctx, workspace_id, doc_id).await
  }

  /// MCP API key management queries.
  async fn api_keys(&self) -> api_key::ApiKeyQueryRoot {
    api_key::ApiKeyQueryRoot
  }

  /// List the current user's MCP API keys (root-level alias).
  async fn list_api_keys(&self, ctx: &Context<'_>) -> Result<Vec<api_key::ApiKeyType>> {
    api_key::ApiKeyQueryRoot.list_api_keys(ctx).await
  }

  // Root-level aliases keep legacy GraphQL compatibility while `auth { ... }` remains available.
  async fn server_config(&self, ctx: &Context<'_>) -> Result<auth::ServerConfigType> {
    auth::QueryRoot.server_config(ctx).await
  }

  /// Public, cache-free Browser Web update policy.
  async fn client_update_control(&self, ctx: &Context<'_>) -> Result<auth::ClientUpdateControlType> {
    auth::QueryRoot.client_update_control(ctx).await
  }

  async fn current_user(&self, ctx: &Context<'_>) -> Result<Option<auth::UserType>> {
    auth::QueryRoot.current_user(ctx).await
  }

  async fn active_sessions(&self, ctx: &Context<'_>) -> Result<Vec<auth::ActiveSessionType>> {
    auth::QueryRoot.active_sessions(ctx).await
  }

  /// Existing catalog themes selectable for the canonical personal workspace.
  async fn personal_workspace_theme_catalog(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<branding::PersonalWorkspaceThemeOptionType>> {
    branding::PersonalWorkspaceThemeQueryRoot
      .personal_workspace_theme_catalog(ctx, workspace_id)
      .await
  }

  /// Effective catalog-theme selection for the canonical personal workspace.
  async fn personal_workspace_theme_selection(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<branding::PersonalWorkspaceThemeSelectionType> {
    branding::PersonalWorkspaceThemeQueryRoot
      .personal_workspace_theme_selection(ctx, workspace_id)
      .await
  }

  /// Caller-scoped: organisation units in which the current session user is
  /// a member (any role). Used by manager-scope UIs in web/admin frontends.
  async fn my_organization_units(&self, ctx: &Context<'_>) -> Result<Vec<organization::OrganizationUnitTypeOutput>> {
    organization::OrganizationQueryRoot.my_organization_units(ctx).await
  }

  /// Caller-scoped: workspaces accessible via the user's OU memberships.
  async fn my_organization_unit_workspaces(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<organization::MyOrganizationUnitWorkspace>> {
    organization::OrganizationManagerQueryRoot
      .my_organization_unit_workspaces(ctx)
      .await
  }

  /// Caller-scoped: project-creation policy gate. `unitId=null` queries
  /// the root-policy.
  async fn can_create_organization_project(
    &self,
    ctx: &Context<'_>,
    unit_id: Option<ID>,
  ) -> Result<organization::ProjectCreationDecisionEnum> {
    organization::OrganizationManagerQueryRoot
      .can_create_organization_project(ctx, unit_id)
      .await
  }

  /// Caller-scoped: workspace-creation policy gate for a specific OU.
  async fn can_create_workspace_in_organization_unit(&self, ctx: &Context<'_>, unit_id: ID) -> Result<bool> {
    organization::OrganizationManagerQueryRoot
      .can_create_workspace_in_organization_unit(ctx, unit_id)
      .await
  }

  /// Caller-scoped: members of an OU the user manages (manager-only).
  async fn my_organization_unit_members(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
  ) -> Result<Vec<organization::OrganizationUnitMemberType>> {
    organization::OrganizationManagerQueryRoot
      .my_organization_unit_members(ctx, unit_id)
      .await
  }

  /// Caller-scoped audit log for an OU managed by the current actor.
  /// Manager-only; filters on `target_unit_id = unit_id`. See ORG-G-06.
  async fn my_organization_audit_log(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    skip: Option<i64>,
    take: Option<i64>,
  ) -> Result<Vec<crate::graphql::audit_types::AdminAuditLogEntryType>> {
    organization::OrganizationManagerQueryRoot
      .my_organization_audit_log(ctx, unit_id, skip, take)
      .await
  }

  /// P-AR-0-S01: Free-text search over OUs (`name`/`slug` ILIKE).
  /// Admin sees all hits, non-admin sees only OUs they are a member of.
  /// Forwarder for `OrganizationManagerQueryRoot::search_organization_units`.
  async fn search_organization_units(
    &self,
    ctx: &Context<'_>,
    query: String,
    limit: Option<i32>,
  ) -> Result<Vec<organization::OrganizationUnitSearchResult>> {
    organization::OrganizationManagerQueryRoot
      .search_organization_units(ctx, query, limit)
      .await
  }

  /// P-AR-0-S02: Manager-scoped user search. Permission gate:
  /// `is_manager_for_unit(caller, unitId)`. Forwarder for
  /// `OrganizationManagerQueryRoot::manager_search_users`.
  async fn manager_search_users(
    &self,
    ctx: &Context<'_>,
    query: String,
    unit_id: ID,
    limit: Option<i32>,
  ) -> Result<Vec<organization::ManagerUserSearchResult>> {
    organization::OrganizationManagerQueryRoot
      .manager_search_users(ctx, query, unit_id, limit)
      .await
  }

  /// Return structured error metadata for a given error name (introspection/documentation).
  async fn error(&self, name: error_types::ErrorNames) -> error_types::ErrorDataUnion {
    error_types::resolve_error(name)
  }

  /// Check server setup status for admin setup wizard (P91-CFG-C-01).
  /// Reports whether critical configuration is complete.
  /// Accessible by any authenticated user (for setup wizard redirect logic).
  async fn server_setup_status(&self, ctx: &Context<'_>) -> Result<ServerSetupStatusType> {
    admin_dashboard::server_setup_status(ctx).await
  }

  async fn user(&self, ctx: &Context<'_>, email: String) -> Result<Option<auth::UserOrLimitedUser>> {
    auth::QueryRoot.user(ctx, email).await
  }

  async fn public_user_by_id(&self, ctx: &Context<'_>, id: String) -> Result<Option<auth::PublicUserType>> {
    auth::QueryRoot.public_user_by_id(ctx, id).await
  }

  async fn oauth_providers(&self, ctx: &Context<'_>) -> Result<Vec<auth::OAuthProviderType>> {
    auth::QueryRoot.oauth_providers(ctx).await
  }

  #[graphql(deprecation = "use currentUser.revealedAccessTokens")]
  async fn revealed_access_tokens(&self, ctx: &Context<'_>) -> Result<Vec<auth::RevealedAccessToken>> {
    auth::QueryRoot.revealed_access_tokens(ctx).await
  }

  async fn workspaces(&self, ctx: &Context<'_>) -> Result<Vec<auth::WorkspaceType>> {
    auth::QueryRoot.workspaces(ctx).await
  }

  async fn workspace_import(&self, ctx: &Context<'_>, workspace_import_id: ID) -> Result<auth::WorkspaceImportType> {
    auth::QueryRoot.workspace_import(ctx, workspace_import_id).await
  }

  /// Actor-scoped, redacted durable XWS status.
  async fn workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<auth::WorkspaceContentOperationType> {
    auth::QueryRoot.workspace_content_operation(ctx, operation_id).await
  }

  /// Resolve an old XWS route without exposing a target the actor cannot read.
  async fn workspace_content_redirect(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceContentRedirectInput,
  ) -> Result<Option<auth::WorkspaceContentRedirectType>> {
    auth::QueryRoot.workspace_content_redirect(ctx, input).await
  }

  async fn workspace_linked_folder(
    &self,
    ctx: &Context<'_>,
    workspace_id: Uuid,
    #[graphql(validator(min_length = 1, max_length = 512))] folder_id: String,
    include_children: bool,
  ) -> Result<Option<auth::WorkspaceLinkedFolder>> {
    auth::QueryRoot
      .workspace_linked_folder(ctx, workspace_id, folder_id, include_children)
      .await
  }

  async fn preview_legacy_database_migration(
    &self,
    ctx: &Context<'_>,
    input: auth::database::LegacyDatabaseMigrationInput,
  ) -> Result<auth::database::LegacyDatabaseMigrationPlanObjectType> {
    auth::QueryRoot.preview_legacy_database_migration(ctx, input).await
  }

  #[graphql(name = "serverUsers")]
  async fn server_users(
    &self,
    ctx: &Context<'_>,
    search: String,
    skip: Option<i32>,
    take: Option<i32>,
  ) -> Result<Vec<auth::ServerUserSearchResult>> {
    auth::QueryRoot.server_users(ctx, search, skip, take).await
  }

  async fn workspace(
    &self,
    ctx: &Context<'_>,
    id: String,
    #[graphql(name = "docId")] doc_id: Option<String>,
  ) -> Result<Option<auth::WorkspaceType>> {
    auth::QueryRoot.workspace(ctx, id, doc_id).await
  }

  async fn workspace_role_permissions(&self, ctx: &Context<'_>, id: String) -> Result<auth::WorkspaceRolePermissions> {
    auth::QueryRoot.workspace_role_permissions(ctx, id).await
  }

  #[allow(clippy::too_many_arguments)]
  async fn search(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    query: String,
    language: Option<String>,
    skip: Option<i32>,
    take: Option<i32>,
    sort_by: Option<auth::SearchSortByType>,
    sort_direction: Option<auth::SortDirectionType>,
    #[graphql(name = "useSemanticSearch")] use_semantic_search: Option<bool>,
  ) -> Result<Vec<auth::SearchDocType>> {
    auth::QueryRoot
      .search(
        ctx,
        workspace_id,
        query,
        language,
        skip,
        take,
        sort_by,
        sort_direction,
        use_semantic_search,
      )
      .await
  }

  #[allow(clippy::too_many_arguments)]
  async fn search_docs(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    query: String,
    language: Option<String>,
    skip: Option<i32>,
    take: Option<i32>,
    sort_by: Option<auth::SearchSortByType>,
    sort_direction: Option<auth::SortDirectionType>,
    #[graphql(name = "useSemanticSearch")] use_semantic_search: Option<bool>,
  ) -> Result<Vec<auth::SearchDocType>> {
    auth::QueryRoot
      .search_docs(
        ctx,
        workspace_id,
        query,
        language,
        skip,
        take,
        sort_by,
        sort_direction,
        use_semantic_search,
      )
      .await
  }

  async fn aggregate(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    query: String,
    language: Option<String>,
  ) -> Result<auth::SearchAggregateType> {
    auth::QueryRoot.aggregate(ctx, workspace_id, query, language).await
  }

  async fn calendar_providers(&self, ctx: &Context<'_>) -> Result<Vec<String>> {
    auth::QueryRoot.calendar_providers(ctx).await
  }

  #[graphql(name = "calendarCalDAVProviders")]
  async fn calendar_caldav_providers(&self, ctx: &Context<'_>) -> Result<Vec<String>> {
    auth::QueryRoot.calendar_caldav_providers(ctx).await
  }

  async fn calendar_accounts(&self, ctx: &Context<'_>) -> Result<Vec<auth::CalendarAccountType>> {
    auth::QueryRoot.calendar_accounts(ctx).await
  }

  async fn calendar_events(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
  ) -> Result<Vec<auth::CalendarEventType>> {
    auth::QueryRoot.calendar_events(ctx, workspace_id, from, to).await
  }

  /// Resolve a single workspace event by its stable local identifier.
  async fn calendar_event(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    event_id: String,
  ) -> Result<Option<auth::CalendarEventType>> {
    auth::QueryRoot.calendar_event(ctx, workspace_id, event_id).await
  }

  async fn workspace_calendars(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Vec<auth::WorkspaceCalendarType>> {
    auth::QueryRoot.workspace_calendars(ctx, workspace_id).await
  }

  /// Authored native series, independent of their current projected window.
  async fn workspace_calendar_series(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Vec<auth::CalendarEventType>> {
    auth::QueryRoot.workspace_calendar_series(ctx, workspace_id).await
  }

  /// Privacy-hardened per-member availability + deterministic slot suggestions (MSA10-03).
  async fn calendar_scheduling_availability(
    &self,
    ctx: &Context<'_>,
    input: auth::CalendarSchedulingAvailabilityInput,
  ) -> Result<auth::CalendarSchedulingAvailabilityResultGql> {
    auth::QueryRoot.calendar_scheduling_availability(ctx, input).await
  }

  /// Query free/busy information for workspace members (P90-CAL-H-07).
  async fn calendar_free_busy(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    user_ids: Vec<String>,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
  ) -> Result<Vec<auth::UserFreeBusy>> {
    auth::QueryRoot
      .calendar_free_busy(ctx, workspace_id, user_ids, from, to)
      .await
  }

  // ── Native-calendar queries (P-JCAL-SERVER-03-C) ─────────────────────────

  /// List workspace event tags (P-JCAL-SERVER-03).
  async fn calendar_event_tags(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Vec<auth::CalendarEventTagType>> {
    auth::QueryRoot.calendar_event_tags(ctx, workspace_id).await
  }

  /// Get workspace calendar settings (writeback target + default reminder).
  async fn workspace_calendar_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<Option<auth::WorkspaceCalendarSettingsType>> {
    auth::QueryRoot.workspace_calendar_settings(ctx, workspace_id).await
  }

  /// Export workspace-native events as an ICS string (P-JCAL-SERVER-07-A).
  async fn export_workspace_calendar_ics(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    from: chrono::DateTime<chrono::Utc>,
    to: chrono::DateTime<chrono::Utc>,
  ) -> Result<String> {
    auth::QueryRoot
      .export_workspace_calendar_ics(ctx, workspace_id, from, to)
      .await
  }

  async fn comment_threads(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    filter: Option<auth::CommentThreadFilterType>,
    skip: Option<i32>,
    take: Option<i32>,
  ) -> Result<Vec<auth::CommentType>> {
    auth::QueryRoot
      .comment_threads(ctx, workspace_id, doc_id, filter, skip, take)
      .await
  }

  async fn comment_replies(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    parent_comment_id: String,
    skip: Option<i32>,
    take: Option<i32>,
  ) -> Result<Vec<auth::CommentType>> {
    auth::QueryRoot
      .comment_replies(ctx, workspace_id, doc_id, parent_comment_id, skip, take)
      .await
  }

  async fn comment_edit_history(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    comment_id: String,
    skip: Option<i32>,
    take: Option<i32>,
  ) -> Result<Vec<auth::CommentEditHistoryType>> {
    auth::QueryRoot
      .comment_edit_history(ctx, workspace_id, doc_id, comment_id, skip, take)
      .await
  }

  async fn get_invite_info(&self, ctx: &Context<'_>, invite_id: String) -> Result<auth::InvitationType> {
    auth::QueryRoot.get_invite_info(ctx, invite_id).await
  }

  async fn admin(&self) -> admin::AdminRoot {
    admin::AdminRoot
  }

  // Billing/payment compatibility surface with neutral, non-restrictive values.
  async fn prices(&self, ctx: &Context<'_>) -> Result<Vec<SubscriptionPriceType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    Ok(vec![SubscriptionPriceType {
      r#type: billing.prices.type_name.clone(),
      plan: subscription_plan_from_config(&billing.plan),
      currency: billing.currency.clone(),
      amount: billing.prices.amount,
      yearly_amount: billing.prices.yearly_amount,
      lifetime_amount: billing.prices.lifetime_amount,
    }])
  }

  async fn apply_doc_updates(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    op: String,
    updates: String,
  ) -> Result<String> {
    apply_doc_updates_impl(ctx, workspace_id, doc_id, op, updates).await
  }

  async fn query_workspace_embedding_status(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
  ) -> Result<ContextWorkspaceEmbeddingStatusType> {
    embedding::query_workspace_embedding_status(ctx, workspace_id).await
  }

  /// Admin-only: disk usage for the git sync mirror repository directory.
  async fn git_sync_storage_usage(&self, ctx: &Context<'_>) -> Result<GitSyncStorageUsageType> {
    git_sync_helpers::git_sync_storage_usage(ctx).await
  }

  /// Admin-only: list persisted SSH host-key pins used by Git-Sync.
  #[tracing::instrument(skip(self, ctx))]
  #[graphql(name = "gitSyncSshHostKeys")]
  async fn git_sync_ssh_host_keys(&self, ctx: &Context<'_>) -> Result<Vec<git_sync::GitSyncSshHostKeyType>> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    let keys = store
      .list_ssh_host_keys()
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to list SSH host keys: {e}")))?;
    Ok(keys.into_iter().map(git_sync::map_ssh_host_key).collect())
  }

  /// Poll the status of a PDF export job.
  async fn pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<pdf_export::PdfExportJobType> {
    pdf_export::PdfExportQueryRoot.pdf_export_job(ctx, job_id).await
  }

  /// List recent PDF export jobs for a document. Workspace-read protected.
  async fn document_pdf_export_history(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    limit: Option<i32>,
  ) -> Result<Vec<pdf_export::PdfExportHistoryEntryType>> {
    pdf_export::PdfExportQueryRoot
      .document_pdf_export_history(ctx, workspace_id, doc_id, limit)
      .await
  }

  /// Read the committed content revision used to confirm a history restore.
  async fn document_history_revision(&self, ctx: &Context<'_>, workspace_id: ID, doc_id: ID) -> Result<String> {
    document_version::DocumentVersionQueryRoot
      .document_history_revision(ctx, workspace_id, doc_id)
      .await
  }

  /// List user-visible named versions for a document.
  async fn document_versions(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
  ) -> Result<Vec<document_version::DocumentVersionType>> {
    document_version::DocumentVersionQueryRoot
      .document_versions(ctx, workspace_id, doc_id)
      .await
  }

  /// Fetch one named document version by id.
  async fn document_version(&self, ctx: &Context<'_>, id: ID) -> Result<Option<document_version::DocumentVersionType>> {
    document_version::DocumentVersionQueryRoot
      .document_version(ctx, id)
      .await
  }

  /// Compute a diff between two named document versions.
  async fn document_version_diff(
    &self,
    ctx: &Context<'_>,
    from_id: ID,
    to_id: ID,
  ) -> Result<document_version::DocumentVersionDiffType> {
    document_version::DocumentVersionQueryRoot
      .document_version_diff(ctx, from_id, to_id)
      .await
  }

  /// Fetch per-document versioning settings for the PDF export picker.
  async fn document_versioning_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
  ) -> Result<document_version::DocumentVersioningSettingsType> {
    document_version::DocumentVersionQueryRoot
      .document_versioning_settings(ctx, workspace_id, doc_id)
      .await
  }

  async fn workspace_history_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<document_version::WorkspaceHistorySettingsType> {
    document_version::DocumentVersionQueryRoot
      .workspace_history_settings(ctx, workspace_id)
      .await
  }

  /// List global/workspace versioning policies selectable in workspace settings.
  async fn document_version_policies(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<document_version::DocumentVersionPolicyType>> {
    document_version::DocumentVersionQueryRoot
      .document_version_policies(ctx, workspace_id)
      .await
  }

  async fn document_metadata_field_definitions(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<document_metadata_policy::DocumentMetadataFieldDefinitionType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_metadata_field_definitions(ctx)
      .await
  }

  async fn document_metadata_value_definitions(
    &self,
    ctx: &Context<'_>,
    field_key: String,
  ) -> Result<Vec<document_metadata_policy::DocumentMetadataValueDefinitionType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_metadata_value_definitions(ctx, field_key)
      .await
  }

  async fn document_status_schemas(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<document_metadata_policy::DocumentStatusSchemaType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_status_schemas(ctx)
      .await
  }

  async fn document_status_values(
    &self,
    ctx: &Context<'_>,
    schema_key: String,
  ) -> Result<Vec<document_metadata_policy::DocumentStatusValueType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_status_values(ctx, schema_key)
      .await
  }

  async fn document_types(
    &self,
    ctx: &Context<'_>,
  ) -> Result<Vec<document_metadata_policy::DocumentTypeDefinitionType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_types(ctx)
      .await
  }

  async fn workspace_document_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Option<document_metadata_policy::WorkspaceDocumentSettingsType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .workspace_document_settings(ctx, workspace_id)
      .await
  }

  async fn document_metadata_index(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<Vec<document_metadata_policy::DocumentMetadataIndexRowType>> {
    document_metadata_policy::DocumentMetadataPolicyQueryRoot
      .document_metadata_index(ctx, workspace_id)
      .await
  }

  async fn document_field_catalog(&self, ctx: &Context<'_>) -> Result<document_metadata::DocumentFieldCatalogType> {
    document_metadata::DocumentMetadataQueryRoot
      .document_field_catalog(ctx)
      .await
  }

  async fn document_field_output(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    fields: async_graphql::Json<serde_json::Value>,
  ) -> Result<Vec<String>> {
    document_metadata::DocumentMetadataQueryRoot
      .document_field_output(ctx, workspace_id, doc_id, fields)
      .await
  }

  async fn document_field_presentations(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    fields: async_graphql::Json<serde_json::Value>,
  ) -> Result<Vec<document_metadata::DocumentFieldPresentationType>> {
    document_metadata::DocumentMetadataQueryRoot
      .document_field_presentations(ctx, workspace_id, doc_id, fields)
      .await
  }

  async fn document_metadata(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    requested_projection_mode: Option<document_metadata::DocumentMetadataProjectionModeType>,
  ) -> Result<document_metadata::DocumentMetadataType> {
    document_metadata::DocumentMetadataQueryRoot
      .document_metadata(ctx, workspace_id, doc_id, requested_projection_mode)
      .await
  }

  async fn document_review_planning(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
  ) -> Result<document_metadata::DocumentReviewPlanningType> {
    document_metadata::DocumentMetadataQueryRoot
      .document_review_planning(ctx, workspace_id, doc_id)
      .await
  }

  async fn document_metadata_validation(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    action: Option<document_metadata::DocumentMetadataValidationActionType>,
  ) -> Result<document_metadata::DocumentMetadataValidationType> {
    document_metadata::DocumentMetadataQueryRoot
      .document_metadata_validation(ctx, workspace_id, doc_id, action)
      .await
  }

  /// Render a template preview PDF with representative document content.
  ///
  /// Admins call this without `workspaceId`; workspace clients must pass
  /// `workspaceId`, which restricts access to templates assigned to that
  /// workspace.
  async fn pdf_template_preview_pdf(
    &self,
    ctx: &Context<'_>,
    template_id: String,
    locale: Option<String>,
    workspace_id: Option<String>,
  ) -> Result<String> {
    pdf_export::PdfExportQueryRoot
      .pdf_template_preview_pdf(ctx, template_id, locale, workspace_id)
      .await
  }

  /// P-PDF-TPL-10-01: list PDF templates assigned to a workspace.
  /// Members-only — non-members of `workspace_id` are rejected.
  async fn available_pdf_templates(
    &self,
    ctx: &Context<'_>,
    workspace_id: async_graphql::ID,
    locale: Option<String>,
  ) -> Result<Vec<pdf_workspace::PdfTemplatePublic>> {
    pdf_workspace::PdfWorkspaceQueryRoot
      .available_pdf_templates(ctx, workspace_id, locale)
      .await
  }

  /// Workspace document-branding profile (audit fields stripped).
  /// Members-only.
  async fn document_branding_profile(
    &self,
    ctx: &Context<'_>,
    workspace_id: async_graphql::ID,
  ) -> Result<pdf_workspace::DocumentBrandingProfilePublic> {
    pdf_workspace::PdfWorkspaceQueryRoot
      .document_branding_profile(ctx, workspace_id)
      .await
  }

  /// Per-workspace export-time defaults (default template, locale, paper size,
  /// color profile, image quality, ligatures). Members-only.
  async fn pdf_export_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: async_graphql::ID,
  ) -> Result<pdf_workspace::PdfExportSettings> {
    pdf_workspace::PdfWorkspaceQueryRoot
      .pdf_export_settings(ctx, workspace_id)
      .await
  }
}

pub struct ApiMutationRoot;

#[derive(async_graphql::InputObject, Clone)]
pub struct ManageUserInput {
  #[graphql(validator(max_length = 255))]
  pub email: Option<String>,
  #[graphql(validator(max_length = 255))]
  pub name: Option<String>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct CreateUserInput {
  #[graphql(validator(max_length = 255))]
  pub email: String,
  #[graphql(validator(max_length = 255))]
  pub name: Option<String>,
  #[graphql(validator(max_length = 255))]
  pub password: Option<String>,
}

#[derive(async_graphql::InputObject, Clone)]
pub struct ImportUsersInput {
  pub users: Vec<CreateUserInput>,
}

#[derive(async_graphql::SimpleObject, Clone)]
#[graphql(name = "UserImportFailedType")]
pub struct UserImportFailedType {
  pub email: String,
  pub error: String,
}

#[derive(async_graphql::Union)]
#[graphql(name = "UserImportResultType")]
pub enum UserImportResultType {
  User(auth::UserType),
  Failed(UserImportFailedType),
}

#[async_graphql::Object]
impl ApiMutationRoot {
  /// Create an empty, server-backed workbook and return its document key.
  async fn create_workbook(
    &self,
    ctx: &Context<'_>,
    input: auth::workbook::command::CreateWorkbookInput,
  ) -> Result<String> {
    auth::workbook::command::create(ctx, input).await
  }

  async fn bind_calc_range(&self, ctx: &Context<'_>, input: auth::workbook::BindCalcRangeInput) -> Result<String> {
    auth::workbook::bind(ctx, input).await
  }

  async fn execute_workbook_command(
    &self,
    ctx: &Context<'_>,
    input: auth::workbook::command::WorkbookCommandInput,
  ) -> async_graphql::Result<auth::workbook::command::WorkbookCommandResult> {
    auth::workbook::command::execute(ctx, input).await
  }

  /// Create a blank native `WordDocument` (`Textdokument`) with locale paper
  /// defaults and active branding font.
  async fn create_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::CreateWordDocInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::create_word_doc(ctx, input).await
  }

  /// Rename a native `WordDocument` (`docs.title` + workspace root) without
  /// mutating original package bytes when `edited = false`.
  async fn rename_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::RenameWordDocInput,
  ) -> Result<auth::word_doc::RenameWordDocResultType> {
    auth::word_doc::rename_word_doc(ctx, input).await
  }

  /// Duplicate a native `WordDocument` (or strip signatures/protection via
  /// `editCopy: true`) without copying comments.
  async fn duplicate_word_doc(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::DuplicateWordDocInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::duplicate_word_doc(ctx, input).await
  }

  /// Instantiate a clean editable `WordDocument` from a `.dotx` or workspace
  /// Word template, resetting `CoreProps` and stripping comments/protection.
  async fn instantiate_word_doc_template(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::InstantiateWordDocTemplateInput,
  ) -> Result<auth::word_doc::WordDocMutationResultType> {
    auth::word_doc::instantiate_word_doc_template(ctx, input).await
  }

  /// Verify a Word document protection password in zeroized memory and
  /// permanently clear `w:documentProtection` with a durable audit record.
  async fn unlock_word_doc_protection(
    &self,
    ctx: &Context<'_>,
    input: auth::word_doc::UnlockWordDocProtectionInput,
  ) -> Result<auth::word_doc::UnlockWordDocProtectionResultType> {
    auth::word_doc::unlock_word_doc_protection(ctx, input).await
  }

  /// Admin operations sub-root. All admin mutations are accessible via this field.
  async fn admin(&self) -> admin::AdminRoot {
    admin::AdminRoot
  }

  async fn auth(&self) -> auth::MutationRoot {
    auth::MutationRoot
  }

  /// Select an existing server-owned theme for the canonical personal workspace.
  async fn set_personal_workspace_theme(
    &self,
    ctx: &Context<'_>,
    input: branding::SetPersonalWorkspaceThemeInput,
  ) -> Result<branding::PersonalWorkspaceThemeSelectionType> {
    branding::PersonalWorkspaceThemeMutationRoot
      .set_personal_workspace_theme(ctx, input)
      .await
  }

  /// Reset the canonical personal workspace to the inherited server theme.
  async fn reset_personal_workspace_theme(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
  ) -> Result<branding::PersonalWorkspaceThemeSelectionType> {
    branding::PersonalWorkspaceThemeMutationRoot
      .reset_personal_workspace_theme(ctx, workspace_id)
      .await
  }

  /// MCP API key management mutations.
  async fn api_keys(&self) -> api_key::ApiKeyMutationRoot {
    api_key::ApiKeyMutationRoot
  }

  /// Create a new MCP API key (root-level alias).
  async fn create_api_key(
    &self,
    ctx: &Context<'_>,
    name: String,
    scopes: Vec<String>,
    expires_in_days: Option<i32>,
  ) -> Result<api_key::CreatedApiKeyType> {
    api_key::ApiKeyMutationRoot
      .create_api_key(ctx, name, scopes, expires_in_days)
      .await
  }

  /// Revoke an MCP API key (root-level alias).
  async fn revoke_api_key(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    api_key::ApiKeyMutationRoot.revoke_api_key(ctx, id).await
  }

  #[allow(clippy::too_many_arguments)]
  async fn create_workspace_import_upload(
    &self,
    ctx: &Context<'_>,
    source_size_bytes: i64,
    source_hash: String,
    parts: Vec<auth::WorkspaceImportPartManifestInput>,
    source_format: Option<auth::WorkspaceImportSourceFormatInput>,
    target_mode: Option<auth::WorkspaceImportTargetModeInput>,
    target_workspace_id: Option<ID>,
    target_folder_id: Option<String>,
    placement_mode: Option<auth::WorkspaceImportPlacementModeInput>,
  ) -> Result<auth::WorkspaceImportUploadType> {
    auth::MutationRoot
      .create_workspace_import_upload(
        ctx,
        source_size_bytes,
        source_hash,
        parts,
        source_format,
        target_mode,
        target_workspace_id,
        target_folder_id,
        placement_mode,
      )
      .await
  }

  async fn complete_workspace_import_upload(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
    source_size_bytes: i64,
    source_hash: String,
  ) -> Result<auth::WorkspaceImportType> {
    auth::MutationRoot
      .complete_workspace_import_upload(ctx, workspace_import_id, source_size_bytes, source_hash)
      .await
  }

  async fn preview_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<auth::WorkspaceImportType> {
    auth::MutationRoot
      .preview_workspace_import(ctx, workspace_import_id)
      .await
  }

  async fn apply_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<auth::WorkspaceImportType> {
    auth::MutationRoot
      .apply_workspace_import(ctx, workspace_import_id)
      .await
  }

  async fn cancel_workspace_import(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<auth::WorkspaceImportType> {
    auth::MutationRoot
      .cancel_workspace_import(ctx, workspace_import_id)
      .await
  }

  async fn retry_workspace_import_cleanup(
    &self,
    ctx: &Context<'_>,
    workspace_import_id: ID,
  ) -> Result<auth::WorkspaceImportType> {
    auth::MutationRoot
      .retry_workspace_import_cleanup(ctx, workspace_import_id)
      .await
  }

  /// Build and persist one server-authoritative XWS preflight.
  async fn workspace_content_preflight(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceContentPreflightInput,
  ) -> Result<auth::WorkspaceContentPreflightType> {
    auth::MutationRoot.workspace_content_preflight(ctx, input).await
  }

  /// Execute exactly the current XWS preflight revision.
  async fn execute_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceContentExecuteInput,
  ) -> Result<auth::WorkspaceContentOperationType> {
    auth::MutationRoot.execute_workspace_content_operation(ctx, input).await
  }

  /// Cancel an actor-owned XWS operation before canonical publication.
  async fn cancel_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<auth::WorkspaceContentOperationType> {
    auth::MutationRoot
      .cancel_workspace_content_operation(ctx, operation_id)
      .await
  }

  /// Re-authorize and resume an actor-owned failed XWS operation.
  async fn retry_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    operation_id: Uuid,
  ) -> Result<auth::WorkspaceContentOperationType> {
    auth::MutationRoot
      .retry_workspace_content_operation(ctx, operation_id)
      .await
  }

  /// Preflight Undo as a separately authorized counter-operation.
  async fn undo_workspace_content_operation(
    &self,
    ctx: &Context<'_>,
    origin_operation_id: Uuid,
    idempotency_id: Uuid,
  ) -> Result<auth::WorkspaceContentPreflightType> {
    auth::MutationRoot
      .undo_workspace_content_operation(ctx, origin_operation_id, idempotency_id)
      .await
  }

  async fn apply_legacy_database_migration(
    &self,
    ctx: &Context<'_>,
    input: auth::database::LegacyDatabaseMigrationInput,
  ) -> Result<auth::database::LegacyDatabaseMigrationApplyObjectType> {
    auth::MutationRoot.apply_legacy_database_migration(ctx, input).await
  }

  async fn change_password(
    &self,
    ctx: &Context<'_>,
    token: String,
    new_password: String,
    user_id: Option<String>,
  ) -> Result<bool> {
    auth::MutationRoot
      .change_password(ctx, token, new_password, user_id)
      .await
  }

  async fn change_email(&self, ctx: &Context<'_>, token: String, email: String) -> Result<auth::UserType> {
    auth::MutationRoot.change_email(ctx, token, email).await
  }

  async fn verify_email(&self, ctx: &Context<'_>, token: String) -> Result<bool> {
    auth::MutationRoot.verify_email(ctx, token).await
  }

  async fn send_change_password_email(
    &self,
    ctx: &Context<'_>,
    callback_url: Option<String>,
    email: Option<String>,
  ) -> Result<bool> {
    auth::MutationRoot
      .send_change_password_email(ctx, callback_url, email)
      .await
  }

  async fn send_set_password_email(
    &self,
    ctx: &Context<'_>,
    callback_url: Option<String>,
    email: Option<String>,
  ) -> Result<bool> {
    auth::MutationRoot
      .send_set_password_email(ctx, callback_url, email)
      .await
  }

  async fn send_change_email(&self, ctx: &Context<'_>, callback_url: String, email: Option<String>) -> Result<bool> {
    auth::MutationRoot.send_change_email(ctx, callback_url, email).await
  }

  async fn send_verify_change_email(
    &self,
    ctx: &Context<'_>,
    token: String,
    email: String,
    callback_url: String,
  ) -> Result<bool> {
    auth::MutationRoot
      .send_verify_change_email(ctx, token, email, callback_url)
      .await
  }

  async fn send_verify_email(&self, ctx: &Context<'_>, callback_url: String) -> Result<bool> {
    auth::MutationRoot.send_verify_email(ctx, callback_url).await
  }

  async fn update_profile(&self, ctx: &Context<'_>, input: auth::UpdateUserInput) -> Result<auth::UserType> {
    auth::MutationRoot.update_profile(ctx, input).await
  }

  async fn save_assistant_setup(
    &self,
    ctx: &Context<'_>,
    expected_user_id: ID,
    input: auth::SaveAssistantSetupInput,
  ) -> Result<auth::UserPreferencesType> {
    auth::MutationRoot
      .save_assistant_setup(ctx, expected_user_id, input)
      .await
  }

  async fn delete_assistant_setup(
    &self,
    ctx: &Context<'_>,
    expected_user_id: ID,
    id: ID,
  ) -> Result<auth::UserPreferencesType> {
    auth::MutationRoot
      .delete_assistant_setup(ctx, expected_user_id, id)
      .await
  }

  async fn update_preferences(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateUserPreferencesInput,
  ) -> Result<auth::UserPreferencesType> {
    auth::MutationRoot.update_preferences(ctx, input).await
  }

  async fn update_document_custom_properties(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDocumentCustomPropertiesInput,
  ) -> Result<auth::DocumentCustomPropertiesType> {
    auth::MutationRoot.update_document_custom_properties(ctx, input).await
  }

  async fn upload_avatar(&self, ctx: &Context<'_>, avatar: Upload) -> Result<auth::UserType> {
    auth::MutationRoot.upload_avatar(ctx, avatar).await
  }

  async fn remove_avatar(&self, ctx: &Context<'_>) -> Result<auth::RemoveAvatar> {
    auth::MutationRoot.remove_avatar(ctx).await
  }

  async fn delete_account(&self, ctx: &Context<'_>) -> Result<auth::DeleteAccount> {
    auth::MutationRoot.delete_account(ctx).await
  }

  async fn begin_totp_enrollment(&self, ctx: &Context<'_>) -> Result<auth::TotpEnrollmentSetupType> {
    auth::MutationRoot.begin_totp_enrollment(ctx).await
  }

  async fn confirm_totp_enrollment(&self, ctx: &Context<'_>, code: String) -> Result<auth::TotpRecoveryCodesPayload> {
    auth::MutationRoot.confirm_totp_enrollment(ctx, code).await
  }

  async fn regenerate_mfa_recovery_codes(
    &self,
    ctx: &Context<'_>,
    code: String,
  ) -> Result<auth::TotpRecoveryCodesPayload> {
    auth::MutationRoot.regenerate_mfa_recovery_codes(ctx, code).await
  }

  async fn disable_totp_mfa(&self, ctx: &Context<'_>, code: String) -> Result<bool> {
    auth::MutationRoot.disable_totp_mfa(ctx, code).await
  }

  async fn rename_passkey(&self, ctx: &Context<'_>, id: ID, label: String) -> Result<auth::PasskeyCredentialType> {
    auth::MutationRoot.rename_passkey(ctx, id, label).await
  }

  async fn delete_passkey(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    auth::MutationRoot.delete_passkey(ctx, id).await
  }

  async fn revoke_active_session(&self, ctx: &Context<'_>, session_id: ID) -> Result<bool> {
    auth::MutationRoot.revoke_active_session(ctx, session_id).await
  }

  async fn revoke_other_sessions(&self, ctx: &Context<'_>) -> Result<i32> {
    auth::MutationRoot.revoke_other_sessions(ctx).await
  }

  async fn generate_user_access_token(
    &self,
    ctx: &Context<'_>,
    input: auth::GenerateAccessTokenInput,
  ) -> Result<auth::RevealedAccessToken> {
    auth::MutationRoot.generate_user_access_token(ctx, input).await
  }

  async fn revoke_user_access_token(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    auth::MutationRoot.revoke_user_access_token(ctx, id).await
  }

  async fn create_workspace(
    &self,
    ctx: &Context<'_>,
    init: Option<Upload>,
    input: Option<auth::CreateWorkspaceInput>,
  ) -> Result<auth::WorkspaceType> {
    auth::MutationRoot.create_workspace(ctx, init, input).await
  }

  async fn create_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateWorkspaceTagInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.create_workspace_tag(ctx, input).await
  }

  async fn rename_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::RenameWorkspaceTagInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.rename_workspace_tag(ctx, input).await
  }

  async fn recolor_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::RecolorWorkspaceTagInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.recolor_workspace_tag(ctx, input).await
  }

  async fn update_workspace_tag_description(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateWorkspaceTagDescriptionInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.update_workspace_tag_description(ctx, input).await
  }

  async fn archive_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceTagLifecycleInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.archive_workspace_tag(ctx, input).await
  }

  async fn restore_workspace_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceTagLifecycleInput,
  ) -> Result<auth::WorkspaceTagObjectType> {
    auth::MutationRoot.restore_workspace_tag(ctx, input).await
  }

  async fn delete_workspace_tag_permanently(
    &self,
    ctx: &Context<'_>,
    input: auth::WorkspaceTagLifecycleInput,
  ) -> Result<bool> {
    auth::MutationRoot.delete_workspace_tag_permanently(ctx, input).await
  }

  async fn set_document_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: auth::SetDocumentWorkspaceTagsInput,
  ) -> Result<Vec<ID>> {
    auth::MutationRoot.set_document_workspace_tags(ctx, input).await
  }

  async fn import_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: auth::ImportWorkspaceTagsInput,
  ) -> Result<auth::WorkspaceTagTransferObjectType> {
    auth::MutationRoot.import_workspace_tags(ctx, input).await
  }

  async fn bootstrap_workspace_tags(
    &self,
    ctx: &Context<'_>,
    input: auth::BootstrapWorkspaceTagsInput,
  ) -> Result<auth::WorkspaceTagBootstrapResultObjectType> {
    auth::MutationRoot.bootstrap_workspace_tags(ctx, input).await
  }

  async fn create_database(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.create_database(ctx, input).await
  }

  async fn create_project(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateProjectInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.create_project(ctx, input).await
  }

  async fn retry_workspace_creation(
    &self,
    ctx: &Context<'_>,
    input: auth::RetryWorkspaceCreationInput,
  ) -> Result<Option<auth::WorkspaceCreationResultType>> {
    auth::MutationRoot.retry_workspace_creation(ctx, input).await
  }

  async fn stop_workspace_creation(
    &self,
    ctx: &Context<'_>,
    input: auth::StopWorkspaceCreationInput,
  ) -> Result<Option<auth::WorkspaceCreationResultType>> {
    auth::MutationRoot.stop_workspace_creation(ctx, input).await
  }

  async fn stop_project_setup(
    &self,
    ctx: &Context<'_>,
    input: auth::StopProjectSetupInput,
  ) -> Result<auth::ProjectSetupObjectType> {
    auth::MutationRoot.stop_project_setup(ctx, input).await
  }

  async fn apply_context_documents(
    &self,
    ctx: &Context<'_>,
    input: auth::ApplyContextDocumentsInput,
  ) -> Result<auth::ContextDocumentsObjectType> {
    auth::MutationRoot.apply_context_documents(ctx, input).await
  }

  async fn retry_context_documents(
    &self,
    ctx: &Context<'_>,
    input: auth::RetryContextDocumentsInput,
  ) -> Result<auth::ContextDocumentsObjectType> {
    auth::MutationRoot.retry_context_documents(ctx, input).await
  }

  async fn stop_context_documents(
    &self,
    ctx: &Context<'_>,
    input: auth::StopContextDocumentsInput,
  ) -> Result<auth::ContextDocumentsObjectType> {
    auth::MutationRoot.stop_context_documents(ctx, input).await
  }

  async fn start_task_handover(
    &self,
    ctx: &Context<'_>,
    input: auth::StartTaskHandoverInput,
  ) -> Result<auth::TaskHandoverObjectType> {
    auth::MutationRoot.start_task_handover(ctx, input).await
  }

  async fn retry_task_handover(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskHandoverRunInput,
  ) -> Result<auth::TaskHandoverObjectType> {
    auth::MutationRoot.retry_task_handover(ctx, input).await
  }

  async fn stop_task_handover(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskHandoverRunInput,
  ) -> Result<auth::TaskHandoverObjectType> {
    auth::MutationRoot.stop_task_handover(ctx, input).await
  }

  async fn configure_task_preparation(
    &self,
    ctx: &Context<'_>,
    input: auth::ConfigureTaskPreparationInput,
  ) -> Result<auth::TaskPreparationConfigurationObjectType> {
    auth::MutationRoot.configure_task_preparation(ctx, input).await
  }

  async fn retry_task_preparation_run(
    &self,
    ctx: &Context<'_>,
    run_id: ID,
  ) -> Result<auth::TaskPreparationRunObjectType> {
    auth::MutationRoot.retry_task_preparation_run(ctx, run_id).await
  }

  async fn stop_task_preparation_run(
    &self,
    ctx: &Context<'_>,
    run_id: ID,
  ) -> Result<auth::TaskPreparationRunObjectType> {
    auth::MutationRoot.stop_task_preparation_run(ctx, run_id).await
  }

  async fn configure_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: auth::ConfigureTaskPreparationInput,
  ) -> Result<auth::TaskPreparationConfigurationObjectType> {
    auth::MutationRoot.configure_task_maintenance(ctx, input).await
  }

  async fn start_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: auth::StartTaskMaintenanceInput,
  ) -> Result<auth::TaskMaintenanceObjectType> {
    auth::MutationRoot.start_task_maintenance(ctx, input).await
  }

  async fn retry_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskMaintenanceRunInput,
  ) -> Result<auth::TaskMaintenanceObjectType> {
    auth::MutationRoot.retry_task_maintenance(ctx, input).await
  }

  async fn stop_task_maintenance(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskMaintenanceRunInput,
  ) -> Result<auth::TaskMaintenanceObjectType> {
    auth::MutationRoot.stop_task_maintenance(ctx, input).await
  }

  async fn confirm_task_corrections(
    &self,
    ctx: &Context<'_>,
    input: auth::ConfirmTaskCorrectionsInput,
  ) -> Result<auth::TaskMaintenanceObjectType> {
    auth::MutationRoot.confirm_task_corrections(ctx, input).await
  }

  async fn start_document_review(
    &self,
    ctx: &Context<'_>,
    input: auth::StartDocumentReviewInput,
  ) -> Result<auth::DocumentReviewObjectType> {
    auth::MutationRoot.start_document_review(ctx, input).await
  }

  async fn decide_document_review(
    &self,
    ctx: &Context<'_>,
    input: auth::DecideDocumentReviewInput,
  ) -> Result<auth::DocumentReviewObjectType> {
    auth::MutationRoot.decide_document_review(ctx, input).await
  }

  async fn stop_document_review(
    &self,
    ctx: &Context<'_>,
    input: auth::DocumentReviewRunInput,
  ) -> Result<auth::DocumentReviewObjectType> {
    auth::MutationRoot.stop_document_review(ctx, input).await
  }

  async fn retry_document_review(
    &self,
    ctx: &Context<'_>,
    input: auth::DocumentReviewRunInput,
  ) -> Result<auth::DocumentReviewObjectType> {
    auth::MutationRoot.retry_document_review(ctx, input).await
  }

  async fn create_database_from_template(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseFromTemplateInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.create_database_from_template(ctx, input).await
  }

  async fn update_database(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.update_database(ctx, input).await
  }

  async fn trash_database(
    &self,
    ctx: &Context<'_>,
    input: auth::DatabaseLifecycleInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.trash_database(ctx, input).await
  }

  async fn restore_database(
    &self,
    ctx: &Context<'_>,
    input: auth::DatabaseLifecycleInput,
  ) -> Result<auth::DatabaseRecordObjectType> {
    auth::MutationRoot.restore_database(ctx, input).await
  }

  async fn delete_database_permanently(&self, ctx: &Context<'_>, input: auth::DatabaseLifecycleInput) -> Result<bool> {
    auth::MutationRoot.delete_database_permanently(ctx, input).await
  }

  async fn set_database_row_reminder(
    &self,
    ctx: &Context<'_>,
    input: auth::SetDatabaseRowReminderInput,
  ) -> Result<auth::DatabaseRowReminderObjectType> {
    auth::MutationRoot.set_database_row_reminder(ctx, input).await
  }

  async fn delete_database_row_reminder(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDatabaseRowReminderInput,
  ) -> Result<bool> {
    auth::MutationRoot.delete_database_row_reminder(ctx, input).await
  }

  async fn create_workspace_automation(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateWorkspaceAutomationInput,
  ) -> Result<auth::WorkspaceAutomationObjectType> {
    auth::MutationRoot.create_workspace_automation(ctx, input).await
  }

  async fn configure_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::ConfigureTaskRecurrenceInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.configure_task_recurrence(ctx, input).await
  }

  async fn update_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateTaskRecurrenceInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.update_task_recurrence(ctx, input).await
  }

  async fn skip_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::SkipTaskRecurrenceInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.skip_task_recurrence(ctx, input).await
  }

  async fn pause_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskRecurrenceControlInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.pause_task_recurrence(ctx, input).await
  }

  async fn resume_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskRecurrenceControlInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.resume_task_recurrence(ctx, input).await
  }

  async fn end_task_recurrence(
    &self,
    ctx: &Context<'_>,
    input: auth::TaskRecurrenceControlInput,
  ) -> Result<auth::TaskRecurrenceObject> {
    auth::MutationRoot.end_task_recurrence(ctx, input).await
  }

  async fn disable_workspace_automation(
    &self,
    ctx: &Context<'_>,
    input: auth::DisableWorkspaceAutomationInput,
  ) -> Result<auth::WorkspaceAutomationObjectType> {
    auth::MutationRoot.disable_workspace_automation(ctx, input).await
  }

  async fn create_database_field(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseFieldInput,
  ) -> Result<auth::DatabaseFieldObjectType> {
    auth::MutationRoot.create_database_field(ctx, input).await
  }

  async fn update_database_field(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseFieldInput,
  ) -> Result<auth::DatabaseFieldObjectType> {
    auth::MutationRoot.update_database_field(ctx, input).await
  }

  async fn delete_database_field(&self, ctx: &Context<'_>, input: auth::DeleteDatabaseFieldInput) -> Result<bool> {
    auth::MutationRoot.delete_database_field(ctx, input).await
  }

  async fn reorder_database_fields(
    &self,
    ctx: &Context<'_>,
    input: auth::ReorderDatabaseFieldsInput,
  ) -> Result<Vec<auth::DatabaseFieldObjectType>> {
    auth::MutationRoot.reorder_database_fields(ctx, input).await
  }

  async fn create_database_view(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseViewInput,
  ) -> Result<auth::DatabaseViewObjectType> {
    auth::MutationRoot.create_database_view(ctx, input).await
  }

  async fn update_database_view(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseViewInput,
  ) -> Result<auth::DatabaseViewObjectType> {
    auth::MutationRoot.update_database_view(ctx, input).await
  }

  async fn upsert_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: auth::UpsertDatabaseViewUserStateInput,
  ) -> Result<auth::DatabaseViewUserStateObjectType> {
    auth::MutationRoot.upsert_database_view_user_state(ctx, input).await
  }

  async fn reset_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: auth::ResetDatabaseViewUserStateInput,
  ) -> Result<bool> {
    auth::MutationRoot.reset_database_view_user_state(ctx, input).await
  }

  async fn save_database_view_user_state(
    &self,
    ctx: &Context<'_>,
    input: auth::SaveDatabaseViewUserStateInput,
  ) -> Result<auth::DatabaseViewObjectType> {
    auth::MutationRoot.save_database_view_user_state(ctx, input).await
  }

  async fn delete_database_view(&self, ctx: &Context<'_>, input: auth::DeleteDatabaseViewInput) -> Result<bool> {
    auth::MutationRoot.delete_database_view(ctx, input).await
  }

  async fn reorder_database_views(
    &self,
    ctx: &Context<'_>,
    input: auth::ReorderDatabaseViewsInput,
  ) -> Result<Vec<auth::DatabaseViewObjectType>> {
    auth::MutationRoot.reorder_database_views(ctx, input).await
  }

  async fn create_database_task_from_source(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseTaskFromSourceInput,
  ) -> Result<auth::DatabaseTaskCaptureResultObjectType> {
    auth::MutationRoot.create_database_task_from_source(ctx, input).await
  }

  async fn move_database_tasks(
    &self,
    ctx: &Context<'_>,
    input: auth::DatabaseTaskMoveInput,
  ) -> Result<auth::DatabaseTaskMoveResultObjectType> {
    auth::MutationRoot.move_database_tasks(ctx, input).await
  }

  async fn create_database_row(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseRowInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot.create_database_row(ctx, input).await
  }

  async fn create_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseRowTemplateInput,
  ) -> Result<auth::DatabaseRowTemplateBindingObjectType> {
    auth::MutationRoot.create_database_row_template(ctx, input).await
  }

  async fn update_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseRowTemplateInput,
  ) -> Result<auth::DatabaseRowTemplateBindingObjectType> {
    auth::MutationRoot.update_database_row_template(ctx, input).await
  }

  async fn delete_database_row_template(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDatabaseRowTemplateInput,
  ) -> Result<bool> {
    auth::MutationRoot.delete_database_row_template(ctx, input).await
  }

  async fn create_database_row_from_template(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseRowFromTemplateInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot.create_database_row_from_template(ctx, input).await
  }

  async fn update_database_row_title(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseRowTitleInput,
  ) -> Result<auth::DatabaseCellValueObjectType> {
    auth::MutationRoot.update_database_row_title(ctx, input).await
  }

  async fn update_database_row_position(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseRowPositionInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot.update_database_row_position(ctx, input).await
  }

  async fn update_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateDatabaseCellValueInput,
  ) -> Result<auth::DatabaseCellValueObjectType> {
    auth::MutationRoot.update_database_cell_value(ctx, input).await
  }

  async fn clear_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: auth::ClearDatabaseCellValueInput,
  ) -> Result<auth::DatabaseCellRevisionObjectType> {
    auth::MutationRoot.clear_database_cell_value(ctx, input).await
  }

  async fn delete_database_row(&self, ctx: &Context<'_>, input: auth::DeleteDatabaseRowInput) -> Result<bool> {
    auth::MutationRoot.delete_database_row(ctx, input).await
  }

  // P-DB-26: bulk operation mutations. Every bulk mutation returns a
  // `DatabaseBulkOperationResult` carrying per-row diagnostics so the
  // client can render a structured toast (e.g. "3 of 12 updated, 9
  // failed: cell invalid") without re-deriving counts. Each operation
  // is atomic on the server: a per-row validation failure or storage
  // error rolls back the entire batch.
  async fn bulk_set_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkSetDatabaseCellValueInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_set_database_cell_value(ctx, input).await
  }

  async fn bulk_clear_database_cell_value(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkClearDatabaseCellValueInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_clear_database_cell_value(ctx, input).await
  }

  async fn bulk_apply_database_cell_patches(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkApplyDatabaseCellPatchesInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_apply_database_cell_patches(ctx, input).await
  }

  async fn bulk_delete_database_rows(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkDeleteDatabaseRowsInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_delete_database_rows(ctx, input).await
  }

  async fn bulk_restore_database_rows(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkRestoreDatabaseRowsInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_restore_database_rows(ctx, input).await
  }

  async fn bulk_update_database_row_positions(
    &self,
    ctx: &Context<'_>,
    input: auth::BulkUpdateDatabaseRowPositionsInput,
  ) -> Result<auth::DatabaseBulkOperationResultObjectType> {
    auth::MutationRoot.bulk_update_database_row_positions(ctx, input).await
  }

  async fn create_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateDatabaseRowContentDocumentInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot
      .create_database_row_content_document(ctx, input)
      .await
  }

  async fn attach_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: auth::AttachDatabaseRowContentDocumentInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot
      .attach_database_row_content_document(ctx, input)
      .await
  }

  async fn detach_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: auth::DetachDatabaseRowContentDocumentInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot
      .detach_database_row_content_document(ctx, input)
      .await
  }

  async fn delete_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDatabaseRowContentDocumentInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot
      .delete_database_row_content_document(ctx, input)
      .await
  }

  async fn promote_database_row_content_document(
    &self,
    ctx: &Context<'_>,
    input: auth::PromoteDatabaseRowContentDocumentInput,
  ) -> Result<auth::DatabaseRowRecordObjectType> {
    auth::MutationRoot
      .promote_database_row_content_document(ctx, input)
      .await
  }

  async fn preview_database_csv_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::PreviewDatabaseCsvImportInput,
  ) -> Result<auth::DatabaseCsvPreviewObjectType> {
    auth::MutationRoot.preview_database_csv_import(ctx, file, input).await
  }

  async fn import_database_csv(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::ImportDatabaseCsvInput,
  ) -> Result<auth::DatabaseCsvImportResultObjectType> {
    auth::MutationRoot.import_database_csv(ctx, file, input).await
  }

  async fn preview_database_json_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::PreviewDatabaseJsonImportInput,
  ) -> Result<auth::DatabaseJsonPreviewObjectType> {
    auth::MutationRoot.preview_database_json_import(ctx, file, input).await
  }

  async fn import_database_json(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::ImportDatabaseJsonInput,
  ) -> Result<auth::DatabaseJsonImportResultObjectType> {
    auth::MutationRoot.import_database_json(ctx, file, input).await
  }

  /// P-DB-29: Notion HTML / ZIP preview. Same input shape as the JSON
  /// preview but the upload is interpreted as a Notion export. The
  /// preview returns a [`DatabaseJsonPreviewObjectType`] so the Web
  /// UI can render the result through the same modal as JSON imports.
  async fn preview_database_notion_import(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::PreviewDatabaseJsonImportInput,
  ) -> Result<auth::DatabaseJsonPreviewObjectType> {
    auth::MutationRoot
      .preview_database_notion_import(ctx, file, input)
      .await
  }

  /// P-DB-29: Notion HTML / ZIP apply. Mirrors `importDatabaseJson`
  /// but interprets the upload as a Notion export.
  async fn import_database_notion(
    &self,
    ctx: &Context<'_>,
    file: Upload,
    input: auth::ImportDatabaseJsonInput,
  ) -> Result<auth::DatabaseJsonImportResultObjectType> {
    auth::MutationRoot.import_database_notion(ctx, file, input).await
  }

  async fn export_database_csv(
    &self,
    ctx: &Context<'_>,
    input: auth::ExportDatabaseCsvInput,
  ) -> Result<auth::DatabaseCsvExportObjectType> {
    auth::MutationRoot.export_database_csv(ctx, input).await
  }

  /// P-DB-27: save (or update) a CSV mapping template.
  async fn save_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: auth::SaveDatabaseCsvMappingTemplateInput,
  ) -> Result<auth::DatabaseCsvMappingTemplateObjectType> {
    auth::MutationRoot.save_database_csv_mapping_template(ctx, input).await
  }

  /// P-DB-27: load a saved CSV mapping template by name.
  async fn load_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: auth::LoadDatabaseCsvMappingTemplateInput,
  ) -> Result<Option<auth::DatabaseCsvMappingTemplateObjectType>> {
    auth::MutationRoot.load_database_csv_mapping_template(ctx, input).await
  }

  /// P-DB-27: delete a saved CSV mapping template by name.
  async fn delete_database_csv_mapping_template(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDatabaseCsvMappingTemplateInput,
  ) -> Result<bool> {
    auth::MutationRoot
      .delete_database_csv_mapping_template(ctx, input)
      .await
  }

  async fn export_database_json(
    &self,
    ctx: &Context<'_>,
    input: auth::ExportDatabaseJsonInput,
  ) -> Result<auth::DatabaseJsonExportObjectType> {
    auth::MutationRoot.export_database_json(ctx, input).await
  }

  /// Manager-scoped project creation. Routes through the policy gate;
  /// see `OrganizationManagerMutationRoot` for the three-state outcome.
  async fn create_organization_project(
    &self,
    ctx: &Context<'_>,
    input: organization::CreateOrganizationProjectInput,
  ) -> Result<organization::OrganizationProjectCreationResult> {
    organization::OrganizationManagerMutationRoot
      .create_organization_project(ctx, input)
      .await
  }

  /// Manager-scoped workspace creation inside a specific OU. Combines
  /// the workspace-creation flow with an `owner` link in the OU.
  async fn create_workspace_in_organization_unit(
    &self,
    ctx: &Context<'_>,
    input: organization::CreateWorkspaceInOrganizationUnitInput,
  ) -> Result<auth::WorkspaceType> {
    organization::OrganizationManagerMutationRoot
      .create_workspace_in_organization_unit(ctx, input)
      .await
  }

  /// Manager cancels their own pending project request.
  async fn cancel_organization_project_request(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    organization::OrganizationManagerMutationRoot
      .cancel_organization_project_request(ctx, id)
      .await
  }

  /// Manager-scoped: add (or update) an OU member's role. Anti-escalation
  /// rules apply (no `manager` role, no admin escalation).
  async fn add_organization_unit_member_as_manager(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    user_id: ID,
    role: organization::OrganizationUnitRoleEnum,
  ) -> Result<organization::OrganizationUnitMemberType> {
    organization::OrganizationManagerMutationRoot
      .add_organization_unit_member_as_manager(ctx, unit_id, user_id, role)
      .await
  }

  /// Manager-scoped: remove a non-manager OU member.
  async fn remove_organization_unit_member_as_manager(
    &self,
    ctx: &Context<'_>,
    unit_id: ID,
    user_id: ID,
  ) -> Result<bool> {
    organization::OrganizationManagerMutationRoot
      .remove_organization_unit_member_as_manager(ctx, unit_id, user_id)
      .await
  }

  async fn update_workspace(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateWorkspaceInput,
  ) -> Result<auth::WorkspaceType> {
    auth::MutationRoot.update_workspace(ctx, input).await
  }

  async fn create_overview_document(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
  ) -> Result<auth::WorkspaceOverviewMutationResult> {
    auth::MutationRoot
      .create_overview_document(ctx, workspace_id, folder_id)
      .await
  }

  async fn delete_overview_document(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
  ) -> Result<auth::DeleteOverviewDocumentResult> {
    auth::MutationRoot
      .delete_overview_document(ctx, workspace_id, folder_id)
      .await
  }

  async fn set_overview_publication(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: Option<String>,
    published: bool,
  ) -> Result<auth::WorkspaceOverviewMutationResult> {
    auth::MutationRoot
      .set_overview_publication(ctx, workspace_id, folder_id, published)
      .await
  }

  async fn delete_folder(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    folder_id: String,
  ) -> Result<auth::DeleteFolderResult> {
    auth::MutationRoot.delete_folder(ctx, workspace_id, folder_id).await
  }

  async fn delete_workspace(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    auth::MutationRoot.delete_workspace(ctx, id).await
  }

  async fn delete_document_permanently(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDocumentPermanentlyInput,
  ) -> Result<auth::DeleteDocumentsPermanentlyPayload> {
    auth::MutationRoot.delete_document_permanently(ctx, input).await
  }

  async fn delete_documents_permanently(
    &self,
    ctx: &Context<'_>,
    input: auth::DeleteDocumentsPermanentlyInput,
  ) -> Result<auth::DeleteDocumentsPermanentlyPayload> {
    auth::MutationRoot.delete_documents_permanently(ctx, input).await
  }

  async fn empty_workspace_trash(
    &self,
    ctx: &Context<'_>,
    input: auth::EmptyWorkspaceTrashInput,
  ) -> Result<auth::DeleteDocumentsPermanentlyPayload> {
    auth::MutationRoot.empty_workspace_trash(ctx, input).await
  }

  async fn link_calendar_account(&self, ctx: &Context<'_>, input: auth::LinkCalendarAccountInput) -> Result<String> {
    auth::MutationRoot.link_calendar_account(ctx, input).await
  }

  #[graphql(name = "linkCalDAVAccount")]
  async fn link_caldav_account(
    &self,
    ctx: &Context<'_>,
    input: auth::LinkCalDAVAccountInput,
  ) -> Result<auth::CalendarAccountObjectType> {
    auth::MutationRoot.link_caldav_account(ctx, input).await
  }

  async fn upsert_calendar_event(
    &self,
    ctx: &Context<'_>,
    input: auth::CalendarEventInput,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot.upsert_calendar_event(ctx, input).await
  }

  /// Delete a calendar event by ID (P90-CAL-E-08).
  async fn delete_calendar_event(&self, ctx: &Context<'_>, event_id: String) -> Result<bool> {
    auth::MutationRoot.delete_calendar_event(ctx, event_id).await
  }

  async fn update_calendar_reminder_status(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    reminder_id: String,
    delivered: bool,
  ) -> Result<auth::CalendarReminderStatusResult> {
    auth::MutationRoot
      .update_calendar_reminder_status(ctx, workspace_id, reminder_id, delivered)
      .await
  }

  async fn update_calendar_account(
    &self,
    ctx: &Context<'_>,
    account_id: Option<String>,
    refresh_interval_minutes: Option<i32>,
    input: Option<auth::UpdateCalendarAccountInput>,
  ) -> Result<Option<auth::CalendarAccountObjectType>> {
    auth::MutationRoot
      .update_calendar_account(ctx, account_id, refresh_interval_minutes, input)
      .await
  }

  /// Toggle anonymized external calendar free/busy sharing on one self-owned account.
  async fn update_calendar_account_free_busy(
    &self,
    ctx: &Context<'_>,
    account_id: async_graphql::ID,
    share_free_busy: bool,
  ) -> Result<auth::CalendarAccountObjectType> {
    auth::MutationRoot
      .update_calendar_account_free_busy(ctx, account_id, share_free_busy)
      .await
  }

  async fn unlink_calendar_account(&self, ctx: &Context<'_>, account_id: String) -> Result<bool> {
    auth::MutationRoot.unlink_calendar_account(ctx, account_id).await
  }

  async fn update_workspace_calendars(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateWorkspaceCalendarsInput,
  ) -> Result<auth::WorkspaceCalendarObjectType> {
    auth::MutationRoot.update_workspace_calendars(ctx, input).await
  }

  /// Update a single calendar event instance (P90-CAL-I-05).
  async fn update_calendar_event_instance(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateCalendarEventInstanceInput,
  ) -> Result<auth::UpdateCalendarEventInstanceResult> {
    auth::MutationRoot.update_calendar_event_instance(ctx, input).await
  }

  /// Delete a calendar event instance (P90-CAL-I-05).
  async fn delete_calendar_event_instance(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    instance_start: chrono::DateTime<chrono::Utc>,
    scope: auth::InstanceEditScope,
  ) -> Result<bool> {
    auth::MutationRoot
      .delete_calendar_event_instance(ctx, event_id, instance_start, scope)
      .await
  }

  /// Resolve a calendar conflict (P90-CAL-F-04).
  async fn resolve_calendar_conflict(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    resolution: auth::ConflictResolution,
    base_version: Option<serde_json::Value>,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot
      .resolve_calendar_conflict(ctx, event_id, resolution, base_version)
      .await
  }

  /// Update the RSVP status of the current user for a calendar event
  /// (P90-CAL-H-04).
  async fn update_calendar_event_rsvp(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    status: auth::CalendarRsvpStatus,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot
      .update_calendar_event_rsvp(ctx, event_id, status)
      .await
  }

  // ── Native-event mutations (P-JCAL-SERVER-03-B) ──────────────────────────

  async fn control_workspace_event_recurrence(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    event_id: String,
    expected_revision: i64,
    action: auth::CalendarTimingAction,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot
      .control_workspace_event_recurrence(ctx, workspace_id, event_id, expected_revision, action)
      .await
  }

  /// Create a workspace-native calendar event (INV-CAL-NATIVE-03).
  async fn create_workspace_event(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateWorkspaceEventInput,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot.create_workspace_event(ctx, input).await
  }

  /// Synchronously schedule a native meeting with optional immediate protocol
  /// creation and optional recurring advance protocol schedule (MSA10-05).
  async fn schedule_meeting(
    &self,
    ctx: &Context<'_>,
    input: auth::ScheduleMeetingInput,
  ) -> Result<auth::ScheduleMeetingResult> {
    auth::MutationRoot.schedule_meeting(ctx, input).await
  }

  /// Create a prefilled protocol document from a template for an existing
  /// native calendar event or recurrence occurrence (MSA10-05).
  async fn create_event_protocol(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateEventProtocolInput,
  ) -> Result<auth::CreateEventProtocolResult> {
    auth::MutationRoot.create_event_protocol(ctx, input).await
  }

  /// Configure or remove recurring advance protocol generation for a native
  /// recurring master event (MSA10-05).
  async fn configure_event_protocol_schedule(
    &self,
    ctx: &Context<'_>,
    input: auth::ConfigureEventProtocolScheduleInput,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot.configure_event_protocol_schedule(ctx, input).await
  }

  /// Update a workspace-native calendar event.
  ///
  /// `scope=All` edits the master; `scope=This` creates an EXDATE+override.
  /// Returns FORBIDDEN for external events (INV-CAL-NATIVE-02).
  async fn update_workspace_event(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    workspace_id: String,
    scope: auth::NativeEventScope,
    instance_start: Option<chrono::DateTime<chrono::Utc>>,
    input: auth::UpdateWorkspaceEventInput,
  ) -> Result<auth::CalendarEventType> {
    auth::MutationRoot
      .update_workspace_event(ctx, event_id, workspace_id, scope, instance_start, input)
      .await
  }

  /// Delete a workspace-native calendar event (INV-CAL-NATIVE-02).
  async fn delete_workspace_event(
    &self,
    ctx: &Context<'_>,
    event_id: String,
    workspace_id: String,
    scope: auth::NativeEventScope,
    instance_start: Option<chrono::DateTime<chrono::Utc>>,
  ) -> Result<bool> {
    auth::MutationRoot
      .delete_workspace_event(ctx, event_id, workspace_id, scope, instance_start)
      .await
  }

  /// Create a workspace event tag (INV-CAL-TAG-01).
  async fn create_event_tag(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateEventTagInput,
  ) -> Result<auth::CalendarEventTagType> {
    auth::MutationRoot.create_event_tag(ctx, input).await
  }

  /// Update a workspace event tag.
  async fn update_event_tag(
    &self,
    ctx: &Context<'_>,
    tag_id: String,
    input: auth::UpdateEventTagInput,
  ) -> Result<auth::CalendarEventTagType> {
    auth::MutationRoot.update_event_tag(ctx, tag_id, input).await
  }

  /// Delete a workspace event tag (events lose their tag via FK SET NULL).
  async fn delete_event_tag(&self, ctx: &Context<'_>, tag_id: String, workspace_id: String) -> Result<bool> {
    auth::MutationRoot.delete_event_tag(ctx, tag_id, workspace_id).await
  }

  /// Update workspace-level calendar settings (writeback target + default reminder).
  async fn update_workspace_calendar_settings(
    &self,
    ctx: &Context<'_>,
    input: auth::UpdateWorkspaceCalendarSettingsInput,
  ) -> Result<auth::WorkspaceCalendarSettingsType> {
    auth::MutationRoot.update_workspace_calendar_settings(ctx, input).await
  }

  /// Import events from an ICS blob into a workspace (P-JCAL-SERVER-07-B).
  async fn import_workspace_calendar_ics(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    ics_body: String,
  ) -> Result<auth::CalendarIcsImportResult> {
    auth::MutationRoot
      .import_workspace_calendar_ics(ctx, workspace_id, ics_body)
      .await
  }

  async fn invite_members(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    emails: Vec<String>,
  ) -> Result<Vec<auth::InviteResult>> {
    auth::MutationRoot.invite_members(ctx, workspace_id, emails).await
  }

  /// P100-SRV-F-02: Invite an existing server user by user ID.
  async fn invite_server_user_by_id(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    user_id: String,
    role: Option<String>,
  ) -> Result<String> {
    auth::MutationRoot
      .invite_server_user_by_id(ctx, workspace_id, user_id, role)
      .await
  }

  async fn accept_invite_by_id(&self, ctx: &Context<'_>, workspace_id: String, invite_id: String) -> Result<bool> {
    auth::MutationRoot
      .accept_invite_by_id(ctx, workspace_id, invite_id)
      .await
  }

  async fn create_invite_link(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    expire_time: auth::WorkspaceInviteLinkExpireTime,
  ) -> Result<auth::InviteLinkType> {
    auth::MutationRoot
      .create_invite_link(ctx, workspace_id, expire_time)
      .await
  }

  async fn create_workspace_invite_link(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    expire_time: f64,
  ) -> Result<auth::WorkspaceInviteLinkType> {
    auth::MutationRoot
      .create_workspace_invite_link(ctx, workspace_id, expire_time)
      .await
  }

  async fn revoke_invite_link(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    auth::MutationRoot.revoke_workspace_invite_link(ctx, workspace_id).await
  }

  async fn revoke_workspace_invite_link(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    auth::MutationRoot.revoke_workspace_invite_link(ctx, workspace_id).await
  }

  async fn accept_workspace_invite(&self, ctx: &Context<'_>, workspace_id: String, invite_id: String) -> Result<bool> {
    auth::MutationRoot
      .accept_workspace_invite(ctx, workspace_id, invite_id)
      .await
  }

  async fn revoke_member(&self, ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
    auth::MutationRoot.revoke_member(ctx, workspace_id, user_id).await
  }

  async fn leave_workspace(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    send_leave_mail: Option<bool>,
    workspace_name: Option<String>,
  ) -> Result<bool> {
    auth::MutationRoot
      .leave_workspace(ctx, workspace_id, send_leave_mail, workspace_name)
      .await
  }

  async fn grant_member(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    user_id: String,
    permission: auth::WorkspaceRole,
  ) -> Result<bool> {
    auth::MutationRoot
      .grant_member(ctx, workspace_id, user_id, permission)
      .await
  }

  async fn approve_member(&self, ctx: &Context<'_>, workspace_id: String, user_id: String) -> Result<bool> {
    auth::MutationRoot.approve_member(ctx, workspace_id, user_id).await
  }

  async fn create_copilot_session(&self, ctx: &Context<'_>, options: auth::CreateChatSessionInput) -> Result<String> {
    auth::MutationRoot.create_copilot_session(ctx, options).await
  }

  async fn create_copilot_session_with_history(
    &self,
    ctx: &Context<'_>,
    options: auth::CreateChatSessionInput,
  ) -> Result<auth::CopilotHistoriesType> {
    auth::MutationRoot
      .create_copilot_session_with_history(ctx, options)
      .await
  }

  async fn update_copilot_session(&self, ctx: &Context<'_>, options: auth::UpdateChatSessionInput) -> Result<String> {
    auth::MutationRoot.update_copilot_session(ctx, options).await
  }

  async fn cleanup_copilot_session(&self, ctx: &Context<'_>, options: auth::DeleteSessionInput) -> Result<Vec<String>> {
    auth::MutationRoot.cleanup_copilot_session(ctx, options).await
  }

  async fn export_copilot_message(
    &self,
    ctx: &Context<'_>,
    message_id: ID,
    format: auth::CopilotExportFormat,
  ) -> Result<auth::CopilotGeneratedFileType> {
    auth::MutationRoot.export_copilot_message(ctx, message_id, format).await
  }

  async fn create_copilot_message(&self, ctx: &Context<'_>, options: auth::CreateChatMessageInput) -> Result<String> {
    auth::MutationRoot.create_copilot_message(ctx, options).await
  }

  #[allow(clippy::too_many_arguments)]
  async fn create_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<auth::CommentCreateInput>,
    workspace_id: Option<String>,
    doc_id: Option<String>,
    parent_comment_id: Option<String>,
    body: Option<serde_json::Value>,
    attachment_keys: Option<Vec<String>>,
    selection_anchor: Option<auth::SelectionAnchorInput>,
    doc_text: Option<String>,
  ) -> Result<auth::CommentObjectType> {
    auth::MutationRoot
      .create_comment(
        ctx,
        input,
        workspace_id,
        doc_id,
        parent_comment_id,
        body,
        attachment_keys,
        selection_anchor,
        doc_text,
      )
      .await
  }

  async fn create_word_doc_comment(
    &self,
    ctx: &Context<'_>,
    input: auth::CreateWordDocCommentInput,
  ) -> Result<auth::CommentObjectType> {
    auth::MutationRoot.create_word_doc_comment(ctx, input).await
  }

  async fn update_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<auth::CommentUpdateInput>,
    comment_id: Option<String>,
    body: Option<serde_json::Value>,
  ) -> Result<bool> {
    auth::MutationRoot.update_comment(ctx, input, comment_id, body).await
  }

  async fn resolve_comment(
    &self,
    ctx: &Context<'_>,
    input: Option<auth::CommentResolveInput>,
    comment_id: Option<String>,
  ) -> Result<bool> {
    auth::MutationRoot.resolve_comment(ctx, input, comment_id).await
  }

  async fn reopen_comment(&self, ctx: &Context<'_>, comment_id: String) -> Result<auth::CommentType> {
    auth::MutationRoot.reopen_comment(ctx, comment_id).await
  }

  async fn delete_comment(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    auth::MutationRoot.delete_comment(ctx, id).await
  }

  async fn create_reply(&self, ctx: &Context<'_>, input: auth::ReplyCreateInput) -> Result<auth::ReplyObjectType> {
    auth::MutationRoot.create_reply(ctx, input).await
  }

  async fn update_reply(&self, ctx: &Context<'_>, input: auth::ReplyUpdateInput) -> Result<bool> {
    auth::MutationRoot.update_reply(ctx, input).await
  }

  async fn delete_reply(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    auth::MutationRoot.delete_reply(ctx, id).await
  }

  async fn mention_user(&self, ctx: &Context<'_>, input: auth::MentionInput) -> Result<ID> {
    auth::MutationRoot.mention_user(ctx, input).await
  }

  async fn mark_comment_thread_read(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    comment_id: String,
  ) -> Result<bool> {
    auth::MutationRoot
      .mark_comment_thread_read(ctx, workspace_id, doc_id, comment_id)
      .await
  }

  async fn mark_all_comment_threads_read(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
  ) -> Result<i32> {
    auth::MutationRoot
      .mark_all_comment_threads_read(ctx, workspace_id, doc_id)
      .await
  }

  async fn read_notification(&self, ctx: &Context<'_>, id: String) -> Result<bool> {
    auth::MutationRoot.read_notification(ctx, id).await
  }

  async fn read_all_notifications(&self, ctx: &Context<'_>) -> Result<bool> {
    auth::MutationRoot.read_all_notifications(ctx).await
  }

  async fn create_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    size: i32,
    mime: String,
  ) -> Result<auth::BlobUploadInitType> {
    auth::MutationRoot
      .create_blob_upload(ctx, workspace_id, key, size, mime)
      .await
  }

  async fn set_blob(&self, ctx: &Context<'_>, workspace_id: String, blob: Upload) -> Result<String> {
    auth::MutationRoot.set_blob(ctx, workspace_id, blob).await
  }

  /// Adopt a copilot-generated blob into the workspace blob store (root-level alias).
  async fn adopt_copilot_blob(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    copilot_blob_key: String,
  ) -> Result<String> {
    auth::MutationRoot
      .adopt_copilot_blob(ctx, workspace_id, copilot_blob_key)
      .await
  }

  async fn complete_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    upload_id: Option<String>,
    parts: Option<Vec<auth::BlobUploadPartInputType>>,
  ) -> Result<String> {
    auth::MutationRoot
      .complete_blob_upload(ctx, workspace_id, key, upload_id, parts)
      .await
  }

  async fn abort_blob_upload(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    key: String,
    upload_id: String,
  ) -> Result<bool> {
    auth::MutationRoot
      .abort_blob_upload(ctx, workspace_id, key, upload_id)
      .await
  }

  async fn delete_blob(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    hash: Option<String>,
    key: Option<String>,
    permanently: Option<bool>,
    only_if_unused: Option<bool>,
  ) -> Result<bool> {
    auth::MutationRoot
      .delete_blob(ctx, workspace_id, hash, key, permanently, only_if_unused)
      .await
  }

  async fn release_deleted_blobs(&self, ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    auth::MutationRoot.release_deleted_blobs(ctx, workspace_id).await
  }

  async fn upload_comment_attachment(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    attachment: Upload,
  ) -> Result<String> {
    auth::MutationRoot
      .upload_comment_attachment(ctx, workspace_id, doc_id, attachment)
      .await
  }

  // Billing/payment compatibility surface. No product restrictions are enforced.
  async fn cancel_subscription(
    &self,
    ctx: &Context<'_>,
    plan: Option<SubscriptionPlanType>,
    workspace_id: Option<String>,
    idempotency_key: Option<String>,
  ) -> Result<SubscriptionType> {
    let _ = (workspace_id, idempotency_key);
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    let effective_plan = plan.unwrap_or_else(|| subscription_plan_from_config(&billing.plan));
    Ok(neutral_subscription(
      billing.subscription.id.clone(),
      effective_plan,
      subscription_recurring_from_config(&billing.recurring),
      subscription_status_from_config(&billing.subscription.cancel_status),
      subscription_variant_from_config(&billing.subscription.variant),
    ))
  }

  async fn resume_subscription(
    &self,
    ctx: &Context<'_>,
    plan: Option<SubscriptionPlanType>,
    workspace_id: Option<String>,
    idempotency_key: Option<String>,
  ) -> Result<SubscriptionType> {
    let _ = (workspace_id, idempotency_key);
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    let effective_plan = plan.unwrap_or_else(|| subscription_plan_from_config(&billing.plan));
    Ok(neutral_subscription(
      billing.subscription.id.clone(),
      effective_plan,
      subscription_recurring_from_config(&billing.recurring),
      subscription_status_from_config(&billing.subscription.default_status),
      subscription_variant_from_config(&billing.subscription.variant),
    ))
  }

  async fn update_subscription_recurring(
    &self,
    ctx: &Context<'_>,
    recurring: SubscriptionRecurringType,
    plan: Option<SubscriptionPlanType>,
    workspace_id: Option<String>,
    idempotency_key: Option<String>,
  ) -> Result<SubscriptionType> {
    let _ = (workspace_id, idempotency_key);
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    let effective_plan = plan.unwrap_or_else(|| subscription_plan_from_config(&billing.plan));
    Ok(neutral_subscription(
      billing.subscription.id.clone(),
      effective_plan,
      recurring,
      subscription_status_from_config(&billing.subscription.default_status),
      subscription_variant_from_config(&billing.subscription.variant),
    ))
  }

  async fn refresh_user_subscriptions(&self) -> Result<Vec<SubscriptionType>> {
    Ok(Vec::new())
  }

  async fn request_apply_subscription(&self, _transaction_id: String) -> Result<Vec<SubscriptionType>> {
    Ok(Vec::new())
  }

  async fn create_checkout_session(&self, ctx: &Context<'_>, input: CreateCheckoutSessionInput) -> Result<String> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let mut url = input.success_callback_link;
    if url.trim().is_empty() {
      url = join_origin_url(
        &state.config.server.origin,
        &state.config.compat.billing.portal.checkout_path,
      );
    }
    Ok(url)
  }

  async fn create_customer_portal(&self, ctx: &Context<'_>) -> Result<String> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    Ok(join_origin_url(
      &state.config.server.origin,
      &state.config.compat.billing.portal.customer_portal_path,
    ))
  }

  async fn create_selfhost_workspace_customer_portal(&self, ctx: &Context<'_>, workspace_id: String) -> Result<String> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let base = join_origin_url(
      &state.config.server.origin,
      &state.config.compat.billing.portal.customer_portal_path,
    );
    Ok(format!("{base}?workspaceId={workspace_id}"))
  }

  async fn generate_license_key(&self, _ctx: &Context<'_>, session_id: String) -> Result<String> {
    Ok(format!("neutral-{session_id}"))
  }

  async fn activate_license(&self, ctx: &Context<'_>, workspace_id: String, license: String) -> Result<LicenseType> {
    let _ = (workspace_id, license);
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    let now = Utc::now();
    Ok(LicenseType {
      expired_at: None,
      installed_at: now,
      quantity: billing.license.quantity,
      recurring: subscription_recurring_from_config(&billing.license.recurring),
      validated_at: now,
      variant: subscription_variant_from_config(&billing.license.variant),
    })
  }

  async fn deactivate_license(&self, _ctx: &Context<'_>, workspace_id: String) -> Result<bool> {
    let _ = workspace_id;
    Ok(true)
  }

  async fn install_license(&self, ctx: &Context<'_>, workspace_id: String, license: Upload) -> Result<LicenseType> {
    let _ = (workspace_id, license);
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    let billing = &state.config.compat.billing;
    let now = Utc::now();
    Ok(LicenseType {
      expired_at: None,
      installed_at: now,
      quantity: billing.license.quantity,
      recurring: subscription_recurring_from_config(&billing.license.recurring),
      validated_at: now,
      variant: subscription_variant_from_config(&billing.license.variant),
    })
  }

  // Configuration writes live only at admin { adminUpdateConfig }.

  async fn apply_doc_updates(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    op: String,
    updates: String,
  ) -> Result<String> {
    apply_doc_updates_impl(ctx, workspace_id, doc_id, op, updates).await
  }

  async fn create_copilot_context(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    session_id: String,
  ) -> Result<String> {
    copilot_context::create_copilot_context(ctx, workspace_id, session_id).await
  }

  async fn add_context_doc(&self, ctx: &Context<'_>, options: AddContextDocInput) -> Result<CopilotContextDocType> {
    let created_at = add_copilot_context_item(ctx, &options.context_id, "doc", &options.doc_id, json!({})).await?;
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let context = ensure_context_owned(&state, snapshot.user.id, context_id, None, true)
      .await?
      .ok_or("context not found")?;
    let status = copilot_doc_context_status(&state, snapshot.user.id, context.workspace_id, &options.doc_id).await;
    Ok(CopilotContextDocType {
      id: options.doc_id,
      created_at,
      status: Some(status),
    })
  }

  async fn add_context_blob(&self, ctx: &Context<'_>, options: AddContextBlobInput) -> Result<CopilotContextBlobType> {
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let item = state
      .context_ingestion()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .attach(snapshot.user.id, context_id, &options.blob_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(CopilotContextBlobType {
      id: options.blob_id,
      created_at: item.created_at.timestamp_millis(),
      status: Some(context_ingestion_status(&item)),
    })
  }

  async fn add_context_category(
    &self,
    ctx: &Context<'_>,
    options: AddContextCategoryInput,
  ) -> Result<CopilotContextCategoryType> {
    copilot_context::add_context_category(ctx, options).await
  }

  async fn add_context_file(
    &self,
    ctx: &Context<'_>,
    options: AddContextFileInput,
    content: Upload,
  ) -> Result<CopilotContextFileType> {
    copilot_context::add_context_file(ctx, options, content).await
  }

  async fn retry_context_file(
    &self,
    ctx: &Context<'_>,
    options: RemoveContextFileInput,
  ) -> Result<CopilotContextFileType> {
    let (state, snapshot) = crate::graphql::utils::require_session(ctx).await?;
    let context_id =
      uuid::Uuid::parse_str(&options.context_id).map_err(|_| async_graphql::Error::new("invalid context id"))?;
    let item = state
      .context_ingestion()
      .await
      .map_err(crate::graphql::utils::map_gql_error)?
      .retry(snapshot.user.id, context_id, &options.file_id)
      .await
      .map_err(crate::graphql::utils::map_gql_error)?;
    Ok(project_copilot_context_file(&item))
  }

  async fn remove_context_doc(&self, ctx: &Context<'_>, options: RemoveContextDocInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "doc", &options.doc_id).await
  }

  async fn remove_context_blob(&self, ctx: &Context<'_>, options: RemoveContextBlobInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "blob", &options.blob_id).await
  }

  async fn remove_context_category(&self, ctx: &Context<'_>, options: RemoveContextCategoryInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "category", &options.category_id).await
  }

  async fn remove_context_file(&self, ctx: &Context<'_>, options: RemoveContextFileInput) -> Result<bool> {
    remove_copilot_context_item(ctx, &options.context_id, "file", &options.file_id).await
  }

  async fn update_workspace_embedding_ignored_docs(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    add: Option<Vec<String>>,
    remove: Option<Vec<String>>,
  ) -> Result<i32> {
    embedding::update_workspace_embedding_ignored_docs(ctx, workspace_id, add, remove).await
  }

  async fn queue_workspace_embedding(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: Vec<String>,
  ) -> Result<bool> {
    embedding::queue_workspace_embedding(ctx, workspace_id, doc_id).await
  }

  async fn trigger_cleanup_trashed_doc_embeddings(&self, ctx: &Context<'_>) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    ensure_admin(ctx, state).await?;
    create_copilot_system_job(state, "cleanup_trashed_doc_embeddings", json!({})).await?;
    Ok(true)
  }

  async fn trigger_generate_title_cron(&self, ctx: &Context<'_>) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    ensure_admin(ctx, state).await?;
    create_copilot_system_job(state, "generate_title_cron", json!({})).await?;
    Ok(true)
  }

  async fn submit_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    blob_id: String,
    blob: Option<Upload>,
    blobs: Option<Vec<Upload>>,
  ) -> Result<TranscriptionResultType> {
    copilot_context::submit_audio_transcription(ctx, workspace_id, blob_id, blob, blobs).await
  }

  async fn retry_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    job_id: String,
  ) -> Result<TranscriptionResultType> {
    copilot_context::retry_audio_transcription(ctx, workspace_id, job_id).await
  }

  /// Explicit, independently gated generation; never submits or retries speech.
  async fn enrich_audio_transcription(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    job_id: String,
    summary: bool,
    actions: bool,
  ) -> Result<transcription::TranscriptionEnrichmentType> {
    transcription::generate_enrichment(ctx, workspace_id, job_id, summary, actions).await
  }

  async fn claim_audio_transcription(&self, ctx: &Context<'_>, job_id: String) -> Result<TranscriptionResultType> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| async_graphql::Error::new("ApiState missing"))?;
    let snapshot = ensure_authenticated_snapshot(ctx, state).await?;
    let job_uuid = uuid::Uuid::parse_str(&job_id).map_err(|_| async_graphql::Error::new("invalid job id"))?;
    fetch_transcription_job_for_owner(state, job_uuid, snapshot.user.id, None).await
  }

  async fn add_workspace_embedding_files(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    blob: Upload,
  ) -> Result<CopilotWorkspaceFileType> {
    embedding::add_workspace_embedding_files(ctx, workspace_id, blob).await
  }

  async fn remove_workspace_embedding_files(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    file_id: String,
  ) -> Result<bool> {
    persist_workspace_file_removal(ctx, workspace_id, &file_id).await
  }

  async fn grant_doc_user_roles(&self, ctx: &Context<'_>, input: GrantDocUserRolesInput) -> Result<bool> {
    doc_compat::grant_doc_user_roles(ctx, input).await
  }

  async fn revoke_doc_user_roles(&self, ctx: &Context<'_>, input: RevokeDocUserRoleInput) -> Result<bool> {
    doc_compat::revoke_doc_user_roles(ctx, input).await
  }

  async fn update_doc_user_role(&self, ctx: &Context<'_>, input: UpdateDocUserRoleInput) -> Result<bool> {
    doc_compat::update_doc_user_role(ctx, input).await
  }

  async fn update_doc_default_role(&self, ctx: &Context<'_>, input: UpdateDocDefaultRoleInput) -> Result<bool> {
    doc_compat::update_doc_default_role(ctx, input).await
  }

  async fn publish_doc(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    doc_id: String,
    mode: Option<PublicDocModeType>,
  ) -> Result<DocCompatType> {
    update_public_doc_mode(ctx, workspace_id, doc_id, mode.unwrap_or(PublicDocModeType::Page), true).await
  }

  async fn revoke_public_doc(&self, ctx: &Context<'_>, workspace_id: String, doc_id: String) -> Result<DocCompatType> {
    update_public_doc_mode(ctx, workspace_id, doc_id, PublicDocModeType::Page, false).await
  }

  async fn recover_doc(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    guid: String,
    timestamp: Option<DateTime<Utc>>,
    snapshot_id: Option<ID>,
    expected_revision: Option<String>,
  ) -> Result<DateTime<Utc>> {
    doc_compat::recover_doc(ctx, workspace_id, guid, timestamp, snapshot_id, expected_revision).await
  }

  async fn fork_copilot_session(&self, ctx: &Context<'_>, options: ForkChatSessionInput) -> Result<String> {
    copilot_context::fork_copilot_session(ctx, options).await
  }

  // ─── P21: Git Sync mutations ─────────────────────────────────────────────────

  /// Create a Git Sync profile for a workspace.
  ///
  /// Requires workspace admin/owner permission. Existing profiles are changed
  /// only through the partial-update mutation so their identity and history
  /// cannot be replaced accidentally.
  #[graphql(name = "createGitSyncProfile")]
  async fn create_git_sync_profile(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    input: git_sync::GitSyncProfileInput,
  ) -> Result<git_sync::GitSyncProfileType> {
    git_sync_helpers::create_git_sync_profile(ctx, workspace_id, input).await
  }

  /// Partially update a Git-Sync profile while preserving profile identity and
  /// history. A replacement credential is atomically rotated when present.
  #[graphql(name = "updateGitSyncProfile")]
  async fn update_git_sync_profile(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
    input: git_sync::UpdateGitSyncProfileInput,
  ) -> Result<git_sync::GitSyncProfileType> {
    git_sync_helpers::update_git_sync_profile(ctx, profile_id, input).await
  }

  /// Delete a Git Sync profile.
  ///
  /// Cascades to all bindings, runs, conflicts, credentials, and baselines.
  /// Requires workspace admin/owner permission.
  #[graphql(name = "deleteGitSyncProfile")]
  async fn delete_git_sync_profile(&self, ctx: &Context<'_>, profile_id: String) -> Result<bool> {
    git_sync_helpers::delete_git_sync_profile(ctx, profile_id).await
  }

  /// Preview the exact cascade impact without modifying profile state.
  #[graphql(name = "gitSyncProfileDeleteImpact")]
  async fn git_sync_profile_delete_impact(
    &self,
    ctx: &Context<'_>,
    profile_id: String,
  ) -> Result<git_sync::GitSyncDeleteImpactType> {
    git_sync_helpers::git_sync_profile_delete_impact(ctx, profile_id).await
  }

  /// Trigger a manual sync run.
  ///
  /// Creates a `Pending` run record and queues a worker job. Requires workspace
  /// admin/owner permission.
  #[graphql(name = "triggerGitSync")]
  async fn trigger_git_sync(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    direction: Option<git_sync::GitSyncDirectionType>,
  ) -> Result<git_sync::GitSyncRunType> {
    git_sync_helpers::trigger_git_sync(ctx, workspace_id, direction).await
  }

  /// Test connection to a Git repository.
  ///
  /// Attempts to list-remote the repository to verify the URL and
  /// credentials are valid. Supports all auth methods: HttpsToken,
  /// HttpsPassword, and SshKey. Requires authentication.
  #[graphql(name = "testGitConnection")]
  #[allow(clippy::too_many_arguments)]
  async fn test_git_connection(
    &self,
    ctx: &Context<'_>,
    repo_url: String,
    branch: Option<String>,
    auth_method: git_sync::GitSyncAuthMethodType,
    token: Option<String>,
    username: Option<String>,
    password: Option<String>,
    #[graphql(name = "sshPrivateKey")] ssh_private_key: Option<String>,
    #[graphql(name = "sshPassphrase")] ssh_passphrase: Option<String>,
  ) -> Result<bool> {
    git_sync_helpers::test_git_connection(
      ctx,
      repo_url,
      branch,
      auth_method,
      token,
      username,
      password,
      ssh_private_key,
      ssh_passphrase,
    )
    .await
  }

  /// Admin-only: disable a persisted Git-Sync SSH host key without deleting audit context.
  #[graphql(name = "disableGitSyncSshHostKey")]
  async fn disable_git_sync_ssh_host_key(
    &self,
    ctx: &Context<'_>,
    host: String,
    port: i32,
    #[graphql(name = "keyType")] key_type: String,
  ) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    store
      .disable_ssh_host_key(&host, port, &key_type)
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to disable SSH host key: {e}")))
  }

  /// Admin-only: delete a persisted Git-Sync SSH host key pin.
  #[graphql(name = "deleteGitSyncSshHostKey")]
  async fn delete_git_sync_ssh_host_key(
    &self,
    ctx: &Context<'_>,
    host: String,
    port: i32,
    #[graphql(name = "keyType")] key_type: String,
  ) -> Result<bool> {
    let state = ctx
      .data::<Arc<crate::state::ApiState>>()
      .map_err(|_| "ApiState missing")?;
    ensure_admin(ctx, state).await?;
    let Some(pool) = state.metrics_pool() else {
      return Err(async_graphql::Error::new("database not available"));
    };
    let store = myoxus_infrastructure::git_sync::SqlxGitSyncStore::new(pool);
    store
      .delete_ssh_host_key(&host, port, &key_type)
      .await
      .map_err(|e| async_graphql::Error::new(format!("failed to delete SSH host key: {e}")))
  }

  /// Resolve a Git Sync conflict.
  ///
  /// Applies the selected document resolution server-side, updates document
  /// snapshot/baseline state where required, then marks the conflict resolved.
  /// Requires workspace admin/owner permission on the conflict's workspace.
  #[graphql(name = "resolveGitSyncConflict")]
  async fn resolve_git_sync_conflict(&self, ctx: &Context<'_>, input: git_sync::ResolveConflictInput) -> Result<bool> {
    git_sync_helpers::resolve_git_sync_conflict(ctx, input).await
  }

  /// Resolve a non-Markdown Git Sync file conflict.
  ///
  /// File conflicts are resolved server-side because they mutate Git-Sync
  /// baseline/binding/blob state. Clients only choose the strategy.
  #[graphql(name = "resolveGitSyncFileConflict")]
  async fn resolve_git_sync_file_conflict(
    &self,
    ctx: &Context<'_>,
    input: git_sync::ResolveFileConflictInput,
  ) -> Result<bool> {
    git_sync_helpers::resolve_git_sync_file_conflict(ctx, input).await
  }

  // -----------------------------------------------------------------------
  // Logging mutations (P33-C)
  // -----------------------------------------------------------------------

  // ─── Builtin Template Bridge (P125-TPL-S-04) ────────────────────────────

  async fn workspace_template_reconcile_slugs(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    locale: String,
    provision_sources: Option<bool>,
  ) -> Result<Vec<template_registry::BuiltinReconcileEntryType>> {
    auth::MutationRoot
      .workspace_template_reconcile_slugs(ctx, workspace_id, locale, provision_sources)
      .await
  }

  async fn report_template_builder_applied(
    &self,
    ctx: &Context<'_>,
    input: template_registry::ReportBuilderAppliedInput,
  ) -> Result<bool> {
    auth::MutationRoot.report_template_builder_applied(ctx, input).await
  }

  async fn report_template_builder_trashed(
    &self,
    ctx: &Context<'_>,
    workspace_id: String,
    slug: String,
  ) -> Result<bool> {
    auth::MutationRoot
      .report_template_builder_trashed(ctx, workspace_id, slug)
      .await
  }

  /// Cancel a queued PDF export job as the requester or as an admin.
  async fn cancel_pdf_export_job(&self, ctx: &Context<'_>, job_id: String) -> Result<bool> {
    pdf_export::PdfExportMutationRoot
      .cancel_pdf_export_job(ctx, job_id)
      .await
  }

  /// V2 export mutation (`P-PDF-TPL-11-{01,02}`). Accepts the full L3
  /// shape (locale, paper_size, image_quality, cover_page, toc_behavior,
  /// confidentiality_label, typed_inputs); runs the manifest-driven
  /// capability validator before dispatch and refuses
  /// off-capability inputs with `extensions.class = "CapabilityViolation"`.
  async fn export_pdf(
    &self,
    ctx: &Context<'_>,
    input: pdf_export::PdfExportInputV2Input,
  ) -> Result<pdf_export::PdfExportJobType> {
    pdf_export::PdfExportMutationRoot.export_pdf(ctx, input).await
  }

  /// Create a named document version from the current document state.
  async fn capture_document_history(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    request_key: ID,
    name: Option<String>,
    description: Option<String>,
  ) -> Result<document_version::DocumentHistoryCaptureType> {
    document_version::DocumentVersionMutationRoot
      .capture_document_history(ctx, workspace_id, doc_id, request_key, name, description)
      .await
  }

  /// Attach a name to an existing immutable document history state.
  #[allow(clippy::too_many_arguments)]
  async fn name_document_history_state(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    history_id: ID,
    expected_version_ids: Vec<ID>,
    name: String,
    description: Option<String>,
  ) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .name_document_history_state(
        ctx,
        workspace_id,
        doc_id,
        history_id,
        expected_version_ids,
        name,
        description,
      )
      .await
  }

  /// Create a named document version from the current document state.
  async fn create_document_version(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    label: String,
    description: Option<String>,
  ) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .create_document_version(ctx, workspace_id, doc_id, label, description)
      .await
  }

  /// Pin a named document version.
  async fn pin_document_version(&self, ctx: &Context<'_>, id: ID) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .pin_document_version(ctx, id)
      .await
  }

  /// Unpin a named document version.
  async fn unpin_document_version(&self, ctx: &Context<'_>, id: ID) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .unpin_document_version(ctx, id)
      .await
  }

  /// Update a named document version's mutable label/description metadata.
  async fn update_document_version(
    &self,
    ctx: &Context<'_>,
    id: ID,
    label: String,
    description: Option<String>,
  ) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .update_document_version(ctx, id, label, description)
      .await
  }

  /// Delete a non-pinned named document version.
  async fn delete_document_version(&self, ctx: &Context<'_>, id: ID) -> Result<bool> {
    document_version::DocumentVersionMutationRoot
      .delete_document_version(ctx, id)
      .await
  }

  /// Restore a named document version as a new document update and snapshot.
  async fn restore_document_version(
    &self,
    ctx: &Context<'_>,
    id: ID,
    expected_revision: Option<String>,
  ) -> Result<document_version::DocumentVersionType> {
    document_version::DocumentVersionMutationRoot
      .restore_document_version(ctx, id, expected_revision)
      .await
  }

  /// Update per-document versioning settings.
  async fn update_document_versioning_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    auto_version_on: Option<Vec<document_version::AutoVersionTriggerType>>,
    retention_count: Option<i32>,
    enabled: Option<bool>,
  ) -> Result<document_version::DocumentVersioningSettingsType> {
    document_version::DocumentVersionMutationRoot
      .update_document_versioning_settings(ctx, workspace_id, doc_id, auto_version_on, retention_count, enabled)
      .await
  }

  async fn update_workspace_history_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    input: document_version::UpdateWorkspaceHistorySettingsInput,
  ) -> Result<document_version::WorkspaceHistorySettingsType> {
    document_version::DocumentVersionMutationRoot
      .update_workspace_history_settings(ctx, workspace_id, input)
      .await
  }

  async fn transition_document_status(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    input: document_metadata_policy::TransitionDocumentStatusInput,
  ) -> Result<document_metadata_policy::TransitionDocumentStatusPayload> {
    document_metadata_policy::DocumentMetadataPolicyMutationRoot
      .transition_document_status(ctx, workspace_id, doc_id, input)
      .await
  }

  async fn update_workspace_document_settings(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    input: document_metadata_policy::UpdateWorkspaceDocumentSettingsInput,
  ) -> Result<document_metadata_policy::WorkspaceDocumentSettingsType> {
    document_metadata_policy::DocumentMetadataPolicyMutationRoot
      .update_workspace_document_settings(ctx, workspace_id, input)
      .await
  }

  async fn set_document_metadata(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    input: document_metadata::SetDocumentMetadataInput,
  ) -> Result<document_metadata::SetDocumentMetadataPayload> {
    document_metadata::DocumentMetadataMutationRoot
      .set_document_metadata(ctx, workspace_id, doc_id, input)
      .await
  }

  #[allow(clippy::too_many_arguments)]
  async fn configure_document_review_planning(
    &self,
    ctx: &Context<'_>,
    workspace_id: ID,
    doc_id: ID,
    enabled: bool,
    expected_metadata_revision: i64,
    lead_days: Option<i32>,
    renewal_interval: Option<document_metadata::DocumentReviewRenewalIntervalInput>,
    renew_valid_until: Option<bool>,
    destination_database_id: Option<ID>,
    reviewer_override_id: Option<ID>,
    auto_transition_status: Option<bool>,
    auto_version_on_approval: Option<bool>,
    create_handover_task: Option<bool>,
  ) -> Result<document_metadata::DocumentReviewPlanningType> {
    document_metadata::DocumentMetadataMutationRoot
      .configure_document_review_planning(
        ctx,
        workspace_id,
        doc_id,
        enabled,
        expected_metadata_revision,
        lead_days,
        renewal_interval,
        renew_valid_until,
        destination_database_id,
        reviewer_override_id,
        auto_transition_status,
        auto_version_on_approval,
        create_handover_task,
      )
      .await
  }
}
