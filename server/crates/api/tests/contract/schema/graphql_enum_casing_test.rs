//! Generic GraphQL enum casing enforcement (P-ENUM-ENFORCE-A).
//!
//! GraphQL uses PascalCase by default (LRN-20260409-DT1). Introspection
//! catches accidental async-graphql uppercase defaults while allowing short
//! acronyms. Existing uppercase client contracts require the reverse check.

use crate::helpers;

use serde_json::{Value, json};

// Generated clients send and compare uppercase tokens for these fields.
// Check their casing as well, including short tokens such as REDO and UNDO.
const UPPERCASE_WIRE_ENUMS: &[&str] = &[
  "AdminOidcDirectoryEntryState",
  "DocumentEditorKind",
  "DocumentFieldPresentationState",
  "DocumentKind",
  "WorkbookAction",
  "WorkbookCalculation",
  "WorkbookCommandAction",
  "WorkbookDrawingKind",
  "WorkbookEditBlock",
  "WorkbookFindingKind",
  "WorkbookHorizontal",
  "WorkbookResultOrigin",
  "WorkbookValueKind",
  "WorkbookVertical",
  "WorkbookVisibility",
];

/// Enums whose values are intentionally NOT PascalCase on the wire.
/// Adding to this list requires a rationale comment.
const CASING_EXEMPT_ENUMS: &[(&str, &str)] = &[
  // Error names follow the SCREAMING_SNAKE_CASE convention of the legacy
  // error contract shared with the TypeScript client.
  ("ErrorNames", "legacy error-name contract (ACCESS_DENIED, etc.)"),
  // Tantivy query occur tokens — lowercase is the upstream contract.
  ("SearchQueryOccur", "tantivy occur tokens (must, must_not, should)"),
  // Upstream Copilot embed status tokens — lowercase wire contract.
  (
    "ContextEmbedStatus",
    "upstream embed status tokens (failed, finished, processing)",
  ),
  // Document metadata projection mode is a format negotiation contract. The
  // values are referenced by generated TypeScript clients and the public
  // document-metadata contract; do not silently rename during generic casing
  // cleanup.
  (
    "DocumentMetadataProjectionModeType",
    "document metadata wire-format markers (MYOXUS_NATIVE, AFFINE_LEGACY)",
  ),
  // Document metadata source/inheritance values are intentionally kept in the
  // current documented contract until a dedicated schema migration updates the
  // server, generated clients and contract docs together.
  (
    "DocumentMetadataSourceType",
    "document metadata contract values documented/generated as uppercase",
  ),
  (
    "DocumentMetadataInheritanceModeType",
    "document metadata contract values documented/generated as uppercase",
  ),
  // Database JSON import modes and conflict strategies shipped as uppercase
  // command tokens. Ops documentation, generated clients and import contract
  // tests all consume these exact values; changing them requires an explicit
  // API migration rather than a generic casing cleanup.
  (
    "DatabaseJsonImportModeType",
    "Database JSON import command tokens (CREATE, MERGE, REPLACE)",
  ),
  (
    "DatabaseJsonConflictStrategyType",
    "Database JSON conflict command tokens (ABORT, RENAME, OVERWRITE)",
  ),
  // Workspace-content operation failures are stable machine-readable error
  // codes shared with persisted operation state and worker payloads.
  (
    "WorkspaceContentErrorCodeType",
    "workspace-content operation error codes (XWS_* contract)",
  ),
];

fn is_exempt(type_name: &str) -> bool {
  CASING_EXEMPT_ENUMS.iter().any(|(n, _)| *n == type_name)
}

fn is_uppercase_token(name: &str) -> bool {
  !name.is_empty()
    && name
      .bytes()
      .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == b'_')
}

async fn introspect(app: &axum::Router, session: uuid::Uuid) -> Value {
  helpers::gql(
    app,
    session,
    json!({
      "query": r#"
        {
          __schema {
            types {
              kind
              name
              enumValues { name }
            }
          }
        }
      "#
    }),
  )
  .await
}

#[tokio::test]
async fn all_graphql_enums_use_canonical_casing() {
  let (app, pool, auth_store) = helpers::setup_app().await;
  let (admin_id, session) = helpers::seed_admin(&pool, &auth_store).await;

  let schema = introspect(&app, session).await;
  assert!(schema.get("errors").is_none(), "introspection failed: {schema}");

  let types = schema["data"]["__schema"]["types"].as_array().expect("types array");

  let mut violations: Vec<String> = Vec::new();

  for t in types {
    if t["kind"].as_str() != Some("ENUM") {
      continue;
    }
    let type_name = match t["name"].as_str() {
      Some(n) if !n.starts_with("__") => n,
      _ => continue,
    };
    if is_exempt(type_name) {
      continue;
    }
    let Some(values) = t["enumValues"].as_array() else {
      continue;
    };
    for v in values {
      let Some(name) = v["name"].as_str() else {
        continue;
      };
      if UPPERCASE_WIRE_ENUMS.contains(&type_name) {
        if !is_uppercase_token(name) {
          violations.push(format!("  {type_name}.{name} — expected an uppercase client token"));
        }
      } else if is_uppercase_token(name) && (name.contains('_') || name.len() >= 5) {
        violations.push(format!(
          "  {type_name}.{name} — add #[graphql(rename_items = \"PascalCase\")] \
           on the Rust enum, or allowlist the type in CASING_EXEMPT_ENUMS with a rationale"
        ));
      }
    }
  }

  helpers::cleanup_users(&pool, &[admin_id]).await;

  assert!(
    violations.is_empty(),
    "GraphQL enum casing drift detected ({} variant(s)):\n{}",
    violations.len(),
    violations.join("\n")
  );
}

#[test]
fn exempt_allowlist_is_well_formed() {
  for (name, reason) in CASING_EXEMPT_ENUMS {
    assert!(!name.is_empty(), "empty exempt name");
    assert!(
      reason.len() > 10,
      "exempt {name} needs a meaningful rationale, got {reason:?}"
    );
  }
}
