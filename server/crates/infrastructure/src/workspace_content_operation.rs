// SPDX-License-Identifier: AGPL-3.0-or-later
//! PostgreSQL persistence for cross-workspace content operations.
//!
//! The repository persists bounded metadata and opaque staging references. It
//! never stores raw document, database, or blob payloads and never treats a
//! process-local instance id as state-machine authority.

mod authorization;
mod copy_publication;
mod extract;
mod git_handoff;
mod git_undo;
mod graph_source;
mod link_publication;
mod move_publication;
pub(crate) mod operation_control;
mod redirect;

pub use authorization::PgWorkspaceContentAuthorizationSource;
pub use copy_publication::PgWorkspaceContentCopyPublicationRepository;
pub use graph_source::PgWorkspaceContentGraphSource;
pub use move_publication::PgWorkspaceContentMovePublicationRepository;
pub use operation_control::PgWorkspaceContentOperationRepository;
pub use redirect::PgWorkspaceContentRedirectRepository;

pub(crate) use move_publication::{MOVE_DATABASE_OWNERSHIP_TABLES, move_conflict};
pub(crate) use operation_control::{publication_database_error, publication_failure};
pub(crate) use redirect::resolve_document_reference_in_tx;
