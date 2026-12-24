// SPDX-License-Identifier: AGPL-3.0-or-later
//! Background worker `JobHandler` implementations extracted from `bin/server.rs`.

pub mod audit_siem;
pub mod calendar;
pub mod copilot;
pub mod database_enqueuer;
pub mod doc;
pub mod git_sync;
pub mod indexer;
pub mod nightly;
pub mod notification;
pub mod template_registry;
pub mod workspace;

pub use audit_siem::{AUDIT_SIEM_QUEUE, AuditSiemQueueHandler};
pub use calendar::{CalDavSyncQueueHandler, CalendarQueueHandler, GoogleCalendarSyncQueueHandler};
pub use copilot::CopilotQueueHandler;
pub use database_enqueuer::RedisDatabaseJobEnqueuer;
pub use doc::DocQueueHandler;
pub use git_sync::GitSyncQueueHandler;
pub use indexer::IndexerQueueHandler;
pub use nightly::NightlyQueueHandler;
pub use notification::NotificationQueueHandler;
pub use template_registry::TemplateRegistryQueueHandler;
pub use workspace::WorkspaceQueueHandler;
