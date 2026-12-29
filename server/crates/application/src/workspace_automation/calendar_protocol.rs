// SPDX-License-Identifier: AGPL-3.0-or-later
//! Private Glirulus 2.1.0 stage for recurring advance meeting protocol creation
//! (MSA10-05). Exact twin of `recurring_task.rs`; never offered as a Rule action.

use super::{runtime::*, *};
use myoxus_domain::workspace_automation::*;

pub const CAPABILITY: &str = "calendarProtocol";

pub fn policy() -> AutomationExecutionPolicy {
  AutomationExecutionPolicy {
    max_actions_per_run: 1,
    max_retry_attempts: 5,
    webhook_timeout_seconds: 60,
  }
}

pub fn definition() -> RuntimeResult<AcceptedAutomationDefinition> {
  definition_with_policy(policy())
}

fn definition_with_policy(policy: AutomationExecutionPolicy) -> RuntimeResult<AcceptedAutomationDefinition> {
  let mut definition = AcceptedAutomationDefinition {
    format_version: 1,
    runtime_schema_version: 1,
    policy,
    hash: String::new(),
    capability_versions: [(CAPABILITY.to_owned(), 1)].into(),
    actions: Vec::new(),
    workflow: None,
  };
  definition.hash = definition_hash(&definition)?;
  Ok(definition)
}

pub fn validate(run: &AcceptedAutomationRun) -> RuntimeResult<&AcceptedCalendarProtocol> {
  let protocol = run.calendar_protocol.as_ref().ok_or_else(unavailable)?;
  let source_valid = match protocol.template_source_kind.as_str() {
    "registry_revision" => protocol.template_revision_id.is_some() && protocol.template_doc_id.is_none(),
    "workspace_doc" => protocol.template_doc_id.is_some() && protocol.template_revision_id.is_none(),
    _ => false,
  };
  if run.automation_id.is_some()
    || run.trigger.is_some()
    || run.actor_id.is_none()
    || run.recurring_task.is_some()
    || run.workspace_setup.is_some()
    || run.confirmed_request.is_some()
    || run.document_review.is_some()
    || run.task_handover.is_some()
    || run.task_maintenance.is_some()
    || run.personal_rule.is_some()
    || !source_valid
    || protocol.scheduling_generation < 1
    || protocol.locale.trim().is_empty()
    || protocol.actual_ends_at < protocol.actual_starts_at
    || protocol.occurrence_id
      != myoxus_domain::scheduling::calendar_protocol_occurrence_id(protocol.definition_id, protocol.original_key)
    || protocol.doc_id != myoxus_domain::scheduling::calendar_protocol_doc_id(protocol.occurrence_id)
    || run.definition.policy.max_actions_per_run != 1
    || definition_with_policy(run.definition.policy.clone())?.hash != run.definition.hash
  {
    return Err(unavailable());
  }
  Ok(protocol)
}

pub async fn execute(
  repo: &Arc<dyn WorkspaceAutomationRepository>,
  protocols: &crate::calendar::protocol::MeetingProtocolService,
  invocation: AutomationEffectInvocation,
  run: &WorkspaceAutomationRun,
) -> WorkspaceAutomationResult<AutomationEffectResult> {
  crate::calendar::protocol::run_calendar_protocol_automation(repo, protocols, invocation, run).await
}
