// SPDX-License-Identifier: AGPL-3.0-or-later
//! Server runtime worker handlers, outbox processor, git-sync dispatcher, and LLM registry.

pub mod git_sync_dispatcher;
pub mod llm_registry;
pub mod outbox;
pub mod workers;

pub use git_sync_dispatcher::{parse_git_sync_direction, run_git_sync_pending_dispatcher};
pub use llm_registry::build_llm_provider_registry;
pub use outbox::{run_outbox_processor, run_workspace_content_queue_reconciler};
pub use workers::{
  AUDIT_SIEM_QUEUE, AuditSiemQueueHandler, CalDavSyncQueueHandler, CalendarQueueHandler, CopilotQueueHandler,
  DocQueueHandler, GitSyncQueueHandler, GoogleCalendarSyncQueueHandler, IndexerQueueHandler, NightlyQueueHandler,
  NotificationQueueHandler, RedisDatabaseJobEnqueuer, TemplateRegistryQueueHandler, WorkspaceQueueHandler,
};
