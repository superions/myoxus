// SPDX-License-Identifier: AGPL-3.0-or-later
//! Git Sync application layer.
//!
//! Provides transport-agnostic business logic for bidirectional synchronization
//! between Myoxus workspaces and external Git repositories.
//!
//! ## Modules
//!
//! - [`backend`] — Port trait for Git repository operations (clone, fetch, commit, push)
//! - [`bootstrap`] — Authoritative outbound bootstrap planning and verification
//! - [`classification`] — Single-pass working-tree file classification (Markdown, Office, `binary_document`, `FilePipeline`)
//! - [`coordination`] — Cross-profile repository/branch ownership and scope guards
//! - [`doc_reconcile_plan`] — Pure document + structural reconciliation planning
//! - [`export`] — Workspace documents to Git files (frontmatter, slugs, paths, manifest)
//! - [`extract_metadata`] — Pending Git metadata handoff for Workspace Extract
//! - [`file_reconcile`] — 3-way reconciliation for `FilePipeline` assets/blobs
//! - [`finalization`] — Validated pre-commit finalization drafts and post-push plans
//! - [`format_codec`] — Pure canonical Myoxus content hashing (`M_L`), default extensions, and bounded scrubbed diagnostics
//! - [`git_token_rotation`] — Automatic GitLab project-token self-rotation
//! - [`hierarchy`] — Bidirectional Organizer folder tree & dual-baseline path mapping
//! - [`import`] — Git Markdown parsing, frontmatter extraction, and quarantining
//! - [`lifecycle`] — Shared profile create/update/delete/probe service and policy checks
//! - [`overview`] — Derived workspace/folder `README.md` overview projection
//! - [`projection`] — Deterministic content/structure hashing for change detection
//! - [`reconcile`] — Dual-baseline `(content x structure)` 3-way reconciliation matrix
//! - [`reconciliation`] — Database repair against authenticated remote repository truth
//! - [`remote_commit`] — Guarded Git commit, push, rebase replay, and remote-OID verification
//! - [`webhook`] — Signed Git push webhook verification and deduplication

pub mod backend;
pub mod bootstrap;
pub mod classification;
pub mod coordination;
pub mod doc_reconcile_plan;
pub mod export;
pub mod extract_metadata;
pub mod file_reconcile;
pub mod finalization;
pub mod format_codec;
pub mod git_token_rotation;
pub mod hierarchy;
pub mod import;
pub mod lifecycle;
pub mod overview;
pub mod projection;
pub mod reconcile;
pub mod reconciliation;
pub mod remote_commit;
pub mod webhook;

pub use backend::{
  ChangeType, ChangedFile, GitAuth, GitError, GitOperationGuard, GitRemoteProbe, GitRepositoryIdentity,
  GitRepositoryPort, HttpsCertificatePolicy, SshHostKeyPolicy, allows_https_credential_target,
};
pub use coordination::{
  GitSyncCoordinationError, GitSyncNativeOwnership, GitSyncRepositoryCoordination, GitSyncRepositoryGuard,
  GitSyncRepositoryScope,
};
pub use doc_reconcile_plan::DocReconcilePlan;
pub use export::ExportFrontmatter;
pub use file_reconcile::{FileReconcileAction, GitFileEntry};
pub use git_token_rotation::{
  GitTokenCredential, GitTokenCredentialCodec, GitTokenRotationAdmission, GitTokenRotationAttempt,
  GitTokenRotationCodecError, GitTokenRotationConfiguration, GitTokenRotationError, GitTokenRotationProvider,
  GitTokenRotationProviderError, GitTokenRotationProviderFailureKind, GitTokenRotationProviderKind,
  GitTokenRotationProviderRequest, GitTokenRotationProviderResult, GitTokenRotationService, GitTokenRotationState,
  GitTokenRotationStatus, GitTokenRotationStore, GitTokenRotationStoreError,
};
pub use import::{ImportClassification, ImportedDoc};
pub use lifecycle::{
  CreateGitSyncProfile, EncryptedGitCredential, GitConnectionErrorClass, GitConnectionFailure, GitSyncDeleteImpact,
  GitSyncLifecycleError, GitSyncLifecyclePolicy, GitSyncLifecycleService, GitSyncLifecycleStore,
  GitSyncLifecycleStoreError, GitSyncProfilePatch, UpdateGitSyncProfile, validate_repository_url,
};
pub use reconcile::ReconcileAction;
pub use reconciliation::{
  GitSyncBindingAdoption, GitSyncReconciliationCounts, GitSyncReconciliationDocumentIdentity,
  GitSyncReconciliationError, GitSyncReconciliationInventory, GitSyncReconciliationPlan, GitSyncReconciliationReport,
  GitSyncReconciliationService, GitSyncReconciliationStore, GitSyncReconciliationStoreError,
  GitSyncUnresolvedRemoteDocument, ReconciledNonMarkdownState, ReconciliationDocument,
};
pub use webhook::{
  GitSyncWebhookDelivery, GitSyncWebhookDeliveryAdmission, GitSyncWebhookStore, GitSyncWebhookStoreError,
};
