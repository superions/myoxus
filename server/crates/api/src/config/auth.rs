// SPDX-License-Identifier: AGPL-3.0-or-later
//! Authentication, server, database, mail, doc, OAuth, captcha, WebSocket, MCP, and feature configuration.

use std::collections::HashMap;

use config::ConfigError;
use serde::{Deserialize, Serialize};

use myoxus_contracts::oauth_config::{OAuthCustomProviderConfig, OAuthProviderConfig};
use myoxus_workspace_import::WorkspaceImportConfig;

use super::AppConfig;
use super::jobs_worker::default_true;

pub(super) fn default_db_max_connections() -> u32 {
  50
}

pub(super) fn default_db_min_connections() -> u32 {
  2
}

pub(super) fn default_db_acquire_timeout_seconds() -> u64 {
  5
}

pub(super) fn default_auth_reject_plus_aliases() -> bool {
  true
}

pub(super) fn default_password_reset_ttl_seconds() -> i64 {
  myoxus_application::auth::DEFAULT_PASSWORD_RESET_TTL_SECONDS
}

/// Runtime authentication policy defaults.
///
/// These values are the server-owned baseline for new deployments. Admin
/// settings live in the `app_configs` table and override these YAML defaults at
/// runtime; see `graphql::config::typed_app_config_json` for the projection that
/// merges YAML defaults with DB overrides. Keep this type small and explicit:
/// only add fields here when the setting has a meaningful server default that
/// must be available even before an admin has written an `app_configs` row.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AuthConfig {
  #[serde(default = "default_true")]
  pub allow_signup: bool,
  #[serde(default = "default_true")]
  pub allow_signup_for_oauth: bool,
  #[serde(default)]
  pub allowed_email_domains: Vec<String>,
  #[serde(default = "default_auth_dns_timeout_seconds")]
  pub dns_timeout_seconds: u64,
  #[serde(default)]
  pub require_email_domain_verification: bool,
  #[serde(default)]
  pub require_email_verification: bool,
  /// Reject signup/login email local-parts containing `+`.
  ///
  /// This is intentionally enabled by default for self-hosted deployments where
  /// invite/account policy usually expects canonical mailbox identities. Admins
  /// can still disable it through `auth.reject_plus_aliases` in the runtime
  /// config UI/API, which writes an `app_configs` override.
  #[serde(default = "default_auth_reject_plus_aliases")]
  pub reject_plus_aliases: bool,
  /// Password length contract enforced by every password-setting ingress.
  #[serde(default)]
  pub password_requirements: PasswordRequirementsConfig,
  /// Lifetime of newly created password-reset tokens. This setting is bound
  /// once at process startup; Admin DB overrides therefore require restart.
  #[serde(default = "default_password_reset_ttl_seconds")]
  pub password_reset_ttl_seconds: i64,
  /// SAML 2.0 Service Provider configuration (SP-initiated SSO and OU group sync).
  #[serde(default)]
  pub saml: myoxus_contracts::saml_config::SamlConfig,
  /// Local TOTP multi-factor authentication policy.
  #[serde(default)]
  pub mfa: MfaConfig,
  /// SCIM 2.0 User & Group provisioning endpoint settings (`/scim/v2`).
  #[serde(default)]
  pub scim: ScimConfig,
}

/// Runtime SCIM 2.0 provisioning policy defaults.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct ScimConfig {
  /// Enable RFC 7643/7644 `/scim/v2` provisioning endpoints. Disabled by default.
  #[serde(default)]
  pub enabled: bool,
}

/// Runtime local TOTP MFA enforcement policy defaults.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct MfaConfig {
  /// Require enrolled local MFA for administrator password sign-ins.
  #[serde(default)]
  pub require_for_admins: bool,
  /// Require enrolled local MFA for all password-enabled local accounts.
  #[serde(default)]
  pub require_for_local_users: bool,
  /// Issuer label embedded in `otpauth://totp/` provisioning URIs.
  #[serde(default = "default_mfa_issuer")]
  pub issuer: String,
}

fn default_mfa_issuer() -> String {
  "Myoxus".to_string()
}

impl Default for MfaConfig {
  fn default() -> Self {
    Self {
      require_for_admins: false,
      require_for_local_users: false,
      issuer: default_mfa_issuer(),
    }
  }
}

pub(super) const fn default_auth_dns_timeout_seconds() -> u64 {
  5
}

impl Default for AuthConfig {
  fn default() -> Self {
    Self {
      allow_signup: true,
      allow_signup_for_oauth: true,
      allowed_email_domains: Vec::new(),
      dns_timeout_seconds: default_auth_dns_timeout_seconds(),
      require_email_domain_verification: false,
      require_email_verification: false,
      reject_plus_aliases: default_auth_reject_plus_aliases(),
      password_requirements: PasswordRequirementsConfig::default(),
      password_reset_ttl_seconds: default_password_reset_ttl_seconds(),
      saml: myoxus_contracts::saml_config::SamlConfig::default(),
      mfa: MfaConfig::default(),
      scim: ScimConfig::default(),
    }
  }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct PasswordRequirementsConfig {
  #[serde(default = "default_password_min_length")]
  pub min: usize,
  #[serde(default = "default_password_max_length")]
  pub max: usize,
}

impl Default for PasswordRequirementsConfig {
  fn default() -> Self {
    Self {
      min: default_password_min_length(),
      max: default_password_max_length(),
    }
  }
}

pub(super) const fn default_password_min_length() -> usize {
  myoxus_application::auth::DEFAULT_PASSWORD_MIN_LENGTH
}

pub(super) const fn default_password_max_length() -> usize {
  myoxus_application::auth::DEFAULT_PASSWORD_MAX_LENGTH
}

/// Resolve the restart-bound password-reset TTL from the universal
/// `app_configs` snapshot. Runtime requests never read this value directly;
/// only a process restart materializes a newly persisted override.
pub fn resolve_password_reset_ttl_seconds(
  config: &AppConfig,
  app_config_values: &HashMap<String, serde_json::Value>,
) -> Result<i64, ConfigError> {
  let value = match app_config_values.get("auth.password_reset_ttl_seconds") {
    None => config.auth.password_reset_ttl_seconds,
    Some(value) => value
      .as_i64()
      .ok_or_else(|| ConfigError::Message("auth.password_reset_ttl_seconds must be an integer".to_string()))?,
  };
  myoxus_application::auth::validate_password_reset_ttl_seconds(value).map_err(|_| {
    ConfigError::Message(format!(
      "auth.password_reset_ttl_seconds must be between {} and {}, got {value}",
      myoxus_application::auth::MIN_PASSWORD_RESET_TTL_SECONDS,
      myoxus_application::auth::MAX_PASSWORD_RESET_TTL_SECONDS
    ))
  })
}

/// PostgreSQL connection pool configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DatabaseConfig {
  /// Full PostgreSQL connection URL (`postgres://user:pass@host/db`).
  pub url: String,
  /// Maximum number of connections the pool will open. Increase under high concurrency,
  /// but keep below PostgreSQL's `max_connections` limit minus connections used by other services.
  #[serde(default = "default_db_max_connections")]
  pub max_connections: u32,
  /// Minimum number of idle connections the pool keeps alive. Prevents cold-start latency
  /// on the first requests after a quiet period.
  #[serde(default = "default_db_min_connections")]
  pub min_connections: u32,
  /// Seconds to wait for a pool connection before returning PoolTimedOut.
  /// Low values let WebSocket ACK handlers fail fast instead of hanging.
  #[serde(default = "default_db_acquire_timeout_seconds")]
  pub acquire_timeout_seconds: u64,
}

/// HTTP server and session lifetime configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ServerConfig {
  /// Human-readable server name exposed to clients.
  #[serde(default = "default_server_name")]
  pub name: String,
  /// TCP port the server listens on. Typically 3001; fronted by Nginx at 3010.
  pub port: u16,
  /// IP address to bind to. Use `"0.0.0.0"` to accept connections from all interfaces,
  /// or `"127.0.0.1"` for local-only access.
  pub host: String,
  /// Public origin URL (e.g. `https://myoxus.example.com`). Used for redirect URIs,
  /// email links, and CORS validation.
  pub origin: String,
  /// Maximum session lifetime in seconds. After this many seconds a session is invalid
  /// regardless of activity.
  pub session_ttl: i64,
  /// Session refresh threshold in seconds. Sessions are proactively refreshed when
  /// they have less than `session_ttr` seconds of lifetime remaining.
  pub session_ttr: i64,
  /// TTL for magic-link / OTP verification tokens, in seconds (default: 1800 = 30 min).
  #[serde(default = "default_magic_link_ttl_seconds")]
  pub magic_link_ttl_seconds: i64,
  /// Graceful shutdown timeout in seconds. Worker handles are given this
  /// long to finish before the process exits. Default: 5.
  #[serde(default = "default_shutdown_timeout_seconds")]
  pub shutdown_timeout_seconds: u64,
  /// Deployment mode reported to clients via `serverConfig.deploymentType` and
  /// `serverConfig.type`.  Controls client-side socket transport
  /// (`"standalone"` → polling+WS upgrade, `"cloud"` → WS-only), telemetry
  /// method, admin UI modules, sign-in flow and desktop invite dialogs.
  ///
  /// Valid values: `"standalone"`, `"cloud"`. GraphQL projects these as the
  /// PascalCase values `"Standalone"` / `"Cloud"`.
  #[serde(default = "default_deployment_type")]
  pub deployment_type: String,
}

pub(super) fn default_server_name() -> String {
  "Myoxus Server".to_string()
}

pub(super) fn default_magic_link_ttl_seconds() -> i64 {
  1800 // 30 minutes
}

pub(super) fn default_shutdown_timeout_seconds() -> u64 {
  5
}

pub(super) fn default_deployment_type() -> String {
  "standalone".to_string()
}

pub(super) fn default_crypto_private_key() -> String {
  "myoxus-change-me-private-key".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct CryptoConfig {
  #[serde(default = "default_crypto_private_key")]
  pub private_key: String,
}

impl Default for CryptoConfig {
  fn default() -> Self {
    Self {
      private_key: default_crypto_private_key(),
    }
  }
}

pub(super) fn default_throttle_enabled() -> bool {
  false
}

pub(super) fn default_throttle_ttl_ms() -> u64 {
  60_000
}

pub(super) fn default_throttle_limit_default() -> u32 {
  120
}

pub(super) fn default_throttle_limit_strict() -> u32 {
  20
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ThrottlePolicyConfig {
  #[serde(default = "default_throttle_ttl_ms")]
  pub ttl_ms: u64,
  #[serde(default)]
  pub limit: u32,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ThrottlePoliciesConfig {
  #[serde(default)]
  pub default: ThrottlePolicyConfig,
  #[serde(default = "default_throttle_strict_policy")]
  pub strict: ThrottlePolicyConfig,
}

pub(super) fn default_throttle_strict_policy() -> ThrottlePolicyConfig {
  ThrottlePolicyConfig {
    ttl_ms: default_throttle_ttl_ms(),
    limit: default_throttle_limit_strict(),
  }
}

impl Default for ThrottlePolicyConfig {
  fn default() -> Self {
    Self {
      ttl_ms: default_throttle_ttl_ms(),
      limit: default_throttle_limit_default(),
    }
  }
}

impl Default for ThrottlePoliciesConfig {
  fn default() -> Self {
    Self {
      default: ThrottlePolicyConfig::default(),
      strict: default_throttle_strict_policy(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ThrottleConfig {
  #[serde(default = "default_throttle_enabled")]
  pub enabled: bool,
  #[serde(default)]
  pub throttlers: ThrottlePoliciesConfig,
}

impl Default for ThrottleConfig {
  fn default() -> Self {
    Self {
      enabled: default_throttle_enabled(),
      throttlers: ThrottlePoliciesConfig::default(),
    }
  }
}

pub(super) fn default_doc_history_interval_ms() -> u64 {
  myoxus_application::document_version::DEFAULT_EDIT_CAPTURE_INTERVAL_MS as u64
}

pub(super) fn default_doc_history_enabled() -> bool {
  true
}

pub(super) fn deserialize_doc_history_interval_ms<'de, D>(deserializer: D) -> Result<u64, D::Error>
where
  D: serde::Deserializer<'de>,
{
  let value = u64::deserialize(deserializer)?;
  if value == 0 || value > 86_400_000 {
    return Err(serde::de::Error::custom(
      "doc.history.interval must be positive and no greater than 86400000 milliseconds",
    ));
  }
  Ok(value.max(myoxus_application::document_version::MIN_EDIT_CAPTURE_INTERVAL_MS as u64))
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct DocExperimentalConfig {
  #[serde(default)]
  pub yocto: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DocHistoryConfig {
  #[serde(default = "default_doc_history_enabled")]
  pub enabled: bool,
  #[serde(
    default = "default_doc_history_interval_ms",
    deserialize_with = "deserialize_doc_history_interval_ms"
  )]
  pub interval: u64,
}

impl Default for DocHistoryConfig {
  fn default() -> Self {
    Self {
      enabled: default_doc_history_enabled(),
      interval: default_doc_history_interval_ms(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DocConfig {
  /// Shared pull/external-write decoder admission; applied only at startup.
  #[serde(
    default = "default_doc_decoder_concurrency",
    deserialize_with = "myoxus_contracts::effective_config::deserialize_doc_decoder_concurrency"
  )]
  pub decoder_concurrency: usize,
  #[serde(default)]
  pub experimental: DocExperimentalConfig,
  #[serde(default)]
  pub history: DocHistoryConfig,
  #[serde(default)]
  pub ingress: DocIngressConfig,
}

pub(super) fn default_doc_decoder_concurrency() -> usize {
  myoxus_contracts::effective_config::DEFAULT_DOC_DECODER_CONCURRENCY
}

impl Default for DocConfig {
  fn default() -> Self {
    Self {
      decoder_concurrency: default_doc_decoder_concurrency(),
      experimental: DocExperimentalConfig::default(),
      history: DocHistoryConfig::default(),
      ingress: DocIngressConfig::default(),
    }
  }
}

pub(super) fn default_doc_ingress_max_update_mb() -> u64 {
  32
}

/// Startup-only limits for bytes received from external document clients.
///
/// The limit is applied after Base64 transport decoding and before any
/// persistence, cache invalidation, compaction or broadcast side effect.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct DocIngressConfig {
  #[serde(default = "default_doc_ingress_max_update_mb")]
  pub max_update_mb: u64,
}

impl Default for DocIngressConfig {
  fn default() -> Self {
    Self {
      max_update_mb: default_doc_ingress_max_update_mb(),
    }
  }
}

impl DocIngressConfig {
  /// Convert the configured MiB value without allowing arithmetic or host
  /// pointer-width overflow. Startup validation rejects `None`.
  pub fn max_update_bytes(&self) -> Option<usize> {
    self
      .max_update_mb
      .checked_mul(1024 * 1024)
      .and_then(|bytes| usize::try_from(bytes).ok())
      .filter(|bytes| *bytes > 0)
  }
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct DocServiceConfig {
  pub endpoint: Option<String>,
}

pub(super) fn default_client_version_control_enabled() -> bool {
  true
}

pub(super) fn default_client_required_version() -> String {
  ">=0.41.5".to_string()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct ClientVersionControlConfig {
  #[serde(default = "default_client_version_control_enabled")]
  pub enabled: bool,
  #[serde(default = "default_client_required_version")]
  pub required_version: String,
}

impl Default for ClientVersionControlConfig {
  fn default() -> Self {
    Self {
      enabled: default_client_version_control_enabled(),
      required_version: default_client_required_version(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Serialize, Default)]
pub struct ClientConfig {
  #[serde(default)]
  pub download_url: String,
  #[serde(default)]
  pub clipboard_http_fallback: bool,
  #[serde(default)]
  pub version_control: ClientVersionControlConfig,
}

pub(super) fn default_i18n_default_locale() -> String {
  "en".to_string()
}

pub(super) fn default_i18n_available_locales() -> Vec<String> {
  vec![
    "en".to_string(),
    "de".to_string(),
    "fr".to_string(),
    "it".to_string(),
    "es".to_string(),
    "pl".to_string(),
    "uk".to_string(),
    "nl".to_string(),
    "pt-BR".to_string(),
    "el-GR".to_string(),
  ]
}

pub(super) fn default_i18n_default_currency() -> String {
  myoxus_domain::database::default_database_currency_code()
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct I18nConfig {
  #[serde(default = "default_i18n_default_locale")]
  pub default_locale: String,
  #[serde(default = "default_i18n_available_locales")]
  pub available_locales: Vec<String>,
  #[serde(default = "default_i18n_default_currency")]
  pub default_currency: String,
}

impl Default for I18nConfig {
  fn default() -> Self {
    Self {
      default_locale: default_i18n_default_locale(),
      available_locales: default_i18n_available_locales(),
      default_currency: default_i18n_default_currency(),
    }
  }
}

pub(super) fn default_admin_i18n_default_locale() -> String {
  "en".to_string()
}

/// Language configuration for the admin frontend.
///
/// Separate from the web-frontend `i18n` configuration so admins can
/// set the admin panel language independently of the end-user locale.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct AdminI18nConfig {
  /// BCP-47 locale tag for the admin panel UI (e.g. `"en"`, `"de"`).
  /// Defaults to `"en"` when not configured.
  #[serde(default = "default_admin_i18n_default_locale")]
  pub default_locale: String,
}

impl Default for AdminI18nConfig {
  fn default() -> Self {
    Self {
      default_locale: default_admin_i18n_default_locale(),
    }
  }
}

/// Outgoing email (SMTP) configuration.
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct MailConfig {
  /// RFC 5321 sender address used in the `From:` header (e.g. `noreply@myoxus.example.com`).
  pub sender: String,
  /// SMTP server hostname. When `None`, email sending is disabled and operations
  /// that would send mail are silently skipped.
  pub smtp_host: Option<String>,
  /// SMTP server port. Common values: 25 (plain), 465 (TLS), 587 (STARTTLS).
  pub smtp_port: u16,
  /// Optional hostname announced to the SMTP relay via EHLO/HELO.
  #[serde(default)]
  pub smtp_name: Option<String>,
  /// SMTP authentication username. Leave `None` for unauthenticated relays.
  pub smtp_user: Option<String>,
  /// SMTP authentication password. Keep this secret and never log it.
  pub smtp_pass: Option<String>,
  /// Explicit SMTP wire transport. The configured port never changes this mode.
  #[serde(default)]
  pub smtp_transport: myoxus_infrastructure::mail::SmtpTransportMode,
  /// Require a certificate that chains to a trusted root for TLS transports.
  #[serde(default = "default_true")]
  pub smtp_verify_certificate: bool,
  /// Recipient domains routed through the fallback endpoint.
  #[serde(default)]
  pub fallback_domains: Vec<String>,
  /// Optional secondary SMTP endpoint for the configured fallback domains.
  #[serde(default)]
  pub fallback_smtp: Option<FallbackSmtpConfig>,
  /// When `true`, system notification emails (e.g. workspace invitations) are sent.
  /// Safe to disable in development to avoid accidental outbound mail.
  #[serde(default)]
  pub enable_notification_emails: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct FallbackSmtpConfig {
  pub host: String,
  pub port: u16,
  #[serde(default)]
  pub name: Option<String>,
  #[serde(default)]
  pub username: Option<String>,
  #[serde(default)]
  pub password: Option<String>,
  #[serde(default)]
  pub transport: myoxus_infrastructure::mail::SmtpTransportMode,
  #[serde(default = "default_true")]
  pub verify_certificate: bool,
  pub sender: String,
}

impl MailConfig {
  /// Build the SMTP adapter transport config (mail templates come from a live
  /// `MailTemplateProvider`, never a host filesystem path).
  pub fn into_adapter_config(self) -> myoxus_infrastructure::mail::MailConfig {
    let c = self;
    let fallback_smtp = c
      .fallback_smtp
      .map(|fallback| myoxus_infrastructure::mail::FallbackMailConfig {
        smtp: myoxus_infrastructure::mail::SmtpTransportConfig {
          host: fallback.host,
          port: fallback.port,
          name: fallback.name,
          username: fallback.username,
          password: fallback.password,
          transport: fallback.transport,
          verify_certificate: fallback.verify_certificate,
        },
        from_email: fallback.sender,
      });
    myoxus_infrastructure::mail::MailConfig {
      smtp_host: c.smtp_host.unwrap_or_default(),
      smtp_port: c.smtp_port,
      smtp_name: c.smtp_name,
      smtp_user: c.smtp_user,
      smtp_pass: c.smtp_pass,
      smtp_transport: c.smtp_transport,
      smtp_verify_certificate: c.smtp_verify_certificate,
      fallback_smtp,
      fallback_domains: c.fallback_domains,
      from_email: c.sender,
    }
  }
}

/// Operator-owned template root captured at startup; edits require a restart.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct TemplatesConfig {
  /// Relative paths resolve from the API process working directory.
  pub root_dir: String,
}

impl Default for TemplatesConfig {
  fn default() -> Self {
    Self {
      root_dir: "./templates".into(),
    }
  }
}

#[derive(Debug, Clone, Serialize)]
pub struct OAuthConfig {
  pub google_client_id: Option<String>,
  pub google_client_secret: Option<String>,
  pub github_client_id: Option<String>,
  pub github_client_secret: Option<String>,
  #[serde(default)]
  pub providers: HashMap<String, OAuthCustomProviderConfig>,
}

impl<'de> Deserialize<'de> for OAuthConfig {
  fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
  where
    D: serde::Deserializer<'de>,
  {
    #[derive(Deserialize)]
    struct OAuthConfigSource {
      google_client_id: Option<String>,
      google_client_secret: Option<String>,
      github_client_id: Option<String>,
      github_client_secret: Option<String>,
      #[serde(default)]
      providers: HashMap<String, serde_json::Value>,
    }

    let source = OAuthConfigSource::deserialize(deserializer)?;
    let providers = source
      .providers
      .into_iter()
      .map(|(name, value)| {
        myoxus_contracts::oauth_config::decode_oauth_provider_named(&name, value)
          .map(|provider| {
            let provider = match provider {
              OAuthProviderConfig::Simple(provider) => provider.into(),
              OAuthProviderConfig::Custom(provider) => *provider,
            };
            (name, provider)
          })
          .map_err(serde::de::Error::custom)
      })
      .collect::<Result<_, _>>()?;
    Ok(Self {
      google_client_id: source.google_client_id,
      google_client_secret: source.google_client_secret,
      github_client_id: source.github_client_id,
      github_client_secret: source.github_client_secret,
      providers,
    })
  }
}

impl OAuthConfig {
  pub fn custom_provider(&self, name: &str) -> Option<&OAuthCustomProviderConfig> {
    let normalized = name.to_ascii_lowercase();
    self.providers.get(&normalized).or_else(|| {
      self
        .providers
        .iter()
        .find_map(|(key, value)| key.eq_ignore_ascii_case(&normalized).then_some(value))
    })
  }

  /// Resolve credentials for a built-in provider from the structured provider
  /// map first, retaining the deployed top-level fields as a fallback. OAuth
  /// login and background consumers must use the same precedence.
  pub fn built_in_provider_credentials(&self, name: &str) -> Option<(&str, &str)> {
    let normalized = name.to_ascii_lowercase();
    if let Some(provider) = self.custom_provider(&normalized) {
      return Some((&provider.client_id, &provider.client_secret));
    }
    match normalized.as_str() {
      "google" => self
        .google_client_id
        .as_deref()
        .zip(self.google_client_secret.as_deref()),
      "github" => self
        .github_client_id
        .as_deref()
        .zip(self.github_client_secret.as_deref()),
      _ => None,
    }
  }

  pub fn is_provider_enabled(&self, name: &str) -> bool {
    let normalized = name.to_ascii_lowercase();
    match normalized.as_str() {
      "google" | "github" => self.built_in_provider_credentials(&normalized).is_some(),
      _ => self.custom_provider(&normalized).is_some(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct CalendarWebhookConfig {
  #[serde(default)]
  pub enabled: bool,
  pub token: Option<String>,
  /// Base URL that Google will use to deliver push notifications.
  ///
  /// Set via `MYOXUS__CALENDAR__GOOGLE_WEBHOOK__WEBHOOK_BASE_URL` or in
  /// `config/local.yaml` under `calendar.google_webhook.webhook_base_url`.
  ///
  /// The full callback URL becomes `{webhook_base_url}/api/calendar/webhook/google`.
  pub webhook_base_url: Option<String>,
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct CalendarConfig {
  #[serde(default)]
  pub google_webhook: CalendarWebhookConfig,
  #[serde(default)]
  pub google: Option<serde_json::Value>,
  #[serde(default)]
  pub caldav: Option<serde_json::Value>,
}

// ─── AppConfig modules without dedicated structs ─────────────────────────────

pub(super) fn default_mcp_enabled() -> bool {
  true
}

pub(super) fn default_mcp_document_export_max_bytes() -> usize {
  8 * 1024 * 1024
}

#[derive(Debug, Clone, Default, Deserialize, Serialize)]
pub struct McpOAuthConfig {
  /// Enable instance-local MCP OAuth 2.0 discovery, authorization, token and
  /// bearer authentication flows. Defaults to `false`; effective availability
  /// is always `mcp.enabled && mcp.oauth.enabled`.
  #[serde(default)]
  pub enabled: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct McpConfig {
  #[serde(default = "default_mcp_enabled")]
  pub enabled: bool,
  #[serde(default)]
  pub oauth: McpOAuthConfig,
  /// Maximum serialized `read_doc` projection/export envelope size.
  #[serde(
    default = "default_mcp_document_export_max_bytes",
    rename = "documentExportMaxBytes",
    alias = "document_export_max_bytes"
  )]
  pub document_export_max_bytes: usize,
}

impl Default for McpConfig {
  fn default() -> Self {
    Self {
      enabled: default_mcp_enabled(),
      oauth: McpOAuthConfig::default(),
      document_export_max_bytes: default_mcp_document_export_max_bytes(),
    }
  }
}

pub(super) fn default_indexer_batch_size() -> i32 {
  50
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct IndexerConfig {
  #[serde(default)]
  pub enabled: bool,
  #[serde(default)]
  pub provider_type: Option<String>,
  #[serde(default)]
  pub provider_endpoint: Option<String>,
  #[serde(default)]
  pub provider_api_key: Option<String>,
  #[serde(default)]
  pub provider_username: Option<String>,
  #[serde(default)]
  pub provider_password: Option<String>,
  #[serde(default = "default_indexer_batch_size")]
  pub auto_index_batch_size: i32,
}

pub(super) fn default_captcha_algorithm() -> String {
  // altcha-lib-rs v0.3.x supports SHA-256 (default, widest client-widget
  // compat), SHA-384 and SHA-512.  Argon2id/Scrypt exist only in the JS/Go
  // reference libs and are not available in the Rust port.
  "SHA-256".to_string()
}

pub(super) fn default_captcha_challenge_expires_seconds() -> u64 {
  1800 // 30 minutes
}

pub(super) fn default_captcha_max_number() -> u64 {
  50_000 // ~1 s solver time on an average desktop
}

pub(super) fn default_captcha_rate_limit_per_ip_per_min() -> u32 {
  10
}

pub(super) fn default_captcha_rate_limit_per_account_per_hour() -> u32 {
  5
}

pub(super) fn default_captcha_honeypot_field_name() -> String {
  "website".to_string()
}

/// CAPTCHA verification for sign-up, sign-in and password-reset endpoints.
///
/// Uses ALTCHA proof-of-work (self-hosted, no third-party calls, DSGVO-compliant).
/// When `enabled = true`, `hmac_key` MUST be set via `MYOXUS__CAPTCHA__HMAC_KEY`
/// or YAML — otherwise server start-up fails (INV-CAPTCHA-01).
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CaptchaConfig {
  /// Master switch.  When false, `/api/auth/challenge` returns 503 and the
  /// verification middleware is a no-op.
  pub enabled: bool,
  /// PoW algorithm.  One of: `SHA-256`, `SHA-384`, `SHA-512`, `Argon2id`, `Scrypt`.
  pub algorithm: String,
  /// HMAC signing key for challenge payloads.  **Sensitive — never log.**
  /// Must be set (≥32 chars recommended) when `enabled = true`.
  pub hmac_key: String,
  /// Maximum age (seconds) of a challenge before verify rejects it.
  pub challenge_expires_seconds: u64,
  /// Upper bound on the solver counter.  Higher = slower solve, better PoW.
  pub max_number: u64,
  /// Per-IP rate limit for sign-up/sign-in/password-reset captcha attempts.
  pub rate_limit_per_ip_per_min: u32,
  /// Per-account rate limit (by e-mail hash) for captcha attempts.
  pub rate_limit_per_account_per_hour: u32,
  /// Honeypot form-field name.  Submissions where this field is non-empty
  /// are rejected (bot trap).
  pub honeypot_field_name: String,
}

impl Default for CaptchaConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      algorithm: default_captcha_algorithm(),
      hmac_key: String::new(),
      challenge_expires_seconds: default_captcha_challenge_expires_seconds(),
      max_number: default_captcha_max_number(),
      rate_limit_per_ip_per_min: default_captcha_rate_limit_per_ip_per_min(),
      rate_limit_per_account_per_hour: default_captcha_rate_limit_per_account_per_hour(),
      honeypot_field_name: default_captcha_honeypot_field_name(),
    }
  }
}

pub(super) fn default_ws_transports() -> Vec<String> {
  vec!["websocket".into(), "polling".into()]
}

pub(super) fn default_ws_max_buffer_mb() -> u64 {
  100 // 100 MB — matches NestJS upstream default
}

pub(super) fn default_ws_broadcast_channel_capacity() -> usize {
  4096
}

pub(super) fn default_ws_ping_interval_seconds() -> u64 {
  60
}

pub(super) fn default_ws_max_connections_per_second_per_client() -> u32 {
  10
}

pub(super) fn default_eio_ping_interval_seconds() -> u64 {
  60
}

pub(super) fn default_eio_ping_timeout_seconds() -> u64 {
  120
}

#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct WebSocketConfig {
  #[serde(default = "default_ws_transports")]
  pub transports: Vec<String>,
  /// Maximum HTTP buffer size in MB. Default 100 MB — matches NestJS upstream.
  ///
  /// **Backwards compatibility**: Also accepts deprecated YAML key `maxHttpBufferSize`.
  /// Values > 1024 are auto-converted from bytes to MB by
  /// `apply_storage_mb_bytes_migration()`.
  #[serde(default = "default_ws_max_buffer_mb", alias = "maxHttpBufferSize")]
  pub max_http_buffer_size_mb: u64,
  /// Capacity of the broadcast channels used for notification and copilot
  /// fan-out.  Higher values reduce the chance of dropped messages under
  /// burst load but consume more memory.
  #[serde(default = "default_ws_broadcast_channel_capacity")]
  pub broadcast_channel_capacity: usize,
  /// Interval in seconds between WebSocket analytics flush ticks.
  #[serde(default = "default_ws_ping_interval_seconds")]
  pub ping_interval_seconds: u64,
  /// Maximum new Socket.IO namespace connections admitted per second for one
  /// client and one account across all API replicas. Existing sockets and
  /// events on them are not counted.
  #[serde(default = "default_ws_max_connections_per_second_per_client")]
  pub max_connections_per_second_per_client: u32,
  /// Engine.IO ping interval in seconds.  The server sends a ping frame every
  /// `eio_ping_interval_seconds`.  Default 60 s — generous enough to survive
  /// browser background-tab timer throttling (Chrome/Firefox throttle to
  /// ≥60 s).  The socketioxide library default (25 s) is too aggressive and
  /// causes spurious disconnects when the tab is inactive.
  #[serde(default = "default_eio_ping_interval_seconds")]
  pub eio_ping_interval_seconds: u64,
  /// Engine.IO ping timeout in seconds.  After sending a ping, the server
  /// waits this long for a pong before disconnecting.  Default 120 s —
  /// browsers in background can delay responses by 60+ seconds.
  #[serde(default = "default_eio_ping_timeout_seconds")]
  pub eio_ping_timeout_seconds: u64,
}

impl Default for WebSocketConfig {
  fn default() -> Self {
    Self {
      transports: default_ws_transports(),
      max_http_buffer_size_mb: default_ws_max_buffer_mb(),
      broadcast_channel_capacity: default_ws_broadcast_channel_capacity(),
      ping_interval_seconds: default_ws_ping_interval_seconds(),
      max_connections_per_second_per_client: default_ws_max_connections_per_second_per_client(),
      eio_ping_interval_seconds: default_eio_ping_interval_seconds(),
      eio_ping_timeout_seconds: default_eio_ping_timeout_seconds(),
    }
  }
}

impl WebSocketConfig {
  /// Convert max_http_buffer_size_mb to bytes (overflow-safe).
  pub fn max_http_buffer_size(&self) -> u64 {
    self.max_http_buffer_size_mb.saturating_mul(1_048_576)
  }
}

pub(super) fn default_http_proxy_timeout_seconds() -> u64 {
  10
}

/// Configuration for outbound HTTP proxy requests (doc-service proxy,
/// Unsplash API, etc.).
#[derive(Debug, Clone, Deserialize, Serialize)]
pub struct HttpConfig {
  /// Timeout in seconds for outbound proxy HTTP requests (doc-service proxy,
  /// copilot Unsplash proxy).
  #[serde(default = "default_http_proxy_timeout_seconds")]
  pub proxy_timeout_seconds: u64,
}

impl Default for HttpConfig {
  fn default() -> Self {
    Self {
      proxy_timeout_seconds: default_http_proxy_timeout_seconds(),
    }
  }
}

#[derive(Debug, Clone, Deserialize, Default, Serialize)]
pub struct FlagsConfig {
  #[serde(default)]
  pub allow_guest_demo_workspace: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CleanupConfig {
  pub audit_retention_days: i64,
  pub deleted_overview_retention_days: i64,
  pub history_retention_days: i64,
  pub notification_retention_days: i64,
  pub pending_blob_retention_hours: i64,
  pub outbox_retention_days: i64,
}

impl Default for CleanupConfig {
  fn default() -> Self {
    Self {
      audit_retention_days: 0,
      deleted_overview_retention_days: 30,
      history_retention_days: 30,
      notification_retention_days: 90,
      pending_blob_retention_hours: 24,
      outbox_retention_days: 7,
    }
  }
}

/// Optional SIEM NDJSON webhook delivery settings under `audit.siem.*`.
#[derive(Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct AuditSiemRuntimeConfig {
  pub enabled: bool,
  pub endpoint: String,
  pub secret: String,
  pub timeout_seconds: u64,
}

impl Default for AuditSiemRuntimeConfig {
  fn default() -> Self {
    Self {
      enabled: false,
      endpoint: String::new(),
      secret: String::new(),
      timeout_seconds: 10,
    }
  }
}

impl std::fmt::Debug for AuditSiemRuntimeConfig {
  fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
    f.debug_struct("AuditSiemRuntimeConfig")
      .field("enabled", &self.enabled)
      .field("endpoint", &self.endpoint)
      .field("secret", &if self.secret.is_empty() { "" } else { "***REDACTED***" })
      .field("timeout_seconds", &self.timeout_seconds)
      .finish()
  }
}

/// Top-level `audit` configuration section.
#[derive(Debug, Clone, Default, Deserialize, Serialize)]
#[serde(default)]
pub struct AuditConfig {
  pub siem: AuditSiemRuntimeConfig,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct DocumentVersioningConfig {
  pub default_enabled: bool,
  pub default_auto_version_on_pdf_export: bool,
  pub default_retention_count: i32,
}

impl Default for DocumentVersioningConfig {
  fn default() -> Self {
    Self {
      default_enabled: true,
      default_auto_version_on_pdf_export: true,
      default_retention_count: 10,
    }
  }
}

/// Limits for server-backed Databases.
///
/// These values are materialized at startup and deliberately marked
/// restart-required in the Admin config registry: the database service receives
/// a snapshot of this struct during API state wiring.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DatabasesConfig {
  pub max_fields_per_database: usize,
  pub max_views_per_database: usize,
  pub default_rows_per_page: i64,
  pub max_rows_per_page: i64,
  pub max_cell_text_bytes: usize,
  pub csv_max_bytes: usize,
  pub csv_max_rows: usize,
  pub csv_max_columns: usize,
  pub csv_sample_rows_for_type_inference: usize,
  /// Hard byte cap on Notion HTML/ZIP import payloads (P-DB-29).
  pub notion_max_bytes: usize,
  pub max_reminders_per_user_per_cell: usize,
  pub max_reminder_offset_minutes: i64,
}

impl Default for DatabasesConfig {
  fn default() -> Self {
    Self {
      max_fields_per_database: 100,
      max_views_per_database: 25,
      default_rows_per_page: 100,
      max_rows_per_page: 500,
      max_cell_text_bytes: 16_384,
      csv_max_bytes: 5_242_880,
      csv_max_rows: 10_000,
      csv_max_columns: 100,
      csv_sample_rows_for_type_inference: 100,
      notion_max_bytes: 67_108_864,
      max_reminders_per_user_per_cell: 5,
      max_reminder_offset_minutes: 525_600,
    }
  }
}

/// Server-owned configuration for account/workspace operations.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
#[serde(default)]
pub struct WorkspaceConfig {
  #[serde(rename = "import")]
  pub r#import: WorkspaceImportConfig,
}

/// Limits for server-owned Workspace Automations.
///
/// These values are materialized at API/worker start into
/// `WorkspaceAutomationLimits`; Admin marks them restart-required because runs
/// must keep stable retry, rate-limit and action-count envelopes.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct WorkspaceAutomationConfig {
  pub enabled: bool,
  pub max_actions_per_run: usize,
  pub max_runs_per_minute: i64,
  pub webhook_timeout_seconds: u64,
  pub max_retry_attempts: i32,
}

impl Default for WorkspaceAutomationConfig {
  fn default() -> Self {
    Self {
      enabled: true,
      max_actions_per_run: 25,
      max_runs_per_minute: 300,
      webhook_timeout_seconds: 10,
      max_retry_attempts: 5,
    }
  }
}

/// Limits for the server-authoritative Document Graph.
///
/// These values are materialized at API/worker start into
/// `DocumentGraphLimits`; Admin marks them restart-required because live
/// reindex jobs must keep a stable extraction and redaction envelope.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct DocumentGraphConfig {
  pub max_graph_nodes: usize,
  pub max_graph_edges: usize,
  pub max_occurrences_per_edge: usize,
  pub max_reindex_batch: i64,
  pub max_catch_up_workspaces: i64,
  pub preview_max_chars: usize,
  pub stale_after_seconds: i64,
  pub enqueue_delay_ms: i64,
  pub max_reindex_attempts: i32,
}

impl Default for DocumentGraphConfig {
  fn default() -> Self {
    Self {
      max_graph_nodes: 250,
      max_graph_edges: 500,
      max_occurrences_per_edge: 25,
      max_reindex_batch: 100,
      max_catch_up_workspaces: 25,
      preview_max_chars: 256,
      stale_after_seconds: 300,
      enqueue_delay_ms: 0,
      max_reindex_attempts: 5,
    }
  }
}

/// CORS configuration.
///
/// The CORS layer always allows the server's own `server.origin` plus any
/// origins whose scheme matches an entry in `app_origins` (Desktop/Electron/
/// Tauri/Capacitor apps).  Additional web origins can be added via
/// `allowed_origins`.
#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default)]
pub struct CorsConfig {
  /// Additional allowed origins beyond `server.origin` and app origins.
  pub allowed_origins: Vec<String>,
  /// `Access-Control-Max-Age` in seconds (default: 86400 = 1 day).
  pub max_age_seconds: u64,
  /// URI schemes (or literal values like `"null"`) that are always accepted
  /// as app origins.  An incoming `Origin` header is accepted when it equals
  /// an entry or starts with one (prefix match).
  #[serde(default = "default_cors_app_origins")]
  pub app_origins: Vec<String>,
  /// Custom HTTP headers allowed in CORS requests (in addition to the
  /// always-allowed `Content-Type`, `Authorization`, and `Cookie`).
  #[serde(default = "default_cors_custom_headers")]
  pub allowed_custom_headers: Vec<String>,
}

pub(super) fn default_cors_app_origins() -> Vec<String> {
  vec![
    "file://".into(),
    "null".into(),
    "app://".into(),
    "assets://".into(),
    "myoxus-app://".into(),
    "tauri://".into(),
    "myoxus://".into(),
    "capacitor://".into(),
  ]
}

pub(super) fn default_cors_custom_headers() -> Vec<String> {
  vec![
    "x-myoxus-version".into(),
    "x-myoxus-client".into(),
    "x-myoxus-client-format".into(),
    "x-myoxus-client-capabilities".into(),
    "x-myoxus-csrf-token".into(),
    "x-affine-version".into(),
    "x-request-id".into(),
    "x-operation-name".into(),
    "x-definition-name".into(),
    "x-apollo-operation-name".into(),
  ]
}

impl Default for CorsConfig {
  fn default() -> Self {
    Self {
      allowed_origins: Vec::new(),
      max_age_seconds: 86400,
      app_origins: default_cors_app_origins(),
      allowed_custom_headers: default_cors_custom_headers(),
    }
  }
}

/// Journal display settings configurable by the server administrator.
///
/// These are global defaults; individual users can override them in their
/// personal settings.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct JournalConfig {
  /// Show ISO calendar week numbers in the journal month view.
  pub show_calendar_weeks: bool,
  /// First day of the week: "monday" or "sunday".
  pub first_day_of_week: String,
  /// Enable the native journal calendar feature (P-JCAL).
  /// Default true; set false to hide the calendar UI until the quality gate passes.
  #[serde(default = "default_journal_calendar_enabled")]
  pub calendar_enabled: bool,
}

pub(super) fn default_journal_calendar_enabled() -> bool {
  true
}

impl Default for JournalConfig {
  fn default() -> Self {
    Self {
      show_calendar_weeks: true,
      first_day_of_week: "monday".to_string(),
      calendar_enabled: default_journal_calendar_enabled(),
    }
  }
}

// ─── Template Registry ───────────────────────────────────────────────────────

pub(super) fn default_template_registry_enabled() -> bool {
  false
}

pub(super) fn default_template_registry_import_max_bundle_size_mb() -> u64 {
  50
}

pub(super) fn default_template_registry_reconcile_default_mode() -> String {
  "managed_until_local_edit".to_string()
}

pub(super) fn default_template_registry_builtin_bridge_enabled() -> bool {
  true
}

pub(super) fn default_template_registry_drift_scan_enabled() -> bool {
  true
}

pub(super) fn default_template_registry_drift_scan_interval_seconds() -> u64 {
  3600
}

pub(super) fn default_template_registry_zip_max_entries() -> u64 {
  512
}

pub(super) fn default_template_registry_zip_max_total_uncompressed_size_mb() -> u64 {
  200
}

pub(super) fn default_template_registry_zip_max_entry_uncompressed_size_mb() -> u64 {
  50
}

pub(super) fn default_template_registry_zip_max_compression_ratio() -> f64 {
  200.0
}

pub(super) fn default_template_registry_zip_max_path_length() -> u64 {
  512
}

/// ZIP archive safety limits used while importing template bundles.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct TemplateRegistryZipLimitsConfig {
  /// Maximum number of ZIP entries accepted in a single template bundle.
  #[serde(default = "default_template_registry_zip_max_entries")]
  pub max_entries: u64,
  /// Maximum combined uncompressed size of all ZIP entries, in MB.
  #[serde(default = "default_template_registry_zip_max_total_uncompressed_size_mb")]
  pub max_total_uncompressed_size_mb: u64,
  /// Maximum uncompressed size of any single ZIP entry, in MB.
  #[serde(default = "default_template_registry_zip_max_entry_uncompressed_size_mb")]
  pub max_entry_uncompressed_size_mb: u64,
  /// Maximum allowed uncompressed-to-compressed ratio per ZIP entry.
  #[serde(default = "default_template_registry_zip_max_compression_ratio")]
  pub max_compression_ratio: f64,
  /// Maximum path length accepted for a ZIP entry.
  #[serde(default = "default_template_registry_zip_max_path_length")]
  pub max_path_length: u64,
}

impl Default for TemplateRegistryZipLimitsConfig {
  fn default() -> Self {
    Self {
      max_entries: default_template_registry_zip_max_entries(),
      max_total_uncompressed_size_mb: default_template_registry_zip_max_total_uncompressed_size_mb(),
      max_entry_uncompressed_size_mb: default_template_registry_zip_max_entry_uncompressed_size_mb(),
      max_compression_ratio: default_template_registry_zip_max_compression_ratio(),
      max_path_length: default_template_registry_zip_max_path_length(),
    }
  }
}

/// Template Registry configuration.
///
/// Controls the centrally administered template feature for shared workspaces.
/// Templates are imported as bundles, versioned, assigned to workspaces via
/// policies, and materialized as normal workspace documents.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct TemplateRegistryConfig {
  /// Master switch: when false, the template registry feature is completely disabled.
  #[serde(default = "default_template_registry_enabled")]
  pub enabled: bool,
  /// Maximum size in MB for uploaded template bundles. Default: 50 MB.
  #[serde(default = "default_template_registry_import_max_bundle_size_mb")]
  pub import_max_bundle_size_mb: u64,
  /// ZIP archive safety limits applied during template bundle import.
  #[serde(default)]
  pub zip_limits: TemplateRegistryZipLimitsConfig,
  /// Default provisioning mode for new template assignments.
  /// Valid values: "seed_once", "managed_until_local_edit", "manual_update".
  #[serde(default = "default_template_registry_reconcile_default_mode")]
  pub reconcile_default_mode: String,
  /// Enable the Builtin Bridge feature (P125-TPL). When false, builtin templates
  /// are not seeded and reconcile endpoints return empty lists.
  #[serde(default = "default_template_registry_builtin_bridge_enabled")]
  pub builtin_bridge_enabled: bool,
  /// Whether automatic drift scanning is enabled.
  #[serde(default = "default_template_registry_drift_scan_enabled")]
  pub drift_scan_enabled: bool,
  /// Interval in seconds between automatic drift scans. Default: 3600 (1 hour).
  #[serde(default = "default_template_registry_drift_scan_interval_seconds")]
  pub drift_scan_interval_seconds: u64,
}

impl Default for TemplateRegistryConfig {
  fn default() -> Self {
    Self {
      enabled: default_template_registry_enabled(),
      import_max_bundle_size_mb: default_template_registry_import_max_bundle_size_mb(),
      zip_limits: TemplateRegistryZipLimitsConfig::default(),
      reconcile_default_mode: default_template_registry_reconcile_default_mode(),
      builtin_bridge_enabled: default_template_registry_builtin_bridge_enabled(),
      drift_scan_enabled: default_template_registry_drift_scan_enabled(),
      drift_scan_interval_seconds: default_template_registry_drift_scan_interval_seconds(),
    }
  }
}
