// SPDX-License-Identifier: AGPL-3.0-or-later
//! Shared meeting protocol creation and synchronous direct meeting scheduling (MSA10-05).
//!
//! Design invariants:
//! - One authoritative [`MeetingProtocolService::create_for_event`] serves all three
//!   callers: synchronous `scheduleMeeting`, 1-click `createEventProtocol`, and
//!   Glirulus 2.1.0 recurring advance `calendar_protocol` admission.
//! - [`MeetingSchedulingService::schedule_meeting`] executes synchronously with zero
//!   Glirulus polling overhead: it reserves `event_id` deterministically from
//!   `(workspace_id, actor_id, idempotency_key)`, creates the initial protocol
//!   (embedding a live `myoxus:event` block pointing to `event_id`), and commits
//!   event + participants/organizer + reminders + `'minutes_for'` link + optional
//!   recurring advance protocol schedule + occurrence-1 consumption + iTIP outbox
//!   in one PostgreSQL transaction, compensating the freshly created protocol if
//!   event persistence fails.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::sync::Arc;

use chrono::{DateTime, Datelike, Timelike, Utc, Weekday};
use myoxus_domain::timezone::IanaZone;
use sha2::{Digest, Sha256};
use tracing::{info, instrument, warn};
use uuid::Uuid;

use myoxus_domain::entities::{
  CalendarEvent, CalendarEventOrigin, CalendarProtocolSchedule, CalendarProtocolScheduleConfig,
  CalendarProtocolTemplateSource, CalendarSourceLinkRelation, MembershipStatus,
};
use myoxus_domain::ids::{CalendarEventId, CalendarEventTagId, DocId, UserId, WorkspaceId};
use myoxus_domain::permission::WorkspaceAction;
use myoxus_domain::repositories::{
  CalendarRepository, NativeParticipantInput, RepositoryError, WorkspaceAutomationRepository,
};
use myoxus_domain::scheduling::RecurrenceRule;
use myoxus_domain::workspace_automation::{AcceptedAutomationRun, AcceptedCalendarProtocol, AutomationEffectFence};

use crate::auth::{AuthError, AuthResult, AuthStore, UserPreferenceDefaults};
use crate::calendar::{NativeCreateInput, NativeEventService, ReminderInput};
use crate::document_template::{
  DocumentTemplateError, DocumentTemplateService, DocumentTemplateVariable, format_protocol_title,
};
use crate::notification::NotificationService;
use crate::organizer::{CreateOrganizerFolder, OrganizerService};
use crate::permission::{AccessController, PermissionService, WorkspaceResource};
use crate::template_registry::TemplateRegistryService;
use crate::workspace::WorkspaceService;
use crate::workspace_automation::{
  ERR_AUTOMATION_ACTION_INVALID, ERR_AUTOMATION_FORBIDDEN, ERR_AUTOMATION_NOT_FOUND, ERR_AUTOMATION_RUN_FAILED,
  WorkspaceAutomationServiceError,
};

/// Maximum advance lead time supported for recurring protocol generation (60 days).
pub const MAX_PROTOCOL_LEAD_MINUTES: i32 = 86_400;
/// Maximum UTF-8 bytes allowed for an idempotency key on `scheduleMeeting`.
pub const MAX_IDEMPOTENCY_KEY_BYTES: usize = 128;
/// Maximum UTF-8 bytes allowed for a protocol title override or pattern.
pub const MAX_PROTOCOL_TITLE_BYTES: usize = 512;
/// Maximum UTF-8 bytes allowed for a newly requested folder name.
pub const MAX_FOLDER_NAME_BYTES: usize = 255;
/// Maximum UTF-8 bytes allowed for an Organizer folder ID (migration 1152 CHECK).
pub const MAX_FOLDER_ID_BYTES: usize = 512;
/// Bounded maximum workspace members expanded when `all_members = true`.
const MAX_PROTOCOL_ALL_MEMBERS: usize = 500;
const PROTOCOL_MEMBER_PAGE_SIZE: i64 = 100;

/// Internal payload key storing `scheduleMeeting` idempotency metadata.
/// Never projected to iCalendar exports.
pub const SCHEDULE_META_PAYLOAD_KEY: &str = "_myoxusScheduleMeta";

/// One participant snapshot used when rendering `meeting.participants` and
/// `meeting.organizer.*` template variables.
#[derive(Debug, Clone)]
pub struct MeetingParticipantSnapshot {
  pub user_id: Option<UserId>,
  pub name: String,
  pub email: String,
  pub is_organizer: bool,
}

/// Authoritative facts of an event or recurring occurrence passed to
/// [`MeetingProtocolService::create_for_event`].
#[derive(Debug, Clone)]
pub struct MeetingProtocolEventFacts {
  pub event_id: CalendarEventId,
  pub occurrence_start: Option<DateTime<Utc>>,
  pub title: String,
  pub starts_at: DateTime<Utc>,
  pub ends_at: DateTime<Utc>,
  pub all_day: bool,
  pub location: Option<String>,
  pub description_delta: Option<serde_json::Value>,
  pub timezone: String,
  pub organizer_name: String,
  pub organizer_email: String,
  pub participants: Vec<MeetingParticipantSnapshot>,
}

/// Input command for [`MeetingProtocolService::create_for_event`].
#[derive(Debug, Clone)]
pub struct CreateProtocolForEventCommand {
  pub actor_id: UserId,
  pub workspace_id: WorkspaceId,
  pub event: MeetingProtocolEventFacts,
  pub template_source: CalendarProtocolTemplateSource,
  pub locale: Option<String>,
  pub title_override: Option<String>,
  pub title_pattern: Option<String>,
  pub folder_id: Option<String>,
  pub new_folder_name: Option<String>,
  pub extra_inputs: BTreeMap<String, String>,
  pub reject_mandatory_inputs: bool,
  pub allow_deprecated_revision: bool,
  pub reserved_doc_id: Option<DocId>,
  /// Optional master event ID to attach the `'minutes_for'` link to when
  /// `link_immediately` is true (defaults to `event.event_id`; set to the
  /// recurring master ID for detached `This` override children while
  /// `event.event_id` embeds the child ID in `myoxus:event`).
  pub link_event_id: Option<CalendarEventId>,
  /// When true, persists `calendar_event_source_links(relation='minutes_for')`
  /// immediately after creating the document. Set false when the caller writes
  /// the link inside its own event-creation transaction (e.g. `scheduleMeeting`)
  /// or atomic Glirulus effect acknowledgement.
  pub link_immediately: bool,
}

/// Output of [`MeetingProtocolService::create_for_event`].
#[derive(Debug, Clone)]
pub struct CreatedEventProtocol {
  pub doc_id: DocId,
  pub external_id: String,
  pub entry_id: String,
  pub folder_id: Option<String>,
}

/// Shared application owner for creating meeting protocols across direct
/// scheduling, 1-click event actions, and Glirulus recurring advance admission.
#[derive(Clone)]
pub struct MeetingProtocolService {
  calendar_repo: Arc<dyn CalendarRepository>,
  document_templates: Arc<DocumentTemplateService>,
  template_registry: Option<Arc<TemplateRegistryService>>,
  organizer: Option<Arc<OrganizerService<crate::doc::DocService>>>,
  workspace_service: Option<WorkspaceService>,
  auth_store: Arc<dyn AuthStore>,
  permission: Arc<PermissionService>,
  notification_service: Option<Arc<NotificationService>>,
  default_locale: String,
}

impl MeetingProtocolService {
  #[allow(clippy::too_many_arguments)]
  pub fn new(
    calendar_repo: Arc<dyn CalendarRepository>,
    document_templates: Arc<DocumentTemplateService>,
    auth_store: Arc<dyn AuthStore>,
    permission: Arc<PermissionService>,
  ) -> Self {
    Self {
      calendar_repo,
      document_templates,
      template_registry: None,
      organizer: None,
      workspace_service: None,
      auth_store,
      permission,
      notification_service: None,
      default_locale: "en".to_string(),
    }
  }

  pub fn with_template_registry(mut self, registry: Arc<TemplateRegistryService>) -> Self {
    self.template_registry = Some(registry);
    self
  }

  pub fn with_organizer(mut self, organizer: Arc<OrganizerService<crate::doc::DocService>>) -> Self {
    self.organizer = Some(organizer);
    self
  }

  pub fn with_workspace_service(mut self, workspace: WorkspaceService) -> Self {
    self.workspace_service = Some(workspace);
    self
  }

  pub fn with_notification_service(mut self, notifications: Arc<NotificationService>) -> Self {
    self.notification_service = Some(notifications);
    self
  }

  pub fn with_default_locale(mut self, locale: String) -> Self {
    if !locale.trim().is_empty() {
      self.default_locale = locale;
    }
    self
  }

  pub(crate) fn document_templates(&self) -> &Arc<DocumentTemplateService> {
    &self.document_templates
  }

  /// Validate destination folder selection (`folder_id` vs `new_folder_name`)
  /// without mutating Organizer state. Returns `(existing_folder_id, new_folder_name)`.
  pub async fn validate_folder_selection(
    &self,
    workspace_id: WorkspaceId,
    folder_id: Option<String>,
    new_folder_name: Option<String>,
  ) -> AuthResult<(Option<String>, Option<String>)> {
    let folder_id = folder_id
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);
    let new_folder_name = new_folder_name
      .as_deref()
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string);
    if folder_id.is_some() && new_folder_name.is_some() {
      return Err(AuthError::InvalidInput(
        "specify either folderId or newFolderName, not both".to_string(),
      ));
    }
    if let Some(ref fid) = folder_id {
      if fid.len() > MAX_FOLDER_ID_BYTES {
        return Err(AuthError::InvalidInput("folderId exceeds maximum length".to_string()));
      }
      if let Some(organizer) = &self.organizer {
        let snapshot = organizer
          .snapshot(workspace_id)
          .await
          .map_err(|error| AuthError::Storage(format!("failed to read organizer folders: {error}")))?;
        if crate::organizer::resolve_organizer_folder_id(&snapshot, fid).is_none() {
          return Err(AuthError::NotFound("protocol folder not found".to_string()));
        }
      }
    }
    if let Some(ref name) = new_folder_name
      && name.len() > MAX_FOLDER_NAME_BYTES
    {
      return Err(AuthError::InvalidInput(
        "folder name exceeds maximum length".to_string(),
      ));
    }
    Ok((folder_id, new_folder_name))
  }

  /// Resolve or create the destination folder ID for a protocol or schedule.
  /// Callers should run [`Self::validate_folder_selection`] and all other input
  /// validations first so failed calls never leave orphaned Organizer folders.
  pub async fn resolve_or_create_folder(
    &self,
    workspace_id: WorkspaceId,
    folder_id: Option<String>,
    new_folder_name: Option<String>,
    deterministic_folder_id: Option<Uuid>,
  ) -> AuthResult<Option<String>> {
    let (folder_id, new_folder_name) = self
      .validate_folder_selection(workspace_id, folder_id, new_folder_name)
      .await?;
    if let Some(name) = new_folder_name {
      let organizer = self
        .organizer
        .as_ref()
        .ok_or_else(|| AuthError::Storage("organizer service unavailable".to_string()))?;
      let folder_id_str = deterministic_folder_id.unwrap_or_else(Uuid::new_v4).to_string();
      match organizer
        .create_folder(
          workspace_id,
          CreateOrganizerFolder {
            id: folder_id_str.clone(),
            parent_id: None,
            name,
            index: None,
          },
        )
        .await
      {
        Ok(created) => return Ok(Some(created.id)),
        Err(crate::organizer::OrganizerError::DuplicateResource { .. }) if deterministic_folder_id.is_some() => {
          let snapshot = organizer
            .snapshot(workspace_id)
            .await
            .map_err(|error| AuthError::Storage(format!("failed to read organizer folders: {error}")))?;
          if crate::organizer::resolve_organizer_folder_id(&snapshot, &folder_id_str).is_some() {
            return Ok(Some(folder_id_str));
          }
          return Err(AuthError::InvalidInput(
            "failed to create protocol folder: duplicate non-folder organizer id".to_string(),
          ));
        }
        Err(error) => {
          return Err(AuthError::InvalidInput(format!(
            "failed to create protocol folder: {error}"
          )));
        }
      }
    }
    Ok(folder_id)
  }

  /// Resolve effective actor locale + IANA timezone from user preferences.
  /// Validates any caller-supplied `requested_locale` against the 2..=32-char
  /// protocol locale contract.
  pub async fn resolve_actor_locale_and_zone(
    &self,
    actor_id: UserId,
    requested_locale: Option<&str>,
  ) -> AuthResult<(String, String)> {
    let defaults = UserPreferenceDefaults {
      locale: self.default_locale.clone(),
      ..Default::default()
    };
    let prefs = self
      .auth_store
      .get_user_preferences(actor_id)
      .await
      .ok()
      .map(|record| record.values.resolve(&defaults));
    let locale = if let Some(requested) = requested_locale.map(str::trim).filter(|s| !s.is_empty()) {
      validate_protocol_locale(requested)?
    } else {
      let fallback = prefs
        .as_ref()
        .map(|p| p.locale.clone())
        .unwrap_or_else(|| self.default_locale.clone());
      validate_protocol_locale(&fallback).unwrap_or_else(|_| "en".to_string())
    };
    let timezone = prefs
      .as_ref()
      .map(|p| p.timezone.clone())
      .filter(|tz| tz.parse::<IanaZone>().is_ok())
      .unwrap_or_else(|| "UTC".to_string());
    Ok((locale, timezone))
  }

  async fn list_active_workspace_members_bounded(
    &self,
    workspace_id: WorkspaceId,
  ) -> Vec<myoxus_domain::entities::WorkspaceMember> {
    let Some(workspace) = &self.workspace_service else {
      return Vec::new();
    };
    let mut active = Vec::new();
    let mut offset: i64 = 0;
    while active.len() < MAX_PROTOCOL_ALL_MEMBERS {
      let Ok(batch) = workspace
        .list_members(workspace_id, offset, PROTOCOL_MEMBER_PAGE_SIZE, None)
        .await
      else {
        break;
      };
      let batch_len = batch.len();
      for member in batch {
        if member.status == MembershipStatus::Accepted {
          active.push(member);
          if active.len() >= MAX_PROTOCOL_ALL_MEMBERS {
            break;
          }
        }
      }
      if (batch_len as i64) < PROTOCOL_MEMBER_PAGE_SIZE {
        break;
      }
      offset += PROTOCOL_MEMBER_PAGE_SIZE;
    }
    active
  }

  /// Validate that a template source is readable for `workspace_id` and has no
  /// mandatory manual `{{input.*}}` prompts (required for recurring background
  /// advance generation).
  #[instrument(skip(self), fields(%actor_id, %workspace_id))]
  pub async fn validate_template_for_recurring(
    &self,
    actor_id: UserId,
    workspace_id: WorkspaceId,
    source: &CalendarProtocolTemplateSource,
    locale: &str,
    has_folder: bool,
    allow_deprecated_revision: bool,
  ) -> AuthResult<CalendarProtocolTemplateSource> {
    self
      .document_templates
      .validate_protocol_template_for_recurring(
        self.template_registry.as_deref(),
        actor_id,
        workspace_id,
        source,
        locale,
        has_folder,
        allow_deprecated_revision,
      )
      .await
      .map_err(map_template_error)
  }

  /// Create a prefilled meeting protocol document from either a workspace
  /// template document or a Registry template revision, prepending a live
  /// `myoxus:event` card when not already present in the template.
  #[instrument(skip(self, cmd), fields(actor_id = %cmd.actor_id, workspace_id = %cmd.workspace_id, event_id = %cmd.event.event_id))]
  pub async fn create_for_event(&self, cmd: CreateProtocolForEventCommand) -> AuthResult<CreatedEventProtocol> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: cmd.actor_id,
          workspace_id: cmd.workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await?;

    let (locale, fallback_tz) = self
      .resolve_actor_locale_and_zone(cmd.actor_id, cmd.locale.as_deref())
      .await?;
    let effective_tz = if cmd.event.timezone.parse::<IanaZone>().is_ok() {
      cmd.event.timezone.clone()
    } else {
      fallback_tz
    };
    // Validate destination selection without side-effects first so a failing
    // template/variable preflight never creates an orphaned Organizer folder.
    let (existing_folder_id, requested_new_folder) = self
      .validate_folder_selection(cmd.workspace_id, cmd.folder_id, cmd.new_folder_name)
      .await?;

    let (mut variables, scalar_meeting_vars, formatted_date) =
      build_meeting_template_variables(&cmd.event, &locale, &effective_tz);

    // One-shot extra manual inputs (`input.*` keys only; reject reserved keys).
    for (key, value) in &cmd.extra_inputs {
      if !key.starts_with("input.") {
        return Err(AuthError::InvalidInput(format!(
          "extra protocol variable '{key}' must start with 'input.'"
        )));
      }
      variables.insert(key.clone(), DocumentTemplateVariable::String(value.clone()));
    }

    let final_title = resolve_protocol_title(
      &locale,
      &cmd.event.title,
      &formatted_date,
      cmd.title_override.as_deref(),
      cmd.title_pattern.as_deref(),
      &scalar_meeting_vars,
    )?;

    let mut prepared = self
      .document_templates
      .preflight_instantiate_for_protocol(
        self.template_registry.as_deref(),
        cmd.actor_id,
        cmd.workspace_id,
        &cmd.template_source,
        &locale,
        existing_folder_id.as_deref(),
        requested_new_folder.as_deref(),
        Some(&final_title),
        &variables,
        cmd.reject_mandatory_inputs,
        cmd.allow_deprecated_revision,
      )
      .await
      .map_err(map_template_error)?;

    if let Some(new_folder_name) = requested_new_folder {
      let created_folder_id = self
        .resolve_or_create_folder(cmd.workspace_id, None, Some(new_folder_name), None)
        .await?;
      prepared = self
        .document_templates
        .preflight_instantiate_for_protocol(
          self.template_registry.as_deref(),
          cmd.actor_id,
          cmd.workspace_id,
          &cmd.template_source,
          &locale,
          created_folder_id.as_deref(),
          None,
          Some(&final_title),
          &variables,
          cmd.reject_mandatory_inputs,
          cmd.allow_deprecated_revision,
        )
        .await
        .map_err(map_template_error)?;
    }

    if !prepared.has_event_block(None).map_err(map_template_error)? {
      prepared = prepared
        .with_prepend_blocks(vec![yjs::DocumentFragmentBlock::Event {
          event_id: cmd.event.event_id.to_string(),
          workspace_id: Some(cmd.workspace_id.to_string()),
        }])
        .map_err(map_template_error)?;
    }

    let instantiated = self
      .document_templates
      .instantiate_with_reserved_id(cmd.actor_id, cmd.workspace_id, prepared, cmd.reserved_doc_id)
      .await
      .map_err(map_template_error)?;

    if cmd.link_immediately
      && let Err(error) = self
        .calendar_repo
        .upsert_event_protocol_link(
          cmd.link_event_id.unwrap_or(cmd.event.event_id),
          instantiated.doc_id,
          cmd.event.occurrence_start,
          Some(cmd.actor_id),
        )
        .await
    {
      let _ = self
        .document_templates
        .compensate_created_document(
          cmd.actor_id,
          cmd.workspace_id,
          instantiated.doc_id,
          Some(&instantiated.entry_id),
          "protocol link persistence failed",
        )
        .await;
      return Err(map_repo_err(error));
    }

    let folder_id = if instantiated.folder_id.is_empty() {
      None
    } else {
      Some(instantiated.folder_id)
    };
    Ok(CreatedEventProtocol {
      doc_id: instantiated.doc_id,
      external_id: instantiated.external_id,
      entry_id: instantiated.entry_id,
      folder_id,
    })
  }

  /// Execute one admitted Glirulus `calendar_protocol` occurrence: build facts
  /// from the current event/override, instantiate the protocol with the
  /// reserved document ID, commit the `'minutes_for'` link + effect ACK
  /// atomically, and emit idempotent `calendar_protocol_ready` in-app
  /// notifications to authorized active participants.
  #[instrument(skip_all, fields(run_id = %accepted.run_id, event_id = %protocol.event_id, occurrence = %protocol.original_key))]
  pub async fn execute_automation_protocol(
    &self,
    accepted: &AcceptedAutomationRun,
    protocol: &AcceptedCalendarProtocol,
    fence: AutomationEffectFence,
  ) -> Result<serde_json::Value, WorkspaceAutomationServiceError> {
    let actor_id = accepted.actor_id.ok_or_else(|| {
      WorkspaceAutomationServiceError::new(ERR_AUTOMATION_FORBIDDEN, "calendar protocol actor unavailable")
    })?;
    let master = self
      .calendar_repo
      .get_calendar_event(protocol.event_id)
      .await
      .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?
      .ok_or_else(|| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_NOT_FOUND, "calendar event not found"))?;
    if master.workspace_id != Some(accepted.workspace_id) || master.origin != CalendarEventOrigin::Native {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_FORBIDDEN,
        "calendar event is not a native event in this workspace",
      ));
    }
    if master.payload["status"]
      .as_str()
      .is_some_and(|status| status.eq_ignore_ascii_case("CANCELLED"))
    {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        "calendar master event cancelled",
      ));
    }
    let timing = self
      .calendar_repo
      .get_calendar_timing(master.id)
      .await
      .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?
      .ok_or_else(|| {
        WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, "calendar recurrence timing unavailable")
      })?;
    if timing.suppresses(protocol.original_key) {
      return Err(WorkspaceAutomationServiceError::new(
        ERR_AUTOMATION_RUN_FAILED,
        "calendar occurrence suppressed after admission",
      ));
    }

    // Dynamically resolve any detached `This` override child matching
    // `(master.id, original_key)` — including one created after admission —
    // falling back to `protocol.target_event_id` when distinct.
    let mut override_child = self
      .calendar_repo
      .find_detached_child_event(master.id, protocol.original_key)
      .await
      .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?
      .filter(|child| child.workspace_id == Some(accepted.workspace_id));
    if override_child.is_none() && protocol.target_event_id != protocol.event_id {
      override_child = self
        .calendar_repo
        .get_calendar_event(protocol.target_event_id)
        .await
        .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?
        .filter(|child| {
          child.workspace_id == Some(accepted.workspace_id) && child.recurrence_parent_id == Some(protocol.event_id)
        });
    }

    let (effective, effective_event_id, effective_starts_at, effective_ends_at, effective_all_day) =
      if let Some(child) = &override_child {
        if child.payload["status"]
          .as_str()
          .is_some_and(|status| status.eq_ignore_ascii_case("CANCELLED"))
        {
          return Err(WorkspaceAutomationServiceError::new(
            ERR_AUTOMATION_RUN_FAILED,
            "calendar override occurrence cancelled",
          ));
        }
        (child, child.id, child.starts_at, child.ends_at, child.all_day)
      } else {
        let excluded =
          crate::calendar::projection::original_key_is_excluded(&master, timing.zone, protocol.original_key)
            .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?;
        let cancelled_instance = self
          .calendar_repo
          .find_instance_by_event_and_start(master.id, protocol.original_key)
          .await
          .map_err(|e| WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, e.to_string()))?
          .is_some_and(|inst| inst.is_cancelled);
        if excluded || cancelled_instance {
          return Err(WorkspaceAutomationServiceError::new(
            ERR_AUTOMATION_RUN_FAILED,
            "calendar occurrence excluded or cancelled",
          ));
        }
        (
          &master,
          master.id,
          protocol.actual_starts_at,
          protocol.actual_ends_at,
          protocol.all_day,
        )
      };

    let timezone = self.resolve_event_timezone(master.id, effective, actor_id).await;
    let facts = self
      .build_event_facts(
        accepted.workspace_id,
        actor_id,
        effective,
        effective_event_id,
        Some(protocol.original_key),
        effective_starts_at,
        effective_ends_at,
        effective_all_day,
        timezone,
      )
      .await
      .map_err(map_auth_to_automation_err)?;

    let template_source = match protocol.template_source_kind.as_str() {
      "registry_revision" => CalendarProtocolTemplateSource::RegistryRevision {
        revision_id: protocol.template_revision_id.ok_or_else(|| {
          WorkspaceAutomationServiceError::new(ERR_AUTOMATION_ACTION_INVALID, "missing template_revision_id")
        })?,
      },
      "workspace_doc" => CalendarProtocolTemplateSource::WorkspaceDoc {
        doc_id: protocol.template_doc_id.ok_or_else(|| {
          WorkspaceAutomationServiceError::new(ERR_AUTOMATION_ACTION_INVALID, "missing template_doc_id")
        })?,
      },
      _ => {
        return Err(WorkspaceAutomationServiceError::new(
          ERR_AUTOMATION_ACTION_INVALID,
          "unsupported calendar protocol template source kind",
        ));
      }
    };

    // Crash/retry adoption: if a prior worker created `protocol.doc_id` live
    // before crashing or hitting transient ACK lock contention, adopt that
    // document idempotently instead of colliding on `docs.id`.
    let existing_live = self
      .document_templates
      .find_live_reserved_doc(accepted.workspace_id, protocol.doc_id)
      .await
      .map_err(|e| map_auth_to_automation_err(map_template_error(e)))?;

    let (created, adopted) = if let Some((doc_id, external_id)) = existing_live {
      (
        CreatedEventProtocol {
          doc_id,
          external_id,
          entry_id: String::new(),
          folder_id: protocol.folder_id.clone(),
        },
        true,
      )
    } else {
      // If the configured folder was deleted after schedule setup, degrade
      // cleanly to workspace root instead of silently failing delivery.
      let created = match Box::pin(self.create_for_event(CreateProtocolForEventCommand {
        actor_id,
        workspace_id: accepted.workspace_id,
        event: facts.clone(),
        template_source: template_source.clone(),
        locale: Some(protocol.locale.clone()),
        title_override: None,
        title_pattern: protocol.title_pattern.clone(),
        folder_id: protocol.folder_id.clone(),
        new_folder_name: None,
        extra_inputs: BTreeMap::new(),
        reject_mandatory_inputs: true,
        allow_deprecated_revision: true,
        reserved_doc_id: Some(protocol.doc_id),
        link_event_id: None,
        link_immediately: false,
      }))
      .await
      {
        Ok(created) => created,
        Err(AuthError::NotFound(msg))
          if protocol.folder_id.is_some()
            && (msg.contains("protocol folder") || msg.contains("destination was not found")) =>
        {
          warn!(
            workspace_id = %accepted.workspace_id,
            event_id = %protocol.event_id,
            "configured calendar protocol folder unavailable; creating protocol at workspace root"
          );
          Box::pin(self.create_for_event(CreateProtocolForEventCommand {
            actor_id,
            workspace_id: accepted.workspace_id,
            event: facts.clone(),
            template_source,
            locale: Some(protocol.locale.clone()),
            title_override: None,
            title_pattern: protocol.title_pattern.clone(),
            folder_id: None,
            new_folder_name: None,
            extra_inputs: BTreeMap::new(),
            reject_mandatory_inputs: true,
            allow_deprecated_revision: true,
            reserved_doc_id: Some(protocol.doc_id),
            link_event_id: None,
            link_immediately: false,
          }))
          .await
          .map_err(map_auth_to_automation_err)?
        }
        Err(error) => return Err(map_auth_to_automation_err(error)),
      };
      (created, false)
    };

    let result_json = serde_json::json!({
      "docId": created.doc_id,
      "protocolExternalId": created.external_id,
      "eventId": protocol.event_id,
      "targetEventId": effective_event_id,
      "occurrenceStart": protocol.original_key.to_rfc3339(),
    });

    // Link on the master event with `occurrence_start = Some(original_key)` so
    // both master projections and override lookups resolve this occurrence cleanly.
    if let Err(error) = self
      .calendar_repo
      .acknowledge_calendar_protocol_effect_and_link(
        protocol.event_id,
        created.doc_id,
        Some(protocol.original_key),
        actor_id,
        fence,
        result_json.clone(),
      )
      .await
    {
      // Only compensate a freshly created document on explicit terminal
      // occurrence/schedule rejections where no worker can validly commit the
      // slot. Never trash `protocol.doc_id` on stale worker claims (another
      // worker may adopt or already have committed it) or transient DB contention.
      let terminal_occurrence_rejected = matches!(
        &error,
        RepositoryError::Validation(msg)
          if matches!(
            msg.as_str(),
            "calendarProtocolOccurrenceCancelled"
              | "calendarProtocolOccurrenceSuppressed"
              | "calendarProtocolEventUnavailable"
              | "calendarProtocolScheduleUnavailable"
          )
      );
      if !adopted && terminal_occurrence_rejected {
        let _ = self
          .document_templates
          .compensate_created_document(
            actor_id,
            accepted.workspace_id,
            created.doc_id,
            Some(&created.entry_id),
            "calendar protocol occurrence rejected terminally",
          )
          .await;
      }
      return Err(WorkspaceAutomationServiceError::from(error));
    }

    self
      .notify_protocol_ready(
        accepted.workspace_id,
        effective_event_id,
        &created,
        &facts,
        effective.all_members,
        actor_id,
      )
      .await;

    Ok(result_json)
  }

  /// Emit idempotent `calendar_protocol_ready` in-app notifications to active
  /// workspace participants (reusing `NotificationService::create_notification`,
  /// requiring zero new `OutboxEventType`).
  async fn notify_protocol_ready(
    &self,
    workspace_id: WorkspaceId,
    event_id: CalendarEventId,
    created: &CreatedEventProtocol,
    facts: &MeetingProtocolEventFacts,
    all_members: bool,
    actor_id: UserId,
  ) {
    let Some(notifications) = &self.notification_service else {
      return;
    };
    let mut recipients = BTreeSet::new();
    if all_members {
      for member in self.list_active_workspace_members_bounded(workspace_id).await {
        recipients.insert(member.user.id);
      }
    }
    for participant in &facts.participants {
      if let Some(uid) = participant.user_id {
        recipients.insert(uid);
      }
    }
    recipients.insert(actor_id);

    // Filter recipients through authoritative active workspace membership so a
    // removed/disabled participant never receives a protocol notification.
    let candidate_ids: Vec<UserId> = recipients.into_iter().collect();
    let active_members = match self
      .calendar_repo
      .resolve_active_workspace_members(workspace_id, &candidate_ids)
      .await
    {
      Ok(map) => map,
      Err(error) => {
        warn!(workspace_id = %workspace_id, error = %error, "failed to verify active protocol notification recipients");
        return;
      }
    };

    let payload = serde_json::json!({
      "workspaceId": workspace_id,
      "eventId": event_id,
      "protocolExternalId": created.external_id,
      "eventTitle": facts.title,
      "startsAt": facts.starts_at.to_rfc3339(),
    });
    for user_id in active_members.into_keys() {
      let idempotency_key = format!("calendar_protocol:{}:{user_id}", created.doc_id);
      if let Err(error) = notifications
        .create_notification(
          user_id,
          "calendar_protocol_ready".to_string(),
          Some("info".to_string()),
          Some(idempotency_key),
          payload.clone(),
        )
        .await
      {
        warn!(
          workspace_id = %workspace_id,
          doc_id = %created.doc_id,
          user_id = %user_id,
          error = %error,
          "calendar_protocol_ready notification delivery failed"
        );
      }
    }
  }

  pub(crate) async fn resolve_event_timezone(
    &self,
    master_id: CalendarEventId,
    event: &CalendarEvent,
    actor_id: UserId,
  ) -> String {
    if let Ok(Some(timing)) = self.calendar_repo.get_calendar_timing(master_id).await {
      return String::from(timing.zone);
    }
    if let Some(tz) = event.payload["originalTimezone"]
      .as_str()
      .filter(|tz| tz.parse::<IanaZone>().is_ok())
    {
      return tz.to_string();
    }
    self
      .resolve_actor_locale_and_zone(actor_id, None)
      .await
      .map(|(_, tz)| tz)
      .unwrap_or_else(|_| "UTC".to_string())
  }

  #[allow(clippy::too_many_arguments)]
  pub(crate) async fn build_event_facts(
    &self,
    workspace_id: WorkspaceId,
    actor_id: UserId,
    event: &CalendarEvent,
    event_id: CalendarEventId,
    occurrence_start: Option<DateTime<Utc>>,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    all_day: bool,
    timezone: String,
  ) -> AuthResult<MeetingProtocolEventFacts> {
    let mut participants = Vec::new();
    let mut seen_users = BTreeSet::new();
    let mut seen_emails = BTreeSet::new();
    let mut organizer_name = String::new();
    let mut organizer_email = String::new();

    for p in &event.participants {
      let name = p.display_name.as_deref().unwrap_or("").trim().to_string();
      let email = p.email.trim().to_string();
      if p.is_organizer && organizer_email.is_empty() {
        organizer_name = if name.is_empty() { email.clone() } else { name.clone() };
        organizer_email = email.clone();
      }
      if let Some(uid) = p.user_id {
        seen_users.insert(uid);
      }
      if !email.is_empty() {
        seen_emails.insert(email.to_ascii_lowercase());
      }
      participants.push(MeetingParticipantSnapshot {
        user_id: p.user_id,
        name: if name.is_empty() { email.clone() } else { name },
        email,
        is_organizer: p.is_organizer,
      });
    }

    if event.all_members {
      for member in self.list_active_workspace_members_bounded(workspace_id).await {
        if !seen_users.insert(member.user.id) {
          continue;
        }
        let email = member.user.email.trim().to_string();
        if !email.is_empty() && !seen_emails.insert(email.to_ascii_lowercase()) {
          continue;
        }
        let name = member.user.name.trim().to_string();
        participants.push(MeetingParticipantSnapshot {
          user_id: Some(member.user.id),
          name: if name.is_empty() { email.clone() } else { name },
          email,
          is_organizer: false,
        });
      }
    }

    if organizer_email.is_empty()
      && let Ok(Some(actor)) = self.auth_store.get_user_by_id(actor_id).await
    {
      organizer_email = actor.email.trim().to_string();
      organizer_name = actor
        .name
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
        .unwrap_or_else(|| organizer_email.clone());
    }

    let location = event
      .location
      .clone()
      .or_else(|| event.payload["location"].as_str().map(str::to_string))
      .map(|s| s.trim().to_string())
      .filter(|s| !s.is_empty());

    Ok(MeetingProtocolEventFacts {
      event_id,
      occurrence_start,
      title: event.title.clone().unwrap_or_default().trim().to_string(),
      starts_at,
      ends_at,
      all_day,
      location,
      description_delta: event.description_delta.clone(),
      timezone,
      organizer_name,
      organizer_email,
      participants,
    })
  }
}

/// Immediate protocol creation request nested inside `ScheduleMeetingCommand`.
#[derive(Debug, Clone)]
pub struct ScheduleMeetingProtocolInput {
  pub template_source: CalendarProtocolTemplateSource,
  pub title_override: Option<String>,
  pub folder_id: Option<String>,
  pub new_folder_name: Option<String>,
  pub locale: Option<String>,
  pub extra_inputs: BTreeMap<String, String>,
  /// When `true` on a recurring series (without `protocol_schedule`), links the
  /// immediate protocol with `occurrence_start = NULL` as one shared ongoing
  /// series protocol instead of binding it to occurrence 1.
  pub shared_series_protocol: bool,
}

/// Recurring advance protocol schedule request nested inside
/// `ScheduleMeetingCommand` or `ConfigureEventProtocolScheduleCommand`.
#[derive(Debug, Clone)]
pub struct ScheduleMeetingProtocolScheduleInput {
  pub lead_minutes: i32,
  pub template_source: CalendarProtocolTemplateSource,
  pub folder_id: Option<String>,
  pub new_folder_name: Option<String>,
  pub locale: Option<String>,
  pub title_pattern: Option<String>,
}

/// Synchronous, idempotent direct meeting scheduling command (`scheduleMeeting`).
#[derive(Debug, Clone)]
pub struct ScheduleMeetingCommand {
  pub idempotency_key: String,
  pub title: String,
  pub starts_at: DateTime<Utc>,
  pub ends_at: DateTime<Utc>,
  pub all_day: bool,
  pub location: Option<String>,
  pub tag_id: Option<CalendarEventTagId>,
  pub description_delta: Option<serde_json::Value>,
  pub all_members: bool,
  pub participants: Option<Vec<NativeParticipantInput>>,
  pub recurrence: Option<RecurrenceRule>,
  pub reminders: Option<Vec<ReminderInput>>,
  pub protocol: Option<ScheduleMeetingProtocolInput>,
  pub protocol_schedule: Option<ScheduleMeetingProtocolScheduleInput>,
}

/// Result of [`MeetingSchedulingService::schedule_meeting`].
#[derive(Debug, Clone)]
pub struct ScheduledMeetingResult {
  pub event: CalendarEvent,
  pub protocol_external_id: Option<String>,
  pub folder_id: Option<String>,
}

/// Command for 1-click protocol creation on an existing native calendar event.
#[derive(Debug, Clone)]
pub struct CreateEventProtocolCommand {
  pub event_id: CalendarEventId,
  pub occurrence_start: Option<DateTime<Utc>>,
  pub template_source: CalendarProtocolTemplateSource,
  pub title_override: Option<String>,
  pub folder_id: Option<String>,
  pub new_folder_name: Option<String>,
  pub locale: Option<String>,
  pub extra_inputs: BTreeMap<String, String>,
}

/// Result of [`MeetingSchedulingService::create_event_protocol`].
#[derive(Debug, Clone)]
pub struct CreatedEventProtocolResult {
  pub event: CalendarEvent,
  pub protocol_external_id: String,
  pub folder_id: Option<String>,
}

/// Command for configuring or removing recurring advance protocol generation on
/// an existing native recurring master event.
#[derive(Debug, Clone)]
pub struct ConfigureEventProtocolScheduleCommand {
  pub event_id: CalendarEventId,
  pub schedule: Option<ScheduleMeetingProtocolScheduleInput>,
}

/// Authoritative application service for direct meeting scheduling, 1-click
/// event protocol creation, and recurring advance protocol schedule management.
#[derive(Clone)]
pub struct MeetingSchedulingService {
  native_events: Arc<NativeEventService>,
  calendar_repo: Arc<dyn CalendarRepository>,
  protocols: Arc<MeetingProtocolService>,
  permission: Arc<PermissionService>,
  auth_store: Arc<dyn AuthStore>,
}

impl MeetingSchedulingService {
  pub fn new(
    native_events: Arc<NativeEventService>,
    calendar_repo: Arc<dyn CalendarRepository>,
    protocols: Arc<MeetingProtocolService>,
    permission: Arc<PermissionService>,
    auth_store: Arc<dyn AuthStore>,
  ) -> Self {
    Self {
      native_events,
      calendar_repo,
      protocols,
      permission,
      auth_store,
    }
  }

  /// Synchronously create a native calendar meeting (with participants,
  /// organizer, reminders, optional immediate prefilled protocol embedding a
  /// live `myoxus:event` block, and optional recurring advance protocol
  /// schedule) in one idempotent call with zero Glirulus polling overhead.
  #[instrument(skip(self, cmd), fields(%actor_id, %workspace_id))]
  pub async fn schedule_meeting(
    &self,
    actor_id: UserId,
    workspace_id: WorkspaceId,
    cmd: ScheduleMeetingCommand,
  ) -> AuthResult<ScheduledMeetingResult> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await?;

    let idempotency_key = cmd.idempotency_key.trim();
    if idempotency_key.is_empty() || idempotency_key.len() > MAX_IDEMPOTENCY_KEY_BYTES {
      return Err(AuthError::InvalidInput(
        "idempotencyKey must be 1..=128 bytes".to_string(),
      ));
    }
    let title = cmd.title.trim().to_string();
    if title.is_empty() || title.len() > 1024 {
      return Err(AuthError::InvalidInput(
        "meeting title must be non-empty and at most 1024 bytes".to_string(),
      ));
    }
    if cmd.ends_at < cmd.starts_at {
      return Err(AuthError::InvalidInput(
        "calendar event ends_at must be greater than or equal to starts_at".to_string(),
      ));
    }
    if let Some(sched) = &cmd.protocol_schedule {
      if cmd.recurrence.is_none() {
        return Err(AuthError::InvalidInput(
          "recurring advance protocol schedule requires a recurring event".to_string(),
        ));
      }
      validate_protocol_schedule_bounds(sched.lead_minutes, sched.title_pattern.as_deref())?;
    }
    if let Some(proto) = &cmd.protocol
      && proto.shared_series_protocol
    {
      if cmd.recurrence.is_none() {
        return Err(AuthError::InvalidInput(
          "sharedSeriesProtocol requires a recurring event".to_string(),
        ));
      }
      if cmd.protocol_schedule.is_some() {
        return Err(AuthError::InvalidInput(
          "sharedSeriesProtocol cannot be combined with a recurring protocolSchedule".to_string(),
        ));
      }
    }

    // Validate recurrence upfront and derive the canonical first occurrence key
    // (UTC midnight for all-day, microsecond-truncated rule slot for timed) so
    // occurrence-1 protocol linking & deduplication match `projection::next_reminder_instance`.
    let (canonical_recurrence, first_occurrence_key) = if let Some(rule) = cmd.recurrence.clone() {
      let canonical = myoxus_domain::scheduling::calendar::canonical_rule(rule);
      myoxus_domain::scheduling::calendar::validate_native_rule(&canonical, cmd.starts_at, cmd.all_day)
        .map_err(|_| AuthError::InvalidInput("recurrence start and date kind must match the native event".into()))?;
      let first_occ = crate::scheduling::first_matching(
        &canonical,
        None,
        myoxus_domain::scheduling::CalculationBudget::default(),
        &|_| true,
      )
      .map_err(|error| AuthError::InvalidInput(format!("invalid recurrence rule: {error}")))?
      .ok_or_else(|| AuthError::InvalidInput("recurrence rule produces no occurrences".to_string()))?;
      let first_key = if cmd.all_day {
        first_occ.nominal.date().and_time(chrono::NaiveTime::MIN).and_utc()
      } else {
        first_occ.due_at
      };
      (Some(canonical), Some(first_key))
    } else {
      (None, None)
    };

    let protocol_occurrence_start = if cmd.protocol.as_ref().is_some_and(|p| p.shared_series_protocol) {
      None
    } else {
      first_occurrence_key
    };

    // Validate location, reminders, participants, and tag workspace ownership
    // BEFORE creating any Organizer folder or protocol document.
    let normalized_location = NativeEventService::normalize_location(cmd.location.clone())?;
    if let Some(reminders) = &cmd.reminders {
      let mapped: Vec<myoxus_domain::repositories::NativeEventReminderInput> = reminders
        .iter()
        .map(|r| myoxus_domain::repositories::NativeEventReminderInput {
          minutes_before: r.minutes_before,
          channel: r.channel.clone(),
        })
        .collect();
      NativeEventService::validate_reminder_inputs(&mapped)?;
    }
    let normalized_participants = match cmd.participants.clone() {
      Some(raw) => {
        let normalized = NativeEventService::normalize_participant_inputs(raw)?;
        let member_ids: Vec<UserId> = normalized.iter().filter_map(|p| p.user_id).collect();
        if !member_ids.is_empty() {
          let resolved = self
            .calendar_repo
            .resolve_active_workspace_members(workspace_id, &member_ids)
            .await
            .map_err(map_repo_err)?;
          for entry in &normalized {
            if let Some(uid) = entry.user_id {
              let Some((member_email, _)) = resolved.get(&uid) else {
                return Err(AuthError::ActionForbidden);
              };
              if let Some(supplied) = entry.email.as_deref()
                && !supplied.eq_ignore_ascii_case(member_email)
              {
                return Err(AuthError::InvalidInput(
                  "participant email does not match workspace member".to_string(),
                ));
              }
            }
          }
        }
        Some(normalized)
      }
      None => None,
    };
    if let Some(tag_id) = cmd.tag_id {
      let valid = self
        .calendar_repo
        .check_workspace_tag_exists(workspace_id, tag_id)
        .await
        .map_err(map_repo_err)?;
      if !valid {
        return Err(AuthError::InvalidInput(
          "Calendar tag is outside the workspace".to_string(),
        ));
      }
    }

    let reserved_event_id = Uuid::new_v5(
      &workspace_id,
      format!("schedule-meeting:{actor_id}:{idempotency_key}").as_bytes(),
    );
    let request_fingerprint = schedule_meeting_fingerprint(&cmd);

    // Fast-path idempotency hit: return committed result without creating any
    // duplicate event, folder, or protocol document.
    if let Some(existing) = self
      .check_existing_scheduled(
        workspace_id,
        actor_id,
        reserved_event_id,
        &request_fingerprint,
        protocol_occurrence_start,
      )
      .await?
    {
      return Ok(existing);
    }

    let (default_locale, actor_tz) = self.protocols.resolve_actor_locale_and_zone(actor_id, None).await?;
    let event_timezone = canonical_recurrence
      .as_ref()
      .map(|rule| String::from(rule.zone))
      .unwrap_or(actor_tz);

    // Validate all folder selections, locales, and templates BEFORE creating
    // any Organizer folder or protocol document.
    let validated_proto_folder = if let Some(proto) = &cmd.protocol {
      let (proto_locale, _) = self
        .protocols
        .resolve_actor_locale_and_zone(actor_id, proto.locale.as_deref())
        .await?;
      let folder_sel = self
        .protocols
        .validate_folder_selection(workspace_id, proto.folder_id.clone(), proto.new_folder_name.clone())
        .await?;
      for key in proto.extra_inputs.keys() {
        if !key.starts_with("input.") {
          return Err(AuthError::InvalidInput(format!(
            "extra protocol variable '{key}' must start with 'input.'"
          )));
        }
      }
      if let Some(raw_title) = proto.title_override.as_deref().map(str::trim).filter(|s| !s.is_empty())
        && raw_title.len() > MAX_PROTOCOL_TITLE_BYTES
      {
        return Err(AuthError::InvalidInput(format!(
          "protocol title exceeds {MAX_PROTOCOL_TITLE_BYTES} bytes"
        )));
      }
      Some((proto_locale, folder_sel))
    } else {
      None
    };

    let proto_has_folder = validated_proto_folder
      .as_ref()
      .is_some_and(|(_, (existing_fid, new_name))| existing_fid.is_some() || new_name.is_some());

    let validated_sched = if let Some(sched) = &cmd.protocol_schedule {
      let (sched_locale, _) = self
        .protocols
        .resolve_actor_locale_and_zone(actor_id, sched.locale.as_deref())
        .await?;
      let folder_sel = self
        .protocols
        .validate_folder_selection(workspace_id, sched.folder_id.clone(), sched.new_folder_name.clone())
        .await?;
      let sched_has_folder = folder_sel.0.is_some() || folder_sel.1.is_some() || proto_has_folder;
      let resolved_sched_source = self
        .protocols
        .validate_template_for_recurring(
          actor_id,
          workspace_id,
          &sched.template_source,
          &sched_locale,
          sched_has_folder,
          false,
        )
        .await?;
      Some((sched_locale, folder_sel, resolved_sched_source))
    } else {
      None
    };

    // Build authoritative participant facts and dry-preflight the immediate
    // protocol template BEFORE creating any new Organizer folder.
    let immediate_facts = if let Some(proto) = &cmd.protocol {
      let facts = self
        .build_precreate_event_facts(
          workspace_id,
          actor_id,
          reserved_event_id,
          &title,
          cmd.starts_at,
          cmd.ends_at,
          cmd.all_day,
          normalized_location.clone(),
          cmd.description_delta.clone(),
          cmd.all_members,
          normalized_participants.as_deref(),
          protocol_occurrence_start,
          event_timezone.clone(),
        )
        .await?;
      let (proto_locale, (existing_folder_id, requested_new_folder)) =
        validated_proto_folder.as_ref().expect("validated above");
      if requested_new_folder.is_some()
        || validated_sched
          .as_ref()
          .is_some_and(|(_, (_, new_sched_folder), _)| new_sched_folder.is_some())
      {
        let (mut vars, scalars, formatted_date) =
          build_meeting_template_variables(&facts, proto_locale, &event_timezone);
        for (k, v) in &proto.extra_inputs {
          vars.insert(k.clone(), DocumentTemplateVariable::String(v.clone()));
        }
        let preview_title = resolve_protocol_title(
          proto_locale,
          &facts.title,
          &formatted_date,
          proto.title_override.as_deref(),
          None,
          &scalars,
        )?;
        let _ = self
          .protocols
          .document_templates()
          .preflight_instantiate_for_protocol(
            self.protocols.template_registry.as_deref(),
            actor_id,
            workspace_id,
            &proto.template_source,
            proto_locale,
            existing_folder_id.as_deref(),
            requested_new_folder.as_deref(),
            Some(&preview_title),
            &vars,
            false,
            false,
          )
          .await
          .map_err(map_template_error)?;
      }
      Some(facts)
    } else {
      None
    };

    // All read-only validations passed; now create any requested Organizer
    // folder once so immediate protocol and schedule share the exact same ID.
    let immediate_folder_id = if let Some((_, (existing_fid, new_name))) = validated_proto_folder {
      self
        .protocols
        .resolve_or_create_folder(
          workspace_id,
          existing_fid,
          new_name,
          Some(Uuid::new_v5(&reserved_event_id, b"schedule_meeting_protocol_folder")),
        )
        .await?
    } else {
      None
    };

    let schedule_config = if let (Some(sched), Some((sched_locale, (existing_fid, new_name), resolved_sched_source))) =
      (&cmd.protocol_schedule, validated_sched)
    {
      let sched_folder_id = if existing_fid.is_none() && new_name.is_none() {
        immediate_folder_id.clone()
      } else {
        self
          .protocols
          .resolve_or_create_folder(
            workspace_id,
            existing_fid,
            new_name,
            Some(Uuid::new_v5(&reserved_event_id, b"schedule_meeting_schedule_folder")),
          )
          .await?
      };
      Some(CalendarProtocolScheduleConfig {
        lead_minutes: sched.lead_minutes,
        template_source: resolved_sched_source,
        folder_id: sched_folder_id,
        locale: if sched_locale.is_empty() {
          default_locale
        } else {
          sched_locale
        },
        title_pattern: sched
          .title_pattern
          .as_deref()
          .map(str::trim)
          .filter(|s| !s.is_empty())
          .map(str::to_string),
      })
    } else {
      None
    };

    let created_protocol = if let (Some(proto), Some(facts)) = (&cmd.protocol, immediate_facts) {
      let created = self
        .protocols
        .create_for_event(CreateProtocolForEventCommand {
          actor_id,
          workspace_id,
          event: facts,
          template_source: proto.template_source.clone(),
          locale: proto.locale.clone(),
          title_override: proto.title_override.clone(),
          title_pattern: None,
          folder_id: immediate_folder_id.clone(),
          new_folder_name: None,
          extra_inputs: proto.extra_inputs.clone(),
          reject_mandatory_inputs: false,
          allow_deprecated_revision: false,
          reserved_doc_id: None,
          link_event_id: None,
          link_immediately: false,
        })
        .await?;
      Some(created)
    } else {
      None
    };

    let result_folder_id = created_protocol
      .as_ref()
      .and_then(|p| p.folder_id.clone())
      .or_else(|| schedule_config.as_ref().and_then(|s| s.folder_id.clone()));

    let mark_initial_occurrence = if created_protocol.is_some() && schedule_config.is_some() {
      protocol_occurrence_start
    } else {
      None
    };
    let schedule_meta = serde_json::json!({
      "actorId": actor_id,
      "fingerprint": request_fingerprint,
      "folderId": result_folder_id,
    });

    let native_input = NativeCreateInput {
      id: Some(reserved_event_id),
      imported_recurrence: None,
      recurrence: canonical_recurrence,
      title: Some(title),
      description_delta: cmd.description_delta,
      location: normalized_location,
      starts_at: cmd.starts_at,
      ends_at: cmd.ends_at,
      all_day: cmd.all_day,
      all_members: cmd.all_members,
      tag_id: cmd.tag_id,
      source_doc_id: created_protocol.as_ref().map(|p| p.doc_id),
      source_anchor: None,
      source_relation: created_protocol
        .as_ref()
        .map(|_| CalendarSourceLinkRelation::MinutesFor),
      source_occurrence_start: created_protocol.as_ref().and(protocol_occurrence_start),
      participants: normalized_participants,
      reminders: cmd.reminders,
    };

    match self
      .native_events
      .create_native_event_for_schedule(
        workspace_id,
        actor_id,
        native_input,
        schedule_config,
        mark_initial_occurrence,
        Some(schedule_meta),
      )
      .await
    {
      Ok(event) => {
        info!(
          workspace_id = %workspace_id,
          event_id = %event.id,
          protocol_doc_id = ?created_protocol.as_ref().map(|p| p.doc_id),
          "scheduled meeting synchronously"
        );
        Ok(ScheduledMeetingResult {
          event,
          protocol_external_id: created_protocol.map(|p| p.external_id),
          folder_id: result_folder_id,
        })
      }
      Err(error) => {
        if let Some(created) = &created_protocol {
          let _ = self
            .protocols
            .document_templates()
            .compensate_created_document(
              actor_id,
              workspace_id,
              created.doc_id,
              Some(&created.entry_id),
              "scheduleMeeting event persistence failed",
            )
            .await;
        }
        // Handle concurrent double-click race: if the winning call already
        // committed the exact same idempotency key + fingerprint, return it.
        if let Some(existing) = self
          .check_existing_scheduled(
            workspace_id,
            actor_id,
            reserved_event_id,
            &request_fingerprint,
            protocol_occurrence_start,
          )
          .await?
        {
          return Ok(existing);
        }
        Err(error)
      }
    }
  }

  /// Create a prefilled protocol from a template for any existing native event
  /// or recurrence occurrence that does not yet have a live linked protocol.
  #[instrument(skip(self, cmd), fields(%actor_id, %workspace_id, event_id = %cmd.event_id))]
  pub async fn create_event_protocol(
    &self,
    actor_id: UserId,
    workspace_id: WorkspaceId,
    cmd: CreateEventProtocolCommand,
  ) -> AuthResult<CreatedEventProtocolResult> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await?;

    let event = self
      .calendar_repo
      .get_calendar_event(cmd.event_id)
      .await
      .map_err(map_repo_err)?
      .ok_or_else(|| AuthError::NotFound("calendar event not found".to_string()))?;
    if event.workspace_id != Some(workspace_id) {
      return Err(AuthError::ActionForbidden);
    }
    if event.origin != CalendarEventOrigin::Native {
      return Err(AuthError::InvalidInput(
        "protocol creation is only supported for workspace-native events".to_string(),
      ));
    }

    // Resolve canonical link target `(link_event_id, link_occurrence_start)`
    // and embedded `myoxus:event` target `embed_event_id` so detached `This`
    // override children always share the master's `(master_id, Some(original_key))`
    // protocol slot (consistent with Glirulus admission and dedupe).
    let (
      link_event_id,
      link_occurrence_start,
      embed_event_id,
      actual_starts_at,
      actual_ends_at,
      actual_all_day,
      effective_event,
    ) = if let Some(master_id) = event.recurrence_parent_id {
      let raw_key = event.payload["recurrenceId"]
        .as_str()
        .ok_or_else(|| AuthError::InvalidInput("detached calendar override missing recurrenceId".to_string()))?;
      let original_key = crate::calendar::projection::original_key(raw_key)
        .map_err(|_| AuthError::InvalidInput("invalid detached override recurrenceId".to_string()))?;
      if let Some(supplied) = cmd.occurrence_start
        && supplied != original_key
      {
        return Err(AuthError::InvalidInput(
          "occurrenceStart does not match detached override recurrenceId".to_string(),
        ));
      }
      (
        master_id,
        Some(original_key),
        event.id,
        event.starts_at,
        event.ends_at,
        event.all_day,
        event.clone(),
      )
    } else if let Some(occ_start) = cmd.occurrence_start {
      if self
        .calendar_repo
        .get_calendar_timing(event.id)
        .await
        .map_err(map_repo_err)?
        .is_none()
      {
        return Err(AuthError::InvalidInput(
          "occurrenceStart requires a recurring calendar event".to_string(),
        ));
      }
      if let Some(child) = self
        .calendar_repo
        .find_detached_child_event(event.id, occ_start)
        .await
        .map_err(map_repo_err)?
        .filter(|c| c.workspace_id == Some(workspace_id))
      {
        (
          event.id,
          Some(occ_start),
          child.id,
          child.starts_at,
          child.ends_at,
          child.all_day,
          child,
        )
      } else {
        let duration = event.ends_at - event.starts_at;
        let override_instance = self
          .calendar_repo
          .find_instance_by_event_and_start(event.id, occ_start)
          .await
          .map_err(map_repo_err)?;
        if let Some(instance) = override_instance {
          let shown = crate::calendar::projection::occurrence_event(&event, &instance);
          (
            event.id,
            Some(occ_start),
            event.id,
            shown.starts_at,
            shown.ends_at,
            shown.all_day,
            shown,
          )
        } else {
          (
            event.id,
            Some(occ_start),
            event.id,
            occ_start,
            occ_start + duration,
            event.all_day,
            event.clone(),
          )
        }
      }
    } else {
      (
        event.id,
        None,
        event.id,
        event.starts_at,
        event.ends_at,
        event.all_day,
        event.clone(),
      )
    };

    let existing = self
      .calendar_repo
      .resolve_protocol_external_ids(workspace_id, &[(link_event_id, None, link_occurrence_start)])
      .await
      .map_err(map_repo_err)?;
    if let Some(existing_external_id) = existing.get(&(link_event_id, link_occurrence_start)) {
      return Ok(CreatedEventProtocolResult {
        event,
        protocol_external_id: existing_external_id.clone(),
        folder_id: None,
      });
    }

    let master_id = link_event_id;
    let timezone = self
      .protocols
      .resolve_event_timezone(master_id, &effective_event, actor_id)
      .await;
    let facts = self
      .protocols
      .build_event_facts(
        workspace_id,
        actor_id,
        &effective_event,
        embed_event_id,
        link_occurrence_start,
        actual_starts_at,
        actual_ends_at,
        actual_all_day,
        timezone,
      )
      .await?;

    let created = self
      .protocols
      .create_for_event(CreateProtocolForEventCommand {
        actor_id,
        workspace_id,
        event: facts,
        template_source: cmd.template_source,
        locale: cmd.locale,
        title_override: cmd.title_override,
        title_pattern: None,
        folder_id: cmd.folder_id,
        new_folder_name: cmd.new_folder_name,
        extra_inputs: cmd.extra_inputs,
        reject_mandatory_inputs: false,
        allow_deprecated_revision: false,
        reserved_doc_id: None,
        link_event_id: Some(link_event_id),
        link_immediately: true,
      })
      .await?;

    Ok(CreatedEventProtocolResult {
      event,
      protocol_external_id: created.external_id,
      folder_id: created.folder_id,
    })
  }

  /// Create, update, or remove the recurring advance protocol schedule on an
  /// existing native recurring master event.
  #[instrument(skip(self, cmd), fields(%actor_id, %workspace_id, event_id = %cmd.event_id))]
  pub async fn configure_event_protocol_schedule(
    &self,
    actor_id: UserId,
    workspace_id: WorkspaceId,
    cmd: ConfigureEventProtocolScheduleCommand,
  ) -> AuthResult<CalendarEvent> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::CreateDoc,
      )
      .await?;

    let event = self
      .calendar_repo
      .get_calendar_event(cmd.event_id)
      .await
      .map_err(map_repo_err)?
      .ok_or_else(|| AuthError::NotFound("calendar event not found".to_string()))?;
    if event.workspace_id != Some(workspace_id) {
      return Err(AuthError::ActionForbidden);
    }
    if event.origin != CalendarEventOrigin::Native || event.recurrence_parent_id.is_some() {
      return Err(AuthError::InvalidInput(
        "protocol schedule requires a native recurring master event".to_string(),
      ));
    }

    match cmd.schedule {
      None => {
        self
          .calendar_repo
          .delete_calendar_protocol_schedule(event.id)
          .await
          .map_err(map_repo_err)?;
        Ok(event)
      }
      Some(sched) => {
        let timing = self
          .calendar_repo
          .get_calendar_timing(event.id)
          .await
          .map_err(map_repo_err)?;
        if timing.is_none() {
          return Err(AuthError::InvalidInput(
            "recurring advance protocol schedule requires a recurring event".to_string(),
          ));
        }
        validate_protocol_schedule_bounds(sched.lead_minutes, sched.title_pattern.as_deref())?;
        let (locale, _) = self
          .protocols
          .resolve_actor_locale_and_zone(actor_id, sched.locale.as_deref())
          .await?;
        let (existing_folder_id, requested_new_folder) = self
          .protocols
          .validate_folder_selection(workspace_id, sched.folder_id, sched.new_folder_name)
          .await?;
        let has_folder = existing_folder_id.is_some() || requested_new_folder.is_some();
        let resolved_source = self
          .protocols
          .validate_template_for_recurring(
            actor_id,
            workspace_id,
            &sched.template_source,
            &locale,
            has_folder,
            false,
          )
          .await?;
        let folder_id = self
          .protocols
          .resolve_or_create_folder(workspace_id, existing_folder_id, requested_new_folder, None)
          .await?;
        let config = CalendarProtocolScheduleConfig {
          lead_minutes: sched.lead_minutes,
          template_source: resolved_source,
          folder_id,
          locale,
          title_pattern: sched
            .title_pattern
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string),
        };
        self
          .calendar_repo
          .upsert_calendar_protocol_schedule(event.id, workspace_id, actor_id, &config, None)
          .await
          .map_err(map_repo_err)?;
        Ok(event)
      }
    }
  }

  /// Read the configured recurring advance protocol schedule for a native event
  /// after enforcing workspace read authorization and tenant ownership.
  #[instrument(skip(self), fields(%actor_id, %workspace_id, %event_id))]
  pub async fn get_protocol_schedule(
    &self,
    actor_id: UserId,
    workspace_id: WorkspaceId,
    event_id: CalendarEventId,
  ) -> AuthResult<Option<CalendarProtocolSchedule>> {
    self
      .permission
      .assert(
        &WorkspaceResource {
          user_id: actor_id,
          workspace_id,
        },
        WorkspaceAction::Read,
      )
      .await?;
    let Some(schedule) = self
      .calendar_repo
      .get_calendar_protocol_schedule(event_id)
      .await
      .map_err(map_repo_err)?
    else {
      return Ok(None);
    };
    if schedule.workspace_id != workspace_id {
      return Err(AuthError::ActionForbidden);
    }
    Ok(Some(schedule))
  }

  async fn check_existing_scheduled(
    &self,
    workspace_id: WorkspaceId,
    actor_id: UserId,
    reserved_event_id: CalendarEventId,
    fingerprint: &str,
    occurrence_start: Option<DateTime<Utc>>,
  ) -> AuthResult<Option<ScheduledMeetingResult>> {
    let Some(existing) = self
      .calendar_repo
      .get_calendar_event(reserved_event_id)
      .await
      .map_err(map_repo_err)?
    else {
      return Ok(None);
    };
    if existing.workspace_id != Some(workspace_id) {
      return Err(AuthError::ActionForbidden);
    }
    let meta = &existing.payload[SCHEDULE_META_PAYLOAD_KEY];
    let stored_actor = meta["actorId"].as_str().and_then(|s| Uuid::parse_str(s).ok());
    let stored_fp = meta["fingerprint"].as_str();
    if stored_actor != Some(actor_id) || stored_fp != Some(fingerprint) {
      return Err(AuthError::InvalidInput(
        "scheduleMeeting idempotencyKey already used with different parameters".to_string(),
      ));
    }
    let folder_id = meta["folderId"].as_str().map(str::to_string);
    let links = self
      .calendar_repo
      .resolve_protocol_external_ids(workspace_id, &[(existing.id, None, occurrence_start)])
      .await
      .map_err(map_repo_err)?;
    let protocol_external_id = links.get(&(existing.id, occurrence_start)).cloned();
    Ok(Some(ScheduledMeetingResult {
      event: existing,
      protocol_external_id,
      folder_id,
    }))
  }

  #[allow(clippy::too_many_arguments)]
  async fn build_precreate_event_facts(
    &self,
    workspace_id: WorkspaceId,
    actor_id: UserId,
    event_id: CalendarEventId,
    title: &str,
    starts_at: DateTime<Utc>,
    ends_at: DateTime<Utc>,
    all_day: bool,
    location: Option<String>,
    description_delta: Option<serde_json::Value>,
    all_members: bool,
    participants_input: Option<&[NativeParticipantInput]>,
    occurrence_start: Option<DateTime<Utc>>,
    timezone: String,
  ) -> AuthResult<MeetingProtocolEventFacts> {
    let actor = self.auth_store.get_user_by_id(actor_id).await?;
    let organizer_email = actor.as_ref().map(|u| u.email.trim().to_string()).unwrap_or_default();
    let organizer_name = actor
      .as_ref()
      .and_then(|u| u.name.as_deref())
      .map(str::trim)
      .filter(|s| !s.is_empty())
      .map(str::to_string)
      .unwrap_or_else(|| organizer_email.clone());

    let mut participants = Vec::new();
    let mut seen_users = BTreeSet::new();
    let mut seen_emails = BTreeSet::new();

    // Actor is always organizer when scheduling via the assistant.
    if !organizer_email.is_empty() {
      seen_users.insert(actor_id);
      seen_emails.insert(organizer_email.to_ascii_lowercase());
      participants.push(MeetingParticipantSnapshot {
        user_id: Some(actor_id),
        name: organizer_name.clone(),
        email: organizer_email.clone(),
        is_organizer: true,
      });
    }

    if let Some(entries) = participants_input {
      let member_ids: Vec<UserId> = entries.iter().filter_map(|p| p.user_id).collect();
      let resolved_members = if member_ids.is_empty() {
        HashMap::new()
      } else {
        let map = self
          .calendar_repo
          .resolve_active_workspace_members(workspace_id, &member_ids)
          .await
          .map_err(map_repo_err)?;
        for uid in &member_ids {
          if !map.contains_key(uid) {
            return Err(AuthError::ActionForbidden);
          }
        }
        map
      };
      for entry in entries {
        if let Some(uid) = entry.user_id {
          if !seen_users.insert(uid) {
            continue;
          }
          if let Some((email, name_opt)) = resolved_members.get(&uid) {
            let email = email.trim().to_string();
            seen_emails.insert(email.to_ascii_lowercase());
            let name = name_opt
              .as_deref()
              .map(str::trim)
              .filter(|s| !s.is_empty())
              .map(str::to_string)
              .unwrap_or_else(|| email.clone());
            participants.push(MeetingParticipantSnapshot {
              user_id: Some(uid),
              name,
              email,
              is_organizer: false,
            });
          }
        } else if let Some(email) = entry.email.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
          if !seen_emails.insert(email.to_ascii_lowercase()) {
            continue;
          }
          let name = entry
            .display_name
            .as_deref()
            .map(str::trim)
            .filter(|s| !s.is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| email.to_string());
          participants.push(MeetingParticipantSnapshot {
            user_id: None,
            name,
            email: email.to_string(),
            is_organizer: false,
          });
        }
      }
    }

    if all_members {
      for member in self.protocols.list_active_workspace_members_bounded(workspace_id).await {
        if !seen_users.insert(member.user.id) {
          continue;
        }
        let email = member.user.email.trim().to_string();
        if !email.is_empty() && !seen_emails.insert(email.to_ascii_lowercase()) {
          continue;
        }
        let name = member.user.name.trim().to_string();
        participants.push(MeetingParticipantSnapshot {
          user_id: Some(member.user.id),
          name: if name.is_empty() { email.clone() } else { name },
          email,
          is_organizer: false,
        });
      }
    }

    Ok(MeetingProtocolEventFacts {
      event_id,
      occurrence_start,
      title: title.to_string(),
      starts_at,
      ends_at,
      all_day,
      location: NativeEventService::normalize_location(location)?,
      description_delta,
      timezone,
      organizer_name,
      organizer_email,
      participants,
    })
  }
}

fn validate_protocol_locale(raw: &str) -> AuthResult<String> {
  let trimmed = raw.trim();
  let len = trimmed.chars().count();
  if !(2..=32).contains(&len) || trimmed.chars().any(char::is_control) {
    return Err(AuthError::InvalidInput(
      "protocol locale must be 2..=32 printable characters".to_string(),
    ));
  }
  Ok(trimmed.to_string())
}

fn validate_protocol_schedule_bounds(lead_minutes: i32, title_pattern: Option<&str>) -> AuthResult<()> {
  if !(0..=MAX_PROTOCOL_LEAD_MINUTES).contains(&lead_minutes) {
    return Err(AuthError::InvalidInput(format!(
      "protocol leadMinutes must be within 0..={MAX_PROTOCOL_LEAD_MINUTES}"
    )));
  }
  if let Some(pattern) = title_pattern
    && pattern.len() > MAX_PROTOCOL_TITLE_BYTES
  {
    return Err(AuthError::InvalidInput(format!(
      "protocol titlePattern must be at most {MAX_PROTOCOL_TITLE_BYTES} bytes"
    )));
  }
  Ok(())
}

fn schedule_meeting_fingerprint(cmd: &ScheduleMeetingCommand) -> String {
  let payload = serde_json::json!({
    "title": cmd.title.trim(),
    "startsAt": cmd.starts_at.to_rfc3339(),
    "endsAt": cmd.ends_at.to_rfc3339(),
    "allDay": cmd.all_day,
    "location": cmd.location.as_deref().map(str::trim),
    "tagId": cmd.tag_id,
    "descriptionDelta": cmd.description_delta,
    "allMembers": cmd.all_members,
    "participants": cmd.participants.as_ref().map(|list| list.iter().map(|p| serde_json::json!([p.user_id, p.email, p.display_name])).collect::<Vec<_>>()),
    "recurrence": cmd.recurrence,
    "reminders": cmd.reminders.as_ref().map(|list| list.iter().map(|r| serde_json::json!([r.minutes_before, r.channel])).collect::<Vec<_>>()),
    "protocol": cmd.protocol.as_ref().map(|p| serde_json::json!({
      "source": p.template_source,
      "titleOverride": p.title_override,
      "folderId": p.folder_id,
      "newFolderName": p.new_folder_name,
      "locale": p.locale,
      "extraInputs": p.extra_inputs,
      "sharedSeriesProtocol": p.shared_series_protocol,
    })),
    "protocolSchedule": cmd.protocol_schedule.as_ref().map(|s| serde_json::json!({
      "leadMinutes": s.lead_minutes,
      "source": s.template_source,
      "folderId": s.folder_id,
      "newFolderName": s.new_folder_name,
      "locale": s.locale,
      "titlePattern": s.title_pattern,
    })),
  });
  hex::encode(Sha256::digest(serde_json::to_vec(&payload).unwrap_or_default()))
}

fn map_repo_err(error: RepositoryError) -> AuthError {
  match error {
    RepositoryError::NotFound(entity) => AuthError::NotFound(entity.to_string()),
    RepositoryError::Validation(msg) if msg == "participant_not_member" => AuthError::ActionForbidden,
    RepositoryError::Validation(msg) => AuthError::InvalidInput(msg),
    RepositoryError::Conflict(msg) => AuthError::InvalidInput(format!("conflict: {msg}")),
    RepositoryError::Storage(msg) => AuthError::Storage(msg),
  }
}

fn map_template_error(error: DocumentTemplateError) -> AuthError {
  match error {
    DocumentTemplateError::Forbidden => AuthError::ActionForbidden,
    DocumentTemplateError::NotFound | DocumentTemplateError::DestinationNotFound => {
      AuthError::NotFound(error.to_string())
    }
    DocumentTemplateError::InvalidVariables
    | DocumentTemplateError::UnresolvedVariables
    | DocumentTemplateError::InvalidDocumentKey
    | DocumentTemplateError::EmptyField
    | DocumentTemplateError::DestinationAmbiguous => AuthError::InvalidInput(error.to_string()),
    other => AuthError::Storage(other.to_string()),
  }
}

fn map_auth_to_automation_err(error: AuthError) -> WorkspaceAutomationServiceError {
  match error {
    AuthError::ActionForbidden => WorkspaceAutomationServiceError::new(ERR_AUTOMATION_FORBIDDEN, error.to_string()),
    AuthError::NotFound(msg) => WorkspaceAutomationServiceError::new(ERR_AUTOMATION_NOT_FOUND, msg),
    AuthError::InvalidInput(msg) => WorkspaceAutomationServiceError::new(ERR_AUTOMATION_ACTION_INVALID, msg),
    other => WorkspaceAutomationServiceError::new(ERR_AUTOMATION_RUN_FAILED, other.to_string()),
  }
}

/// Extract plain text from a calendar event's `description_delta` JSON value
/// (Quill/Yjs delta ops array, `{ ops }`, `{ delta }`, `{ text }`, or plain
/// string) for `{{meeting.notes}}`.
pub fn extract_plain_text_from_description_delta(delta: Option<&serde_json::Value>) -> String {
  let Some(value) = delta else {
    return String::new();
  };
  if let Some(s) = value.as_str() {
    return s.trim().to_string();
  }
  if let Some(s) = value.get("text").and_then(|v| v.as_str()) {
    return s.trim().to_string();
  }
  let ops = value
    .as_array()
    .or_else(|| value.get("ops").and_then(|v| v.as_array()))
    .or_else(|| value.get("delta").and_then(|v| v.as_array()));
  let Some(ops) = ops else {
    return String::new();
  };
  let mut out = String::new();
  for op in ops {
    if let Some(insert) = op.get("insert").and_then(|v| v.as_str()) {
      out.push_str(insert);
    }
  }
  out.trim().to_string()
}

fn primary_language(locale: &str) -> String {
  locale
    .trim()
    .split(['-', '_'])
    .next()
    .unwrap_or("en")
    .to_ascii_lowercase()
}

fn localized_weekday(lang: &str, weekday: Weekday) -> &'static str {
  match (lang, weekday) {
    ("de", Weekday::Mon) => "Montag",
    ("de", Weekday::Tue) => "Dienstag",
    ("de", Weekday::Wed) => "Mittwoch",
    ("de", Weekday::Thu) => "Donnerstag",
    ("de", Weekday::Fri) => "Freitag",
    ("de", Weekday::Sat) => "Samstag",
    ("de", Weekday::Sun) => "Sonntag",
    ("fr", Weekday::Mon) => "lundi",
    ("fr", Weekday::Tue) => "mardi",
    ("fr", Weekday::Wed) => "mercredi",
    ("fr", Weekday::Thu) => "jeudi",
    ("fr", Weekday::Fri) => "vendredi",
    ("fr", Weekday::Sat) => "samedi",
    ("fr", Weekday::Sun) => "dimanche",
    ("es", Weekday::Mon) => "lunes",
    ("es", Weekday::Tue) => "martes",
    ("es", Weekday::Wed) => "miércoles",
    ("es", Weekday::Thu) => "jueves",
    ("es", Weekday::Fri) => "viernes",
    ("es", Weekday::Sat) => "sábado",
    ("es", Weekday::Sun) => "domingo",
    (_, Weekday::Mon) => "Monday",
    (_, Weekday::Tue) => "Tuesday",
    (_, Weekday::Wed) => "Wednesday",
    (_, Weekday::Thu) => "Thursday",
    (_, Weekday::Fri) => "Friday",
    (_, Weekday::Sat) => "Saturday",
    (_, Weekday::Sun) => "Sunday",
  }
}

fn localized_month(lang: &str, month: u32) -> &'static str {
  match (lang, month) {
    ("de", 1) => "Januar",
    ("de", 2) => "Februar",
    ("de", 3) => "März",
    ("de", 4) => "April",
    ("de", 5) => "Mai",
    ("de", 6) => "Juni",
    ("de", 7) => "Juli",
    ("de", 8) => "August",
    ("de", 9) => "September",
    ("de", 10) => "Oktober",
    ("de", 11) => "November",
    ("de", 12) => "Dezember",
    ("fr", 1) => "janvier",
    ("fr", 2) => "février",
    ("fr", 3) => "mars",
    ("fr", 4) => "avril",
    ("fr", 5) => "mai",
    ("fr", 6) => "juin",
    ("fr", 7) => "juillet",
    ("fr", 8) => "août",
    ("fr", 9) => "septembre",
    ("fr", 10) => "octobre",
    ("fr", 11) => "novembre",
    ("fr", 12) => "décembre",
    ("es", 1) => "enero",
    ("es", 2) => "febrero",
    ("es", 3) => "marzo",
    ("es", 4) => "abril",
    ("es", 5) => "mayo",
    ("es", 6) => "junio",
    ("es", 7) => "julio",
    ("es", 8) => "agosto",
    ("es", 9) => "septiembre",
    ("es", 10) => "octubre",
    ("es", 11) => "noviembre",
    ("es", 12) => "diciembre",
    (_, 1) => "January",
    (_, 2) => "February",
    (_, 3) => "March",
    (_, 4) => "April",
    (_, 5) => "May",
    (_, 6) => "June",
    (_, 7) => "July",
    (_, 8) => "August",
    (_, 9) => "September",
    (_, 10) => "October",
    (_, 11) => "November",
    (_, _) => "December",
  }
}

fn localized_role(lang: &str, is_organizer: bool) -> &'static str {
  match (lang, is_organizer) {
    ("de", true) => "Organisation",
    ("de", false) => "Teilnehmende",
    ("fr", true) => "Organisateur",
    ("fr", false) => "Participant",
    ("es", true) => "Organizador",
    ("es", false) => "Participante",
    (_, true) => "Organizer",
    (_, false) => "Participant",
  }
}

fn format_localized_duration(lang: &str, all_day: bool, minutes: i64) -> String {
  if all_day {
    return match lang {
      "de" => "Ganztägig".to_string(),
      "fr" => "Toute la journée".to_string(),
      "es" => "Todo el día".to_string(),
      _ => "All day".to_string(),
    };
  }
  let mins = minutes.max(0);
  let hours = mins / 60;
  let rem = mins % 60;
  match (lang, hours, rem) {
    ("de", 0, m) => format!("{m} Min."),
    ("de", h, 0) => format!("{h} Std."),
    ("de", h, m) => format!("{h} Std. {m} Min."),
    ("fr", 0, m) => format!("{m} min"),
    ("fr", h, 0) => format!("{h} h"),
    ("fr", h, m) => format!("{h} h {m} min"),
    ("es", 0, m) => format!("{m} min"),
    ("es", h, 0) => format!("{h} h"),
    ("es", h, m) => format!("{h} h {m} min"),
    (_, 0, m) => format!("{m} min"),
    (_, h, 0) => format!("{h} h"),
    (_, h, m) => format!("{h} h {m} min"),
  }
}

/// Build all 13 `meeting.*` template variables plus `meeting.participants`
/// records from authoritative event facts.
pub fn build_meeting_template_variables(
  event: &MeetingProtocolEventFacts,
  locale: &str,
  timezone: &str,
) -> (
  HashMap<String, DocumentTemplateVariable>,
  HashMap<String, String>,
  String,
) {
  let lang = primary_language(locale);
  let tz: IanaZone = timezone.parse().unwrap_or(IanaZone::UTC);
  let local_start = event.starts_at.with_timezone(&tz);
  let local_end = event.ends_at.with_timezone(&tz);

  let iso_date = format!(
    "{:04}-{:02}-{:02}",
    local_start.year(),
    local_start.month(),
    local_start.day()
  );
  let short_date = match lang.as_str() {
    "de" => format!(
      "{:02}.{:02}.{:04}",
      local_start.day(),
      local_start.month(),
      local_start.year()
    ),
    "fr" | "es" => format!(
      "{:02}/{:02}/{:04}",
      local_start.day(),
      local_start.month(),
      local_start.year()
    ),
    _ => iso_date.clone(),
  };
  let weekday = localized_weekday(&lang, local_start.weekday()).to_string();
  let month_name = localized_month(&lang, local_start.month());
  let date_long = match lang.as_str() {
    "de" => format!("{weekday}, {}. {month_name} {}", local_start.day(), local_start.year()),
    "fr" => format!("{weekday} {} {month_name} {}", local_start.day(), local_start.year()),
    "es" => format!(
      "{weekday}, {} de {month_name} de {}",
      local_start.day(),
      local_start.year()
    ),
    _ => format!("{weekday}, {month_name} {}, {}", local_start.day(), local_start.year()),
  };
  let (start_time, end_time, time_range) = if event.all_day {
    let label = format_localized_duration(&lang, true, 0);
    (String::new(), String::new(), label)
  } else {
    let st = format!("{:02}:{:02}", local_start.hour(), local_start.minute());
    let et = format!("{:02}:{:02}", local_end.hour(), local_end.minute());
    let range = format!("{st}–{et}");
    (st, et, range)
  };
  let duration_mins = (event.ends_at - event.starts_at).num_minutes();
  let duration = format_localized_duration(&lang, event.all_day, duration_mins);
  let notes = extract_plain_text_from_description_delta(event.description_delta.as_ref());

  let participant_records: Vec<HashMap<String, String>> = event
    .participants
    .iter()
    .map(|p| {
      HashMap::from([
        ("name".to_string(), p.name.clone()),
        ("email".to_string(), p.email.clone()),
        ("role".to_string(), localized_role(&lang, p.is_organizer).to_string()),
      ])
    })
    .collect();
  let participants_summary = event
    .participants
    .iter()
    .filter_map(|p| {
      let label = if !p.name.trim().is_empty() {
        p.name.trim()
      } else {
        p.email.trim()
      };
      (!label.is_empty()).then_some(label)
    })
    .collect::<Vec<_>>()
    .join(", ");

  let mut scalars = HashMap::new();
  scalars.insert("meeting.title".to_string(), event.title.clone());
  scalars.insert("meeting.date".to_string(), short_date.clone());
  scalars.insert("meeting.date_long".to_string(), date_long);
  scalars.insert("meeting.weekday".to_string(), weekday);
  scalars.insert("meeting.start_time".to_string(), start_time);
  scalars.insert("meeting.end_time".to_string(), end_time);
  scalars.insert("meeting.time_range".to_string(), time_range);
  scalars.insert("meeting.duration".to_string(), duration);
  scalars.insert(
    "meeting.location".to_string(),
    event.location.clone().unwrap_or_default(),
  );
  scalars.insert("meeting.organizer.name".to_string(), event.organizer_name.clone());
  scalars.insert("meeting.organizer.email".to_string(), event.organizer_email.clone());
  scalars.insert("meeting.participants".to_string(), participants_summary);
  scalars.insert("meeting.notes".to_string(), notes);

  let mut variables: HashMap<String, DocumentTemplateVariable> = scalars
    .iter()
    .filter(|(k, _)| k.as_str() != "meeting.participants")
    .map(|(k, v)| (k.clone(), DocumentTemplateVariable::String(v.clone())))
    .collect();
  variables.insert(
    "meeting.participants".to_string(),
    DocumentTemplateVariable::Records(participant_records),
  );
  (variables, scalars, short_date)
}

fn resolve_protocol_title(
  locale: &str,
  meeting_title: &str,
  formatted_date: &str,
  title_override: Option<&str>,
  title_pattern: Option<&str>,
  meeting_scalars: &HashMap<String, String>,
) -> AuthResult<String> {
  if let Some(raw) = title_override.map(str::trim).filter(|s| !s.is_empty()) {
    if raw.len() > MAX_PROTOCOL_TITLE_BYTES {
      return Err(AuthError::InvalidInput(format!(
        "protocol title exceeds {MAX_PROTOCOL_TITLE_BYTES} bytes"
      )));
    }
    return Ok(raw.to_string());
  }
  if let Some(pattern) = title_pattern.map(str::trim).filter(|s| !s.is_empty()) {
    let mut pattern_vars = meeting_scalars.clone();
    pattern_vars
      .entry("title".to_string())
      .or_insert_with(|| meeting_title.to_string());
    pattern_vars
      .entry("date".to_string())
      .or_insert_with(|| formatted_date.to_string());
    let rendered = substitute_title_pattern_once(pattern, &pattern_vars);
    let trimmed = rendered.trim();
    if !trimmed.is_empty() {
      return Ok(trimmed.chars().take(1024).collect());
    }
  }
  Ok(format_protocol_title(locale, meeting_title, formatted_date))
}

/// Single-pass `{{meeting.*}}` placeholder substitution for `title_pattern`
/// (prevents double-expanding brace-bearing meeting titles).
fn substitute_title_pattern_once(pattern: &str, values: &HashMap<String, String>) -> String {
  let mut out = String::with_capacity(pattern.len());
  let mut rest = pattern;
  while let Some(open) = rest.find("{{") {
    out.push_str(&rest[..open]);
    let after_open = &rest[open + 2..];
    if let Some(close) = after_open.find("}}") {
      let key = after_open[..close].trim();
      if let Some(replacement) = values.get(key) {
        out.push_str(replacement);
      } else {
        out.push_str("{{");
        out.push_str(&after_open[..close]);
        out.push_str("}}");
      }
      rest = &after_open[close + 2..];
    } else {
      out.push_str(&rest[open..]);
      return out;
    }
  }
  out.push_str(rest);
  out
}

/// Glirulus native action bridge: wraps `MeetingProtocolService` for
/// `workspace_automation::calendar_protocol::execute`.
pub async fn run_calendar_protocol_automation(
  repo: &Arc<dyn WorkspaceAutomationRepository>,
  protocols: &MeetingProtocolService,
  invocation: crate::workspace_automation::runtime::AutomationEffectInvocation,
  run: &myoxus_domain::workspace_automation::WorkspaceAutomationRun,
) -> Result<crate::workspace_automation::runtime::AutomationEffectResult, WorkspaceAutomationServiceError> {
  let accepted = run
    .accepted
    .as_ref()
    .ok_or_else(crate::workspace_automation::runtime::unavailable)?;
  let protocol = crate::workspace_automation::calendar_protocol::validate(accepted)?;
  if invocation.node_key != "action:0" || invocation.effect_key != "apply" {
    return Err(crate::workspace_automation::runtime::unavailable());
  }
  let receipt = repo
    .reserve_effect(
      run.id,
      &invocation.node_key,
      &invocation.effect_key,
      &invocation.input_fingerprint,
      invocation.claim,
      None,
    )
    .await?;
  if receipt.reserved_id != protocol.doc_id {
    return Err(crate::workspace_automation::runtime::unavailable());
  }
  // A committed ACK wins even if the protocol document was subsequently trashed
  // or deleted: never recreate a deleted meeting protocol.
  if let Some(result) = receipt.result_json {
    return Ok(crate::workspace_automation::runtime::AutomationEffectResult {
      action_id: receipt.action_id,
      result,
    });
  }
  let fence = AutomationEffectFence {
    run_id: run.id,
    action_id: receipt.action_id,
    claim: invocation.claim,
  };
  let _ = protocols.execute_automation_protocol(accepted, protocol, fence).await?;
  let committed = repo
    .get_effect(run.id, "action:0", "apply")
    .await?
    .and_then(|receipt| receipt.result_json)
    .ok_or_else(crate::workspace_automation::runtime::unavailable)?;
  Ok(crate::workspace_automation::runtime::AutomationEffectResult {
    action_id: receipt.action_id,
    result: committed,
  })
}
