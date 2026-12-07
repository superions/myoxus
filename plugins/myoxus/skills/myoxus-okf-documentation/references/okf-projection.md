<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Myoxus Read-Time OKF Projection Reference

Myoxus generates OKF v0.3 frontmatter dynamically on
`read_doc(representation: "markdown", include_okf_frontmatter: true)`.
The projection never persists YAML frontmatter into Yjs content and never fires
view-tracking analytics writes.

## Canonical field mapping and precedence

Each response returns both the rendered Markdown document (`data`) and a
structured `okf` object containing `frontmatter`, `retained_frontmatter`,
`retrieval_reference` (`myoxus://<workspace_id>/<external_id>`),
`metadata_revision`, `metadata_projection_version`, `tags` (with canonical
UUIDs), and `diagnostics`.

| OKF key                                                        | Authoritative source & precedence in Myoxus                                                                                                                                                                                                                        | How to update properly                                                                             |
| -------------------------------------------------------------- | ------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------ | -------------------------------------------------------------------------------------------------- |
| `type`                                                         | Document-level native `documentType` key wins over imported `type`; otherwise imported `type` wins over inherited/org `documentType`; fallback `"Document"`.                                                                                                       | `doc_metadata_update` (`patch.documentTypeId`, `patch.expectedMetadataRevision`)                   |
| `title`                                                        | Always the canonical native document title.                                                                                                                                                                                                                        | `doc_patch` (`operation: "update_title"`)                                                          |
| `tags`                                                         | Always the ordered canonical workspace tag names assigned to the document.                                                                                                                                                                                         | `document_tags_get` → merge UUIDs → `document_tags_set`                                            |
| `status`                                                       | Document-level native `status` (`draft` \| `stable` \| `deprecated`) wins over valid imported `status`; otherwise valid imported `status` wins over inherited mapping; fallback `"stable"`.                                                                        | `doc_metadata_transition` (`to`, `idempotency_key`)                                                |
| `stale_after`                                                  | Earliest RFC 3339 timestamp among native `reviewDueAt` and `validUntil`; otherwise retained valid RFC 3339 imported `stale_after`. Invalid imported values move to `retained_frontmatter`.                                                                         | `doc_metadata_update` (`patch.reviewDueAt` / `patch.validUntil`, `patch.expectedMetadataRevision`) |
| `description`                                                  | Retained non-empty imported `description`; otherwise derived from document body content (`description_derived_from_content`).                                                                                                                                      | Lead paragraph content or imported property                                                        |
| `resource`                                                     | Retained imported `resource` URI if present; otherwise omitted with `underlying_resource_unknown`.                                                                                                                                                                 | Imported property (distinct from `retrieval_reference`)                                            |
| `generated`                                                    | Retained from imported properties when `generated.by` is non-empty. Never fabricated from `createdBy`/`updatedBy`.                                                                                                                                                 | Preserved on import; do not invent                                                                 |
| `verified`                                                     | Retained from imported properties; a single `{ by, at }` mapping is normalized to a one-element list. Never fabricated from ACLs.                                                                                                                                  | Preserved on import; do not invent                                                                 |
| `sources`                                                      | Merged from retained imported `sources` (first explicit `id` wins) plus native document citations (`doc` → `myoxus://<workspace>/<docId>`, internal `url` → `myoxus://<workspace>/<pageId>`, external `url`, `attachment` → `myoxus://<workspace>/blob/<blobId>`). | Native citations (`citation_definition` / `update_citation`)                                       |
| `runtime`, `parameters`, `computation`, `executor`, `attester` | Retained as declarations only; Myoxus does not execute or attest computations during reads.                                                                                                                                                                        | Preserved on import                                                                                |
| `x-*` / unknown keys                                           | Preserved as imported properties without rejection.                                                                                                                                                                                                                | Preserved automatically                                                                            |

## Live source enrichment on `myoxus://` targets

When `sources` contains internal `myoxus://<workspace_id>/<external_id>`
references, Myoxus enriches up to **50 distinct targets** per read using the
caller's current permissions:

- **Readable workspace documents:** populates `title`, `last_modified` (the
  later of document `updated_at` and `metadata_updated_at`), and when the
  28-day daily analytics buckets are complete, `usage_count` and
  `usage_window` (`{ from, to }`).
- **Readable attachment citations:** populates `last_modified` from completed,
  non-deleted blob metadata when the caller holds blob read permission.
- **Unreadable or missing targets:** skipped silently without leaking private
  titles or metadata; emits `source_facts_unavailable` or
  `source_asset_enrichment_unavailable`.
- **External HTTP(S) URLs:** never fetched during read projection.

## Interpreting `okf.diagnostics`

| Diagnostic code                                                  | Meaning & expected action                                                                                                                                   |
| ---------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------- |
| `description_derived_from_content`                               | Informational: no imported `description` was stored, so Myoxus derived one from the opening prose.                                                          |
| `underlying_resource_unknown`                                    | Informational: abstract concept with no imported `resource` URI (normal for runbooks, notes, and journals).                                                 |
| `declaration_superseded`                                         | Native Myoxus metadata superseded an imported frontmatter value; the original imported value is preserved in `okf.retained_frontmatter`.                    |
| `invalid_stale_after_declaration`                                | Imported `stale_after` was not valid RFC 3339 and was moved to `retained_frontmatter`. Set native `reviewDueAt`/`validUntil` if a review deadline is known. |
| `producer_declaration_missing_by`                                | Imported `generated` lacked a non-empty `by` actor and was moved to `retained_frontmatter`.                                                                 |
| `noncanonical_generation_timestamp`                              | Imported `generated.at` is not valid RFC 3339.                                                                                                              |
| `noncanonical_verification_declaration`                          | An imported `verified` entry lacks `by` or a valid RFC 3339 `at`.                                                                                           |
| `noncanonical_sources_declaration`                               | Imported `sources` is not a list or has an entry missing `resource`.                                                                                        |
| `source_declaration_conflict`                                    | Duplicate `sources[].id` or citation label points to two different resources; resolve the conflicting citation label.                                       |
| `citation_target_unavailable`                                    | Native citation has a missing or malformed target (`docId`, `workspaceId`, `url`, or `blobId`).                                                             |
| `source_path_unresolved`                                         | Non-URL `sources[].resource` could not be parsed as a valid `myoxus://` target.                                                                             |
| `source_enrichment_limit`                                        | More than 50 distinct internal source targets were referenced; remaining entries stay unenriched.                                                           |
| `source_facts_unavailable`                                       | Caller cannot read a referenced internal document or it no longer exists.                                                                                   |
| `source_asset_enrichment_unavailable`                            | Attachment blob metadata is unavailable or caller lacks blob read access.                                                                                   |
| `source_metadata_time_unavailable`                               | Native metadata timestamp lookup failed for an enriched source document.                                                                                    |
| `source_usage_window_unestablished` / `source_usage_unavailable` | Complete 28-day view analytics buckets were not available for an enriched source (informational).                                                           |
| `computation_declarations_not_executed_or_attested`              | Expected whenever Attested Computation keys are present; reminds consumers not to present read-only declarations as attested runs.                          |
| `computation_runtime_unavailable`                                | `type: Attested Computation` lacks a required `runtime` key.                                                                                                |
