// SPDX-License-Identifier: AGPL-3.0-or-later
//! Unified integration test entry point for `myoxus-infrastructure`.
//!
//! All PostgreSQL/Redis/Git/PDF/domain integration test modules live in this
//! single Cargo test binary (`autotests = false` in `Cargo.toml`) so Cargo
//! links 1 binary instead of 35. Keep `storage_minio.rs` as its own separate
//! S3-only test target.
//!
//! When adding a new test file under `tests/`, declare it here.

#![allow(
  clippy::await_holding_lock,
  clippy::doc_overindented_list_items,
  clippy::type_complexity,
  dead_code,
  unused_imports
)]

#[path = "support/git_https_fixture.rs"]
mod git_https_fixture;

mod analytics_test;
mod auth_store_runtime_parity;
mod calendar_domain_model_test;
mod comment_repository_test;
mod copilot_repository_test;
mod database_delete_test;
mod database_document_references_test;
mod database_row_reminders_test;
mod doc_history_test;
mod doc_persistence;
mod doc_stream_consistency;
mod doc_stress_test;
mod document_graph_repository_test;
mod document_metadata_cutover;
mod document_metadata_policy_repos;
mod document_version_repos;
mod failure_drills_test;
mod git_sync_integration_test;
mod gitlab_token_rotation_test;
mod invite_persistence_test;
mod load_profile_test;
mod migration_baseline;
mod migrations_idempotent;
mod notification_repository_test;
mod organization_repos_test;
mod organization_schema_test;
mod organization_unit_lifecycle_test;
mod outbox_repository_test;
mod pdf_export_v2_repos;
mod pdf_template_engine_migration;
mod pdf_template_registry;
mod pdf_template_seeding;
mod pdfa_verapdf_live;
mod search_repository_fts_test;
mod theme_branding_model;
mod workspace_import;
mod workspace_persistence;
