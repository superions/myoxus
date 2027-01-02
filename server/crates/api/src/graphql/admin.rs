//! GraphQL resolvers for admin-only workspace, user, configuration, template,
//! branding, PDF, audit, and organization management.
//!
//! Exposes [`AdminRoot`] as a sub-root resolver nested under the main query
//! and mutation roots (accessed via `{ admin { ... } }`), composed from focused
//! domain sub-roots via `#[derive(async_graphql::MergedObject)]` to preserve
//! the exact flat `admin { ... }` wire GraphQL contract without monolithic
//! macro expansion pressure.

use async_graphql::MergedObject;

mod audit;
mod config_ops;
mod doc_metadata;
mod helpers;
mod logging;
mod organization;
mod queues_metrics;
mod saml;
mod scim;
mod shared_links;
mod storage_gc;
mod templates;
mod types;
mod users;
mod workspaces;

#[cfg(test)]
mod tests;

pub(crate) use helpers::resolve_audit_actor;
pub use saml::*;
pub use scim::*;
pub use storage_gc::*;
pub use types::*;

// ─── Balanced 2-Level MergedObject Composition for AdminRoot ──────────────────
// Each sub-bundle stays narrow so Send-check recursion and LLVM CGU codegen
// remain bounded while emitting the exact flat `type AdminRoot` GraphQL schema.

#[derive(MergedObject, Default)]
struct AdminBrandingRoot(
  crate::graphql::branding::BrandingAdminQueryRoot,
  crate::graphql::branding::BrandingAdminMutationRoot,
);

#[derive(MergedObject, Default)]
struct AdminPdfLibraryRoot(
  crate::graphql::pdf_font::PdfFontQueryRoot,
  crate::graphql::pdf_font::PdfFontMutationRoot,
  crate::graphql::pdf_icc::PdfIccQueryRoot,
  crate::graphql::pdf_icc::PdfIccMutationRoot,
);

#[derive(MergedObject, Default)]
struct AdminPdfTemplatesRoot(
  crate::graphql::pdf_template_admin::PdfTemplateAdminQueryRoot,
  crate::graphql::pdf_template_admin::PdfTemplateAdminMutationRoot,
  crate::graphql::pdf_workspace::PdfWorkspaceAdminQueryRoot,
  crate::graphql::pdf_workspace::PdfWorkspaceAdminMutationRoot,
  crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminQueryRoot,
  crate::graphql::pdf_workspace::PdfWorkspaceBrandAdminMutationRoot,
);

#[derive(MergedObject, Default)]
struct AdminOrganizationBundleRoot(
  organization::AdminOrganizationRoot,
  crate::graphql::organization::OrganizationMutationRoot,
  crate::graphql::organization::OrganizationImportExportRoot,
);

#[derive(MergedObject, Default)]
struct AdminCoreOperationsRoot(
  audit::AdminAuditRoot,
  doc_metadata::AdminDocMetadataRoot,
  templates::AdminTemplatesRoot,
  queues_metrics::AdminOpsRoot,
);

// Composed admin GraphQL root (internal comment kept non-doc so SDL emits no
// extra description on `type AdminRoot`).
#[derive(MergedObject, Default)]
pub struct AdminRoot(
  AdminBrandingRoot,
  AdminPdfLibraryRoot,
  AdminPdfTemplatesRoot,
  AdminOrganizationBundleRoot,
  AdminCoreOperationsRoot,
  users::AdminUsersRoot,
  workspaces::AdminWorkspacesRoot,
  config_ops::AdminConfigRoot,
);
