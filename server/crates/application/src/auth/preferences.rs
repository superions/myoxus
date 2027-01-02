// SPDX-License-Identifier: AGPL-3.0-or-later
//! User preferences, workbench layouts, dashboard layouts, and assistance overrides.

use std::collections::{BTreeMap, HashMap, HashSet};

use chrono::{DateTime, Utc};
use myoxus_domain::timezone::IanaZone;
use serde::{Deserialize, Serialize};
use uuid::Uuid;

use super::saved_setup::{SavedSetupConfiguration, SavedSetupPatch};
use super::types::{AuthError, AuthResult};

/// Stable Workbench families used to scope personal tool layouts.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkbenchViewFamily {
  DocumentPage,
  DocumentEdgeless,
  Journal,
  Database,
  Graph,
}

/// Stable tool identifiers accepted by the server-owned preference contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkbenchToolId {
  Outline,
  Links,
  Tags,
  Frame,
  DocumentInfo,
  LocalGraph,
  Calendar,
  Agenda,
  Activity,
  Comment,
  Chat,
  Export,
  Analytics,
  DatabaseSettings,
  TaskDetails,
  GraphDetails,
  Presence,
  FindReplace,
  Styles,
  Review,
}

impl WorkbenchViewFamily {
  fn allows(self, tool: WorkbenchToolId) -> bool {
    use WorkbenchToolId::*;
    match self {
      Self::DocumentPage => matches!(
        tool,
        Outline
          | Links
          | Tags
          | DocumentInfo
          | LocalGraph
          | Calendar
          | Agenda
          | Activity
          | Comment
          | Chat
          | Export
          | Analytics
          | Presence
          | FindReplace
          | Styles
          | Review
      ),
      Self::DocumentEdgeless => matches!(
        tool,
        Frame
          | Links
          | DocumentInfo
          | LocalGraph
          | Calendar
          | Agenda
          | Activity
          | Comment
          | Chat
          | Export
          | Analytics
          | Presence
          | FindReplace
      ),
      Self::Journal => matches!(
        tool,
        Outline
          | Links
          | Tags
          | DocumentInfo
          | LocalGraph
          | Calendar
          | Agenda
          | Activity
          | Comment
          | Chat
          | Export
          | Analytics
          | Presence
          | FindReplace
      ),
      Self::Database => matches!(tool, DatabaseSettings | TaskDetails | Presence),
      Self::Graph => tool == GraphDetails,
    }
  }
}

/// One explicit personal override for a Workspace and Workbench family.
///
/// Missing scopes are intentionally absent from the aggregate. Product
/// defaults are resolved by the Workbench consumer, not materialized here.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkbenchToolLayout {
  pub workspace_id: Uuid,
  pub view_family: WorkbenchViewFamily,
  pub ordered_tool_ids: Vec<WorkbenchToolId>,
  pub visible_tool_ids: Vec<WorkbenchToolId>,
  pub collapsed_tool_ids: Vec<WorkbenchToolId>,
}

pub(super) const MAX_WORKBENCH_TOOL_LAYOUTS: usize = 640;

impl WorkbenchToolLayout {
  fn validate(&self) -> AuthResult<()> {
    let ordered = validate_workbench_tool_list(self, "orderedToolIds", &self.ordered_tool_ids)?;
    let visible = validate_workbench_tool_list(self, "visibleToolIds", &self.visible_tool_ids)?;
    let collapsed = validate_workbench_tool_list(self, "collapsedToolIds", &self.collapsed_tool_ids)?;
    if !visible.is_subset(&ordered) {
      return Err(AuthError::InvalidInput(
        "workbenchToolLayouts visibleToolIds must be a subset of orderedToolIds".to_string(),
      ));
    }
    if !collapsed.is_subset(&visible) {
      return Err(AuthError::InvalidInput(
        "workbenchToolLayouts collapsedToolIds must be a subset of visibleToolIds".to_string(),
      ));
    }
    Ok(())
  }
}

fn validate_workbench_tool_list(
  layout: &WorkbenchToolLayout,
  field: &str,
  tools: &[WorkbenchToolId],
) -> AuthResult<HashSet<WorkbenchToolId>> {
  let unique: HashSet<_> = tools.iter().copied().collect();
  if unique.len() != tools.len() {
    return Err(AuthError::InvalidInput(format!(
      "workbenchToolLayouts {field} must not contain duplicates"
    )));
  }
  if tools.iter().any(|tool| !layout.view_family.allows(*tool)) {
    return Err(AuthError::InvalidInput(format!(
      "workbenchToolLayouts {field} contains a tool that is not allowed for its viewFamily"
    )));
  }
  Ok(unique)
}

/// Stable dashboard sections accepted by the server-owned preference contract.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceDashboardDashletId {
  Today,
  Tasks,
  Favorites,
  NewDocuments,
  Reminders,
  RecentlyEdited,
  Activity,
}

/// Server-persisted sort order for the Workspace Home Favorites dashlet.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceDashboardFavoritesSort {
  TitleAsc,
  TitleDesc,
  Newest,
  Oldest,
}

/// Semantic dashboard widths. Responsive projection remains client-owned.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum WorkspaceDashboardDashletSize {
  Compact,
  Standard,
  Wide,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceDashboardDashletSizeOverride {
  pub dashlet_id: WorkspaceDashboardDashletId,
  pub size: WorkspaceDashboardDashletSize,
}

/// One bounded per-user layout override for a Workspace dashboard.
///
/// Missing dashlets are appended by the product resolver and are never treated
/// as hidden. Defaults therefore remain product code rather than persisted
/// snapshots that could become stale after an upgrade.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct WorkspaceDashboardLayout {
  pub workspace_id: Uuid,
  pub ordered_dashlet_ids: Vec<WorkspaceDashboardDashletId>,
  pub dashlet_sizes: Vec<WorkspaceDashboardDashletSizeOverride>,
  #[serde(default, skip_serializing_if = "Option::is_none")]
  pub favorites_sort: Option<WorkspaceDashboardFavoritesSort>,
}

pub(super) const MAX_WORKSPACE_DASHBOARD_LAYOUTS: usize = 128;

impl WorkspaceDashboardLayout {
  fn validate(&self) -> AuthResult<()> {
    let ordered: HashSet<_> = self.ordered_dashlet_ids.iter().copied().collect();
    if ordered.len() != self.ordered_dashlet_ids.len() {
      return Err(AuthError::InvalidInput(
        "workspaceDashboardLayouts orderedDashletIds must not contain duplicates".to_string(),
      ));
    }

    let mut sized = HashSet::with_capacity(self.dashlet_sizes.len());
    for override_value in &self.dashlet_sizes {
      if !sized.insert(override_value.dashlet_id) {
        return Err(AuthError::InvalidInput(
          "workspaceDashboardLayouts dashletSizes must contain one entry per dashletId".to_string(),
        ));
      }
      if !ordered.contains(&override_value.dashlet_id) {
        return Err(AuthError::InvalidInput(
          "workspaceDashboardLayouts dashletSizes must be a subset of orderedDashletIds".to_string(),
        ));
      }
      if matches!(
        override_value.dashlet_id,
        WorkspaceDashboardDashletId::Today
          | WorkspaceDashboardDashletId::Tasks
          | WorkspaceDashboardDashletId::Reminders
          | WorkspaceDashboardDashletId::Activity
      ) && override_value.size == WorkspaceDashboardDashletSize::Compact
      {
        return Err(AuthError::InvalidInput(
          "workspaceDashboardLayouts today, tasks, reminders, and activity do not support Compact".to_string(),
        ));
      }
    }
    Ok(())
  }
}

/// Personal presentation policy; selecting Automatic never starts an operation.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum AssistanceMode {
  #[default]
  Manual,
  Guided,
  Automatic,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AssistanceSource {
  UserDefault,
  Workspace,
  Project,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "camelCase")]
pub struct ProjectAssistanceOverride {
  /// Prevent an override from following a Project into another Workspace.
  pub workspace_id: Uuid,
  pub mode: AssistanceMode,
}

#[derive(Debug, Clone)]
pub struct WorkspaceAssistancePatch {
  pub workspace_id: Uuid,
  /// None removes this key and resumes inheritance.
  pub mode: Option<AssistanceMode>,
}

#[derive(Debug, Clone)]
pub struct ProjectAssistancePatch {
  pub workspace_id: Uuid,
  pub project_id: Uuid,
  pub mode: Option<AssistanceMode>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EffectiveAssistance {
  pub mode: AssistanceMode,
  pub source: AssistanceSource,
  pub user_default_explicit: bool,
  /// Initial interactive choice only; it is not persisted or execution eligibility.
  pub interactive_mode: AssistanceMode,
}

/// Current native facts loaded by the preference store under authority locks.
#[derive(Debug, Clone)]
pub struct AssistanceProjectFacts {
  pub id: Uuid,
  pub workspace_id: Uuid,
  pub profile_kind: myoxus_domain::database::DatabaseProfileKind,
  pub system_role: Option<myoxus_domain::database::DatabaseSystemRole>,
}

impl AssistanceProjectFacts {
  pub fn validate(&self, workspace_id: Uuid, project_id: Uuid, for_override: bool) -> AuthResult<()> {
    use myoxus_domain::database::DatabaseProfileKind;
    if self.id != project_id || self.workspace_id != workspace_id {
      return Err(AuthError::ActionForbidden);
    }
    if self.profile_kind != DatabaseProfileKind::Project || (for_override && self.system_role.is_some()) {
      return Err(AuthError::InvalidInput(
        "assistance override requires an ordinary Project".into(),
      ));
    }
    Ok(())
  }
}

const MAX_ASSISTANCE_SCOPES: usize = 128;
const MAX_HOTKEY_OVERRIDES: usize = 256;

/// Persisted per-user overrides. Missing values intentionally inherit the
/// current server/product default and are never materialised into SQL.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields, rename_all = "camelCase")]
pub struct UserPreferences {
  #[serde(skip_serializing_if = "BTreeMap::is_empty")]
  pub saved_setups: BTreeMap<Uuid, SavedSetupConfiguration>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub locale: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub default_document_language: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub timezone: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub date_format: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub time_format: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub receive_invitation_email: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub receive_mention_email: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub receive_comment_email: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub notify_created_documents: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub journal_first_day_of_week: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub journal_show_calendar_weeks: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub color_mode: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub show_linked_documents: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub image_antialiasing: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub noisy_background: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub editor_font_family: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub editor_custom_font_family: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub editor_font_size: Option<u8>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub new_document_mode: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub full_width_layout: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub open_document_mode: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub edgeless_default_theme: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub text_doc_show_ruler: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub text_doc_show_page_guides: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub telemetry_enabled: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ai_model_id: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ai_reasoning_enabled: Option<bool>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub ai_reasoning_effort: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub document_metadata_header_visibility: Option<HashMap<Uuid, HashMap<String, bool>>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub workbench_tool_layouts: Option<Vec<WorkbenchToolLayout>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub workspace_dashboard_layouts: Option<Vec<WorkspaceDashboardLayout>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub template_catalog_views: Option<HashMap<Uuid, String>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub keymap_preset: Option<String>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub hotkey_overrides: Option<BTreeMap<String, Option<String>>>,
  #[serde(skip_serializing_if = "Option::is_none")]
  pub assistance_mode: Option<AssistanceMode>,
  #[serde(skip_serializing_if = "BTreeMap::is_empty")]
  pub workspace_assistance_overrides: BTreeMap<Uuid, AssistanceMode>,
  #[serde(skip_serializing_if = "BTreeMap::is_empty")]
  pub project_assistance_overrides: BTreeMap<Uuid, ProjectAssistanceOverride>,
}

impl UserPreferences {
  /// Validate the complete persisted aggregate at the application boundary.
  pub fn validate(&self) -> AuthResult<()> {
    if self.saved_setups.len() > 32 {
      return Err(AuthError::InvalidInput("too many saved setups".into()));
    }
    for (id, configuration) in &self.saved_setups {
      if *id != configuration.id {
        return Err(AuthError::InvalidInput("saved setup identity mismatch".into()));
      }
      configuration.validate()?;
    }
    if self.workspace_assistance_overrides.len() > MAX_ASSISTANCE_SCOPES
      || self.project_assistance_overrides.len() > MAX_ASSISTANCE_SCOPES
      || self.workspace_assistance_overrides.keys().any(Uuid::is_nil)
      || self
        .project_assistance_overrides
        .iter()
        .any(|(id, value)| id.is_nil() || value.workspace_id.is_nil())
    {
      return Err(AuthError::InvalidInput("invalid assistance override scopes".into()));
    }
    validate_optional_text("locale", self.locale.as_deref(), 64)?;
    validate_optional_text("defaultDocumentLanguage", self.default_document_language.as_deref(), 64)?;
    validate_optional_text("timezone", self.timezone.as_deref(), 128)?;
    if let Some(timezone) = self.timezone.as_deref()
      && timezone.parse::<IanaZone>().is_err()
    {
      return Err(AuthError::InvalidInput(
        "timezone must be a valid IANA timezone".to_string(),
      ));
    }
    validate_optional_choice(
      "dateFormat",
      self.date_format.as_deref(),
      &["day-month-year", "month-day-year", "year-month-day"],
    )?;
    validate_optional_choice("timeFormat", self.time_format.as_deref(), &["12-hour", "24-hour"])?;
    validate_optional_choice(
      "journalFirstDayOfWeek",
      self.journal_first_day_of_week.as_deref(),
      &["monday", "sunday"],
    )?;
    validate_optional_choice("colorMode", self.color_mode.as_deref(), &["light", "dark", "system"])?;
    validate_optional_choice(
      "editorFontFamily",
      self.editor_font_family.as_deref(),
      &["Sans", "Serif", "Mono", "Custom"],
    )?;
    validate_optional_text("editorCustomFontFamily", self.editor_custom_font_family.as_deref(), 256)?;
    validate_optional_text("aiModelId", self.ai_model_id.as_deref(), 255)?;
    if let Some(level) = self.ai_reasoning_effort.as_deref()
      && !myoxus_contracts::copilot::is_valid_reasoning_level(level)
    {
      return Err(AuthError::InvalidInput(
        "aiReasoningEffort contains an unsupported value".to_string(),
      ));
    }
    if let Some(size) = self.editor_font_size
      && !(12..=24).contains(&size)
    {
      return Err(AuthError::InvalidInput(
        "editorFontSize must be between 12 and 24".to_string(),
      ));
    }
    validate_optional_choice(
      "newDocumentMode",
      self.new_document_mode.as_deref(),
      &["edgeless", "page", "ask"],
    )?;
    validate_optional_choice(
      "openDocumentMode",
      self.open_document_mode.as_deref(),
      &[
        "open-in-active-view",
        "open-in-new-view",
        "open-in-new-tab",
        "open-in-center-peek",
      ],
    )?;
    validate_optional_choice(
      "edgelessDefaultTheme",
      self.edgeless_default_theme.as_deref(),
      &["specified", "dark", "light", "auto"],
    )?;
    validate_optional_choice("keymapPreset", self.keymap_preset.as_deref(), &["default", "obsidian"])?;
    if let Some(overrides) = &self.hotkey_overrides {
      if overrides.len() > MAX_HOTKEY_OVERRIDES {
        return Err(AuthError::InvalidInput(format!(
          "hotkeyOverrides must contain at most {MAX_HOTKEY_OVERRIDES} entries"
        )));
      }
      for (command_id, binding) in overrides {
        if command_id.trim().is_empty() || command_id.len() > 128 || command_id.chars().any(char::is_control) {
          return Err(AuthError::InvalidInput(
            "hotkeyOverrides contains an invalid commandId".to_string(),
          ));
        }
        if let Some(binding_value) = binding
          && (binding_value.trim().is_empty()
            || binding_value.len() > 64
            || binding_value.chars().any(char::is_control))
        {
          return Err(AuthError::InvalidInput(
            "hotkeyOverrides contains an invalid key binding".to_string(),
          ));
        }
      }
    }
    if let Some(workspaces) = &self.document_metadata_header_visibility {
      if workspaces.len() > 128 {
        return Err(AuthError::InvalidInput(
          "documentMetadataHeaderVisibility has too many workspaces".to_string(),
        ));
      }
      for fields in workspaces.values() {
        if fields.len() > 64 {
          return Err(AuthError::InvalidInput(
            "documentMetadataHeaderVisibility has too many fields".to_string(),
          ));
        }
        for field in fields.keys() {
          if field.trim().is_empty() || field.len() > 128 {
            return Err(AuthError::InvalidInput(
              "documentMetadataHeaderVisibility contains an invalid field".to_string(),
            ));
          }
        }
      }
    }
    if let Some(layouts) = &self.workbench_tool_layouts {
      if layouts.len() > MAX_WORKBENCH_TOOL_LAYOUTS {
        return Err(AuthError::InvalidInput(format!(
          "workbenchToolLayouts must contain at most {MAX_WORKBENCH_TOOL_LAYOUTS} scopes"
        )));
      }
      let mut scopes = HashSet::with_capacity(layouts.len());
      for layout in layouts {
        if !scopes.insert((layout.workspace_id, layout.view_family)) {
          return Err(AuthError::InvalidInput(
            "workbenchToolLayouts must contain one entry per workspaceId and viewFamily".to_string(),
          ));
        }
        layout.validate()?;
      }
    }
    // A user's display choice is scoped to a workspace, never shared workspace state.
    if let Some(views) = &self.template_catalog_views
      && (views.len() > 128
        || views
          .iter()
          .any(|(id, view)| id.is_nil() || !matches!(view.as_str(), "list" | "gallery")))
    {
      return Err(AuthError::InvalidInput(
        "templateCatalogViews requires at most 128 valid workspace IDs and list/gallery values".into(),
      ));
    }
    if let Some(layouts) = &self.workspace_dashboard_layouts {
      if layouts.len() > MAX_WORKSPACE_DASHBOARD_LAYOUTS {
        return Err(AuthError::InvalidInput(format!(
          "workspaceDashboardLayouts must contain at most {MAX_WORKSPACE_DASHBOARD_LAYOUTS} workspaces"
        )));
      }
      let mut workspaces = HashSet::with_capacity(layouts.len());
      for layout in layouts {
        if !workspaces.insert(layout.workspace_id) {
          return Err(AuthError::InvalidInput(
            "workspaceDashboardLayouts must contain one entry per workspaceId".to_string(),
          ));
        }
        layout.validate()?;
      }
    }
    Ok(())
  }

  /// Apply a tri-state patch: outer `None` means unchanged, inner `None`
  /// removes the persisted override.
  pub fn apply_patch(&mut self, patch: UserPreferencesPatch) -> AuthResult<()> {
    patch.validate_assistance_scopes()?;
    let mut candidate = self.clone();
    macro_rules! apply {
      ($field:ident) => {
        if let Some(value) = patch.$field {
          candidate.$field = value;
        }
      };
    }
    apply!(locale);
    apply!(default_document_language);
    apply!(timezone);
    apply!(date_format);
    apply!(time_format);
    apply!(receive_invitation_email);
    apply!(receive_mention_email);
    apply!(receive_comment_email);
    apply!(notify_created_documents);
    apply!(journal_first_day_of_week);
    apply!(journal_show_calendar_weeks);
    apply!(color_mode);
    apply!(show_linked_documents);
    apply!(image_antialiasing);
    apply!(noisy_background);
    apply!(editor_font_family);
    apply!(editor_custom_font_family);
    apply!(editor_font_size);
    apply!(new_document_mode);
    apply!(full_width_layout);
    apply!(open_document_mode);
    apply!(edgeless_default_theme);
    apply!(text_doc_show_ruler);
    apply!(text_doc_show_page_guides);
    apply!(telemetry_enabled);
    apply!(ai_model_id);
    apply!(ai_reasoning_enabled);
    apply!(ai_reasoning_effort);
    apply!(document_metadata_header_visibility);
    apply!(workbench_tool_layouts);
    apply!(workspace_dashboard_layouts);
    apply!(template_catalog_views);
    apply!(keymap_preset);
    apply!(hotkey_overrides);
    apply!(assistance_mode);
    for scoped in patch.workspace_assistance_overrides {
      if let Some(mode) = scoped.mode {
        candidate
          .workspace_assistance_overrides
          .insert(scoped.workspace_id, mode);
      } else {
        candidate.workspace_assistance_overrides.remove(&scoped.workspace_id);
      }
    }
    for scoped in patch.project_assistance_overrides {
      if let Some(mode) = scoped.mode {
        candidate.project_assistance_overrides.insert(
          scoped.project_id,
          ProjectAssistanceOverride {
            workspace_id: scoped.workspace_id,
            mode,
          },
        );
      } else {
        candidate.project_assistance_overrides.remove(&scoped.project_id);
      }
    }
    let mut saved_ids = HashSet::new();
    if patch.saved_setups.len() > 32 {
      return Err(AuthError::InvalidInput("too many saved setup changes".into()));
    }
    for saved in patch.saved_setups {
      if saved.id.is_nil() || !saved_ids.insert(saved.id) {
        return Err(AuthError::InvalidInput("invalid saved setup patch".into()));
      }
      match saved.value {
        Some(configuration) if configuration.id == saved.id => {
          candidate.saved_setups.insert(saved.id, configuration);
        }
        Some(_) => return Err(AuthError::InvalidInput("saved setup identity mismatch".into())),
        None => {
          candidate.saved_setups.remove(&saved.id);
        }
      }
    }
    candidate.validate()?;
    *self = candidate;
    Ok(())
  }
}

fn validate_optional_text(field: &str, value: Option<&str>, max_len: usize) -> AuthResult<()> {
  if let Some(value) = value
    && (value.trim().is_empty() || value.len() > max_len)
  {
    return Err(AuthError::InvalidInput(format!(
      "{field} must contain between 1 and {max_len} characters"
    )));
  }
  Ok(())
}

fn validate_optional_choice(field: &str, value: Option<&str>, allowed: &[&str]) -> AuthResult<()> {
  if let Some(value) = value
    && !allowed.contains(&value)
  {
    return Err(AuthError::InvalidInput(format!(
      "{field} contains an unsupported value"
    )));
  }
  Ok(())
}

/// A persisted preference aggregate and its server acknowledgement timestamp.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct UserPreferencesRecord {
  pub values: UserPreferences,
  pub updated_at: Option<DateTime<Utc>>,
}

/// Server/product defaults needed to resolve stored overrides.
#[derive(Debug, Clone)]
pub struct UserPreferenceDefaults {
  pub locale: String,
  pub timezone: String,
  pub journal_first_day_of_week: String,
  pub journal_show_calendar_weeks: bool,
}

impl Default for UserPreferenceDefaults {
  fn default() -> Self {
    Self {
      locale: "en".to_string(),
      timezone: "UTC".to_string(),
      journal_first_day_of_week: "monday".to_string(),
      journal_show_calendar_weeks: true,
    }
  }
}

/// Fully resolved values consumed by UI and server-owned business adapters.
#[derive(Debug, Clone, PartialEq)]
pub struct EffectiveUserPreferences {
  pub assistance_mode: AssistanceMode,
  pub locale: String,
  pub default_document_language: String,
  pub timezone: String,
  pub date_format: String,
  pub time_format: String,
  pub receive_invitation_email: bool,
  pub receive_mention_email: bool,
  pub receive_comment_email: bool,
  pub notify_created_documents: bool,
  pub journal_first_day_of_week: String,
  pub journal_show_calendar_weeks: bool,
  pub color_mode: String,
  pub show_linked_documents: bool,
  pub image_antialiasing: bool,
  pub noisy_background: bool,
  pub editor_font_family: String,
  pub editor_custom_font_family: String,
  pub editor_font_size: u8,
  pub new_document_mode: String,
  pub full_width_layout: bool,
  pub open_document_mode: String,
  pub edgeless_default_theme: String,
  pub text_doc_show_ruler: bool,
  pub text_doc_show_page_guides: bool,
  pub telemetry_enabled: bool,
  pub ai_model_id: Option<String>,
  pub ai_reasoning_enabled: bool,
  pub ai_reasoning_effort: Option<String>,
  pub document_metadata_header_visibility: HashMap<Uuid, HashMap<String, bool>>,
  pub workbench_tool_layouts: Option<Vec<WorkbenchToolLayout>>,
  pub workspace_dashboard_layouts: Option<Vec<WorkspaceDashboardLayout>>,
  pub template_catalog_views: Option<HashMap<Uuid, String>>,
  pub keymap_preset: String,
  pub hotkey_overrides: BTreeMap<String, Option<String>>,
}

impl UserPreferences {
  /// Resolve only admitted current scope facts. System Tasks never consume a Project override.
  pub fn resolve_assistance(
    &self,
    workspace_id: Option<Uuid>,
    project: Option<&AssistanceProjectFacts>,
  ) -> EffectiveAssistance {
    let workspace_mode = workspace_id.and_then(|id| self.workspace_assistance_overrides.get(&id).copied());
    let project_mode = project
      .filter(|facts| facts.system_role.is_none())
      .and_then(|facts| {
        self
          .project_assistance_overrides
          .get(&facts.id)
          .filter(|value| Some(value.workspace_id) == workspace_id && value.workspace_id == facts.workspace_id)
      })
      .map(|value| value.mode);
    let (mode, source) = if let Some(mode) = project_mode {
      (mode, AssistanceSource::Project)
    } else if let Some(mode) = workspace_mode {
      (mode, AssistanceSource::Workspace)
    } else {
      (self.assistance_mode.unwrap_or_default(), AssistanceSource::UserDefault)
    };
    EffectiveAssistance {
      mode,
      source,
      user_default_explicit: self.assistance_mode.is_some(),
      interactive_mode: if source == AssistanceSource::UserDefault && self.assistance_mode.is_none() {
        AssistanceMode::Guided
      } else {
        mode
      },
    }
  }

  pub fn resolve(&self, defaults: &UserPreferenceDefaults) -> EffectiveUserPreferences {
    let locale = self.locale.clone().unwrap_or_else(|| defaults.locale.clone());
    EffectiveUserPreferences {
      assistance_mode: self.assistance_mode.unwrap_or_default(),
      default_document_language: self.default_document_language.clone().unwrap_or_else(|| locale.clone()),
      locale,
      timezone: self.timezone.clone().unwrap_or_else(|| defaults.timezone.clone()),
      date_format: self.date_format.clone().unwrap_or_else(|| "locale".to_string()),
      time_format: self.time_format.clone().unwrap_or_else(|| "locale".to_string()),
      receive_invitation_email: self.receive_invitation_email.unwrap_or(true),
      receive_mention_email: self.receive_mention_email.unwrap_or(true),
      receive_comment_email: self.receive_comment_email.unwrap_or(true),
      notify_created_documents: self.notify_created_documents.unwrap_or(true),
      journal_first_day_of_week: self
        .journal_first_day_of_week
        .clone()
        .unwrap_or_else(|| defaults.journal_first_day_of_week.clone()),
      journal_show_calendar_weeks: self
        .journal_show_calendar_weeks
        .unwrap_or(defaults.journal_show_calendar_weeks),
      color_mode: self.color_mode.clone().unwrap_or_else(|| "system".to_string()),
      show_linked_documents: self.show_linked_documents.unwrap_or(true),
      image_antialiasing: self.image_antialiasing.unwrap_or(true),
      noisy_background: self.noisy_background.unwrap_or(true),
      editor_font_family: self.editor_font_family.clone().unwrap_or_else(|| "Sans".to_string()),
      editor_custom_font_family: self.editor_custom_font_family.clone().unwrap_or_default(),
      editor_font_size: self.editor_font_size.unwrap_or(16),
      new_document_mode: self.new_document_mode.clone().unwrap_or_else(|| "page".to_string()),
      full_width_layout: self.full_width_layout.unwrap_or(false),
      open_document_mode: self
        .open_document_mode
        .clone()
        .unwrap_or_else(|| "open-in-active-view".to_string()),
      edgeless_default_theme: self
        .edgeless_default_theme
        .clone()
        .unwrap_or_else(|| "specified".to_string()),
      text_doc_show_ruler: self.text_doc_show_ruler.unwrap_or(true),
      text_doc_show_page_guides: self.text_doc_show_page_guides.unwrap_or(true),
      telemetry_enabled: self.telemetry_enabled.unwrap_or(true),
      ai_model_id: self.ai_model_id.clone(),
      ai_reasoning_enabled: self.ai_reasoning_enabled.unwrap_or(false),
      ai_reasoning_effort: self.ai_reasoning_effort.clone(),
      document_metadata_header_visibility: self.document_metadata_header_visibility.clone().unwrap_or_default(),
      workbench_tool_layouts: self.workbench_tool_layouts.clone(),
      workspace_dashboard_layouts: self.workspace_dashboard_layouts.clone(),
      template_catalog_views: self.template_catalog_views.clone(),
      keymap_preset: self.keymap_preset.clone().unwrap_or_else(|| "default".to_string()),
      hotkey_overrides: self.hotkey_overrides.clone().unwrap_or_default(),
    }
  }
}

/// Application patch type. Each field has an explicit omitted/set/reset state.
#[derive(Debug, Clone, Default)]
pub struct UserPreferencesPatch {
  pub saved_setups: Vec<SavedSetupPatch>,
  pub locale: Option<Option<String>>,
  pub default_document_language: Option<Option<String>>,
  pub timezone: Option<Option<String>>,
  pub date_format: Option<Option<String>>,
  pub time_format: Option<Option<String>>,
  pub receive_invitation_email: Option<Option<bool>>,
  pub receive_mention_email: Option<Option<bool>>,
  pub receive_comment_email: Option<Option<bool>>,
  pub notify_created_documents: Option<Option<bool>>,
  pub journal_first_day_of_week: Option<Option<String>>,
  pub journal_show_calendar_weeks: Option<Option<bool>>,
  pub color_mode: Option<Option<String>>,
  pub show_linked_documents: Option<Option<bool>>,
  pub image_antialiasing: Option<Option<bool>>,
  pub noisy_background: Option<Option<bool>>,
  pub editor_font_family: Option<Option<String>>,
  pub editor_custom_font_family: Option<Option<String>>,
  pub editor_font_size: Option<Option<u8>>,
  pub new_document_mode: Option<Option<String>>,
  pub full_width_layout: Option<Option<bool>>,
  pub open_document_mode: Option<Option<String>>,
  pub edgeless_default_theme: Option<Option<String>>,
  pub text_doc_show_ruler: Option<Option<bool>>,
  pub text_doc_show_page_guides: Option<Option<bool>>,
  pub telemetry_enabled: Option<Option<bool>>,
  pub ai_model_id: Option<Option<String>>,
  pub ai_reasoning_enabled: Option<Option<bool>>,
  pub ai_reasoning_effort: Option<Option<String>>,
  pub document_metadata_header_visibility: Option<Option<HashMap<Uuid, HashMap<String, bool>>>>,
  pub workbench_tool_layouts: Option<Option<Vec<WorkbenchToolLayout>>>,
  pub workspace_dashboard_layouts: Option<Option<Vec<WorkspaceDashboardLayout>>>,
  pub template_catalog_views: Option<Option<HashMap<Uuid, String>>>,
  pub keymap_preset: Option<Option<String>>,
  pub hotkey_overrides: Option<Option<BTreeMap<String, Option<String>>>>,
  pub assistance_mode: Option<Option<AssistanceMode>>,
  pub workspace_assistance_overrides: Vec<WorkspaceAssistancePatch>,
  pub project_assistance_overrides: Vec<ProjectAssistancePatch>,
}

impl UserPreferencesPatch {
  pub fn validate_assistance_scopes(&self) -> AuthResult<()> {
    let mut workspaces = HashSet::new();
    let mut projects = HashSet::new();
    if self.workspace_assistance_overrides.len() > MAX_ASSISTANCE_SCOPES
      || self.project_assistance_overrides.len() > MAX_ASSISTANCE_SCOPES
      || self
        .workspace_assistance_overrides
        .iter()
        .any(|entry| entry.workspace_id.is_nil() || !workspaces.insert(entry.workspace_id))
      || self
        .project_assistance_overrides
        .iter()
        .any(|entry| entry.workspace_id.is_nil() || entry.project_id.is_nil() || !projects.insert(entry.project_id))
    {
      return Err(AuthError::InvalidInput(
        "invalid or duplicate assistance patch scopes".into(),
      ));
    }
    Ok(())
  }
}
