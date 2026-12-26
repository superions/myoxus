// SPDX-License-Identifier: AGPL-3.0-or-later
//! Single SQL predicate owner for [`DocumentInventoryScope`].
//!
//! Every server inventory consumer (GraphQL, RPC, Document Graph, Obsidian
//! export, Copilot embeddings, FTS/hybrid search, metadata index, page
//! projection, and user Trash) composes its `WHERE` clause from this module
//! instead of repeating ad-hoc `is_workspace_root`, `db$%`, `userdata$%`, or
//! `document_template_state` filters.

use myoxus_domain::entities::DocumentInventoryScope;

/// SQL predicate requiring at least one persisted CRDT payload row in
/// `doc_snapshots` or `doc_updates` (unqualified `docs` table).
///
/// Used by loadable document listings (`list_docs_in_workspace`,
/// `list_content_docs_in_workspace`). **Never** attach this predicate to
/// [`DocumentInventoryScope::MetadataIndex`], because metadata-index cache
/// invalidation is driven solely by `docs` triggers.
pub const MATERIALIZED_PAYLOAD_PREDICATE: &str = "(EXISTS (SELECT 1 FROM doc_snapshots ds WHERE ds.workspace_id = docs.workspace_id AND ds.doc_id = docs.id) OR EXISTS (SELECT 1 FROM doc_updates du WHERE du.workspace_id = docs.workspace_id AND du.doc_id = docs.id))";

/// Aliased variant of [`MATERIALIZED_PAYLOAD_PREDICATE`] for queries using `FROM docs d`.
pub const MATERIALIZED_PAYLOAD_PREDICATE_ALIASED: &str = "(EXISTS (SELECT 1 FROM doc_snapshots ds WHERE ds.workspace_id = d.workspace_id AND ds.doc_id = d.id) OR EXISTS (SELECT 1 FROM doc_updates du WHERE du.workspace_id = d.workspace_id AND du.doc_id = d.id))";

/// Negated search-eligibility predicate for `docs d` matching the partial index
/// `idx_docs_search_ineligible_id`.
///
/// Keeping the explicit disjunction instead of `NOT (...)` ensures PostgreSQL's
/// partial-index matcher recognizes `idx_docs_search_ineligible_id` during
/// steady-state idle reconciliation sweeps.
pub const SEARCH_INELIGIBLE_PREDICATE_ALIASED: &str =
  "d.deleted_at IS NOT NULL OR d.blocked OR d.doc_kind NOT IN ('content', 'database_row', 'guide')";

/// SQL predicate for unqualified `docs` queries matching `scope`.
pub const fn doc_scope_predicate(scope: DocumentInventoryScope) -> &'static str {
  match scope {
    DocumentInventoryScope::OrdinaryContent => "deleted_at IS NULL AND NOT blocked AND doc_kind = 'content'",
    DocumentInventoryScope::SearchableContent => {
      "deleted_at IS NULL AND NOT blocked AND doc_kind IN ('content', 'database_row', 'guide')"
    }
    DocumentInventoryScope::OverviewIntro => "deleted_at IS NULL AND NOT blocked AND doc_kind = 'overview'",
    DocumentInventoryScope::TemplateCatalog => "deleted_at IS NULL AND NOT blocked AND doc_kind = 'template'",
    DocumentInventoryScope::GuideCatalog => "deleted_at IS NULL AND NOT blocked AND doc_kind = 'guide'",
    DocumentInventoryScope::MetadataIndex => "deleted_at IS NULL AND NOT blocked AND doc_kind <> 'system'",
    DocumentInventoryScope::PageProjection => "deleted_at IS NULL AND NOT blocked AND doc_kind <> 'system'",
    DocumentInventoryScope::UserTrash => "deleted_at IS NOT NULL AND doc_kind IN ('content', 'template')",
  }
}

/// SQL predicate for `docs d` aliased queries matching `scope`.
pub const fn doc_scope_predicate_aliased(scope: DocumentInventoryScope) -> &'static str {
  match scope {
    DocumentInventoryScope::OrdinaryContent => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind = 'content'",
    DocumentInventoryScope::SearchableContent => {
      "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind IN ('content', 'database_row', 'guide')"
    }
    DocumentInventoryScope::OverviewIntro => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind = 'overview'",
    DocumentInventoryScope::TemplateCatalog => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind = 'template'",
    DocumentInventoryScope::GuideCatalog => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind = 'guide'",
    DocumentInventoryScope::MetadataIndex => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind <> 'system'",
    DocumentInventoryScope::PageProjection => "d.deleted_at IS NULL AND NOT d.blocked AND d.doc_kind <> 'system'",
    DocumentInventoryScope::UserTrash => "d.deleted_at IS NOT NULL AND d.doc_kind IN ('content', 'template')",
  }
}

/// `doc_kind`-only SQL predicate for unqualified `docs` queries that intentionally
/// inspect both live and soft-deleted rows (for example `scan_page_projection_*`).
pub const fn doc_kind_predicate(scope: DocumentInventoryScope) -> &'static str {
  match scope {
    DocumentInventoryScope::OrdinaryContent => "doc_kind = 'content'",
    DocumentInventoryScope::SearchableContent => "doc_kind IN ('content', 'database_row', 'guide')",
    DocumentInventoryScope::OverviewIntro => "doc_kind = 'overview'",
    DocumentInventoryScope::TemplateCatalog => "doc_kind = 'template'",
    DocumentInventoryScope::GuideCatalog => "doc_kind = 'guide'",
    DocumentInventoryScope::MetadataIndex | DocumentInventoryScope::PageProjection => "doc_kind <> 'system'",
    DocumentInventoryScope::UserTrash => "doc_kind IN ('content', 'template')",
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn metadata_index_predicate_never_couples_to_payload_tables() {
    let unqualified = doc_scope_predicate(DocumentInventoryScope::MetadataIndex);
    let aliased = doc_scope_predicate_aliased(DocumentInventoryScope::MetadataIndex);
    for predicate in [unqualified, aliased] {
      assert!(predicate.contains("doc_kind <> 'system'"));
      assert!(predicate.contains("deleted_at IS NULL"));
      assert!(predicate.contains("blocked"));
      assert!(
        !predicate.contains("doc_snapshots") && !predicate.contains("doc_updates"),
        "MetadataIndex must not depend on payload tables: {predicate}"
      );
    }
  }

  #[test]
  fn every_inventory_scope_uses_explicit_doc_kind_predicate() {
    let scopes = [
      DocumentInventoryScope::OrdinaryContent,
      DocumentInventoryScope::SearchableContent,
      DocumentInventoryScope::OverviewIntro,
      DocumentInventoryScope::TemplateCatalog,
      DocumentInventoryScope::GuideCatalog,
      DocumentInventoryScope::MetadataIndex,
      DocumentInventoryScope::PageProjection,
      DocumentInventoryScope::UserTrash,
    ];
    for scope in scopes {
      let plain = doc_scope_predicate(scope);
      let aliased = doc_scope_predicate_aliased(scope);
      assert!(plain.contains("doc_kind"), "{scope:?}: {plain}");
      assert!(aliased.contains("d.doc_kind"), "{scope:?}: {aliased}");
      assert!(
        !plain.contains("db$") && !plain.contains("userdata$"),
        "{scope:?} must not use string-prefix hacks: {plain}"
      );
      if scope == DocumentInventoryScope::UserTrash {
        assert!(plain.contains("deleted_at IS NOT NULL"));
      } else {
        assert!(plain.contains("deleted_at IS NULL"));
      }
    }
  }

  #[test]
  fn searchable_content_predicate_admits_guide_and_excludes_non_searchable_kinds() {
    for predicate in [
      doc_scope_predicate(DocumentInventoryScope::SearchableContent),
      doc_scope_predicate_aliased(DocumentInventoryScope::SearchableContent),
      doc_kind_predicate(DocumentInventoryScope::SearchableContent),
    ] {
      assert!(predicate.contains("'content'"), "{predicate}");
      assert!(predicate.contains("'database_row'"), "{predicate}");
      assert!(predicate.contains("'guide'"), "{predicate}");
      for forbidden in ["'template'", "'overview'", "'system'", "'internal'"] {
        assert!(!predicate.contains(forbidden), "{predicate} must not admit {forbidden}");
      }
    }
    assert!(SEARCH_INELIGIBLE_PREDICATE_ALIASED.contains("'content'"));
    assert!(SEARCH_INELIGIBLE_PREDICATE_ALIASED.contains("'database_row'"));
    assert!(SEARCH_INELIGIBLE_PREDICATE_ALIASED.contains("'guide'"));
  }
}
