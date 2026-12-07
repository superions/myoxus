<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Native Myoxus MCP Formatting and Patching Reference

Always inspect the live MCP tool schema when uncertain; the server schema is
authoritative. Never invent raw HTML, CSS properties, or font fields absent
from the live schema.

## 1. Document fragments (`myoxus.document-fragment.v1`)

`create_page`, `update_doc`, and structural `doc_patch` operations accept a
native `fragment`:

```json
{
  "schemaVersion": "myoxus.document-fragment.v1",
  "blocks": [{ "kind": "paragraph", "spans": [{ "text": "Concise introduction." }] }]
}
```

Myoxus displays the page title above the editor. Start a new page body with an
introduction or `heading` level 2 (`h2`), not a duplicate `h1` title.

| Block `kind`          | Core fields                                                                                                      |
| --------------------- | ---------------------------------------------------------------------------------------------------------------- |
| `paragraph`           | `spans`, optional `properties` (`textAlign`, `presentation: "eyebrow"`)                                          |
| `heading`             | `level` (1–6), `spans`, optional `properties` (`collapsed`, `textAlign`)                                         |
| `list_item`           | `listKind` (`bulleted` \| `numbered` \| `todo`), `spans`, optional `checked`, nested `children`                  |
| `quote`               | `spans`, optional `properties`                                                                                   |
| `callout`             | `spans`, optional `calloutType`, `title`, `foldable`, `defaultOpen`, `children`, `properties`                    |
| `code`                | literal `text`, optional `language`, optional `properties` (`caption`, `lineNumber`, `wrap`)                     |
| `latex`               | literal `latex` block formula source                                                                             |
| `mermaid`             | literal `source`, optional `title`, `caption`                                                                    |
| `divider`             | no text field                                                                                                    |
| `table`               | `rows` (`[[[span, ...], ...], ...]`), optional `headerRows`, `properties` (`appearance`, `density`, `textAlign`) |
| `image`               | `source`, optional `alt` (use `document_image_insert` / `document_asset_upload_prepare` for uploads)             |
| `bookmark`            | `url`, optional `title`                                                                                          |
| `annotation`          | literal `text`                                                                                                   |
| `footnote_definition` | `definitionId`, `label`, `children`, optional `placement` (`footnote` \| `endnote`)                              |
| `citation_definition` | `label`, typed `reference` (`doc` \| `url` \| `attachment`)                                                      |

## 2. Inline spans and `format_text` vs. `edit_text`

Read **`block.native.fields[].spans`**, not only simplified `block.text`:

- `block.text` omits underline, foreground/background colors, semantic tones, and
  protected carrier lengths, and expands document references to display titles.
- Native color reads may show resolved CSS variables (for example
  `var(--myoxus-text-highlight-foreground-blue)`); writes must always use the
  schema's canonical color names (`red`, `orange`, `yellow`, `green`, `teal`,
  `blue`, `purple`, `grey`) and semantic tones (`neutral`, `info`, `positive`,
  `warning`, `danger`, `accent`).
- In `format_text`, boolean marks (`bold`, `italic`, `underline`, `strike`,
  `code`) take `true`/`false` directly, while `color`, `background`,
  `labelTone`, and `link` take `{ "action": "set", ... }` or
  `{ "action": "remove" }` objects (`link` uses `"href"`, not `"value"`).
- Offsets default to **`utf8_bytes`**. Pass `range_unit: "unicode_scalars"`
  when computing offsets in Python, and always pass `expected_text`.
- When applying multiple `edit_text` calls on the same block, either edit
  higher offsets first (from end to start) or re-read offsets after each edit,
  and increment `expected_revision` after every sequential mutation.
- Caution when inserting text immediately adjacent to a formatted span (such as
  an inline `code` span): Yjs may inherit the preceding span's mark. Inspect
  the readback and use `replace_block` or `replacement_spans` when inserting
  mixed plain/code text at a mark boundary.

## 3. Native document references (single-space carrier rule)

Internal workspace links must use a native document reference span whose stored
`text` is **exactly one space (`" "`)**, with `link: null` and `reference`
carrying the target's workspace-local `external_id`:

```json
{
  "text": " ",
  "link": null,
  "reference": {
    "pageId": "TARGET_EXTERNAL_ID",
    "title": "Target Document Title"
  }
}
```

- Never put the visible title inside `text` on a reference span; doing so can
  render repeated links in the browser even when the graph target looks valid.
- Mentions (`mention.member` UUID) and inline LaTeX (`latex`) similarly require
  `text: " "` and `link: null` per schema `allOf` constraints.
- Place graph-relevant document references in paragraphs or bulleted/numbered
  lists rather than table cells (ordinary data tables remain appropriate for
  tabular data).
- **Repairing an expanded reference carrier:** Read the exact native span
  `start`..`end` and `expected_text` from `block.native.fields[].spans`, then
  call `doc_patch` with `operation: "edit_text"` (or `edit_table_cell`) and
  `replacement_spans: [{"text": " ", "link": null, "reference": ORIGINAL_REFERENCE}]`.

## 4. Structural operations and tables

- **`insert_after_block`** uses `block_id` (not `after_block_id`) to name the
  anchor block.
- **`replace_heading_section`** replaces the section's **body** and retains its
  heading block; pass only replacement body blocks so you do not duplicate the
  heading.
- **`convert_block`** may retire the old block ID and return a new inserted ID
  when switching between paragraph and list types; use returned IDs for
  subsequent operations.
- **Tables:** Prefer `edit_table_cell`, `insert_table_row`, `delete_table_row`,
  `insert_table_column`, `update_table_row_properties`,
  `update_table_column_properties`, and `update_block_properties` (`headerRows`,
  `table: { appearance, density, textAlign }`) using the stable `rowId` and
  `columnId` values from a structured read instead of recreating the table.
- **Literal blocks (`code`, `mermaid`, `latex`):** Never run prose cleanup or
  Markdown transformations over literal code/diagram/formula slots.
