<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# Backup and restore

[Documentation](../../README.md) / [Operations](../README.md) / [Data operations](./README.md)

A recoverable Myoxus checkpoint combines PostgreSQL, the configured blob
namespace, and uploaded PDF fonts from the same write boundary. Redis is
rebuildable runtime state and must not be restored over a newer database.

The operator defines retention, encryption, off-site copies, RPO, and RTO.
Myoxus does not provide default policy values for them.

```mermaid
sequenceDiagram
  participant O as Operator
  participant API as Myoxus API
  participant PG as PostgreSQL
  participant B as Blob and PDF-font storage
  O->>API: Stop writes or enter maintenance window
  O->>PG: Create database dump or consistent snapshot
  O->>B: Snapshot the matching object namespaces
  O->>O: Encrypt, checksum, and store one backup set
  O->>PG: Restore into an isolated target
  O->>B: Restore matching object namespaces
  O->>API: Start the matching server version
  API-->>O: Readiness and user journeys pass
```

<details>
<summary>On this page</summary>

- [Required backup set](#required-backup-set)
- [Portable workspace exports](#portable-workspace-exports)
- [Create a checkpoint](#create-a-checkpoint)
- [Restore drill](#restore-drill)
- [Failed restore and rollback](#failed-restore-and-rollback)

</details>

## Required backup set

| Target                    | Contains                                                                                                                                                                                                                               | Recovery consequence when omitted                                                                                                                                       |
| ------------------------- | -------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | ----------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| PostgreSQL                | Users, workspaces, documents, organization state, configuration, audit state, durable jobs, templates, and blob keys                                                                                                                   | No authoritative application state                                                                                                                                      |
| Configured blob namespace | Uploads, attachments, native Text document OOXML packages (`word-doc-packages/`), Copilot outputs, uploaded PDF fonts/ICC/templates/branding (`pdf-fonts/`, `pdf-icc/`, `pdf-templates/`, `pdf-brand/`), and template registry objects | Database references resolve to missing bytes                                                                                                                            |
| Feature Bundle root       | Release-pinned and operator `optional:` Feature Bundles under `MYOXUS_TEMPLATE_HOST_DIR` (`features/`; Swarm default: `$MYOXUS_SWARM_STATE_ROOT/templates`)                                                                            | Operator `optional:` bundles are lost (first-party bundles regenerate from release image; Mail/HTML sparse overrides and custom PDF uploads live in PostgreSQL + blobs) |

The `myoxus-cli backup create` command produces a complete, SHA-256-verified
schema v2 checkpoint directory published via atomic directory rename (`0700`
directories / `0600` files). One checkpoint bundles:

- `dump.sql` — plain-text `pg_dump --clean --if-exists` output via process-owned
  `PGSERVICEFILE`
- `storage/` — the complete primary `BlobStoragePort` object tree (including
  workspace blobs, `word-doc-packages/`, `avatars/`, `copilot-output/`,
  `copilot/`, `pdf-export/`, `pdf-fonts/`, `pdf-icc/`, `pdf-templates/`,
  `pdf-brand/`, `template-registry/`, and active staging keys; excluding only
  ephemeral `startup-probe/`)
- `branding/style_static/` and `templates/` — local filesystem branding assets
  (`branding.style_dir`) and external operator template files
  (`templates.root_dir`) when present
- `manifest.json` (`schema_version: 2`) — Myoxus version, `_sqlx_migrations`
  head version, PostgreSQL version, per-namespace counts/bytes, and exact
  SHA-256 checksums for every file in the checkpoint.

Checkpoints are point-in-time consistent under maintenance/write quiesce.
Off-site replication and at-rest encryption of the completed checkpoint
directory remain operator responsibilities.

## Portable workspace exports

### Obsidian vault interchange

See the [CLI command reference](../administration/cli.md#workspace-import-and-document-operations)
for exact invocations. The workflow and operational limits below apply to both
the product controls and the CLI.

#### Prepare

Browser Web, Electron and `myoxus-cli workspace import` can submit an explicitly
selected Obsidian vault ZIP to the durable server import lifecycle. Create the
ZIP from the vault contents so its root is the intended workspace root. A sole
top-level folder is a real folder, not an automatically removed archive wrapper.
Keep the original ZIP until the preview and exported result have been inspected.
Every deliberate new import creates a new server-owned workspace; it never
restores over or merges into an existing workspace.

Supported interchange currently covers ordinary Markdown, native highlights
and Mermaid, document links, images and supported attachments, YAML
properties/aliases/tags and folder structure. Native annotations, typed/foldable
callouts and whole-document embeds are also supported. Callouts retain exact
type identifiers, editable titles, authored `+`/`-` defaults and supported nested
paragraphs/headings, lists, quotes, callouts, ordinary code and annotations.
Unknown types use neutral presentation but survive export unchanged. Temporary
viewer expansion/collapse does not change the saved default. Annotations are
editable content, distinct from collaborative comments; reading HTML/public/PDF
projections hide them, while all callout bodies remain visible, including folded
ones. Tables, raw HTML, images, display math, Mermaid and document embeds within
callouts remain diagnosed recovery content. Nesting uses the existing 100-level
document limit; excessive depth blocks native conversion. Obtain a fresh preview
after this conversion-policy change. Whole-document embeds
retain references to their targets rather than copied bodies. Heading and block
links resolve to stable native targets. Ordinary Markdown footnotes keep complete
editable definition bodies in their source parent, including normal images and
precise links. Repeated markers share one local definition; no additional
workspace document is created. Unreferenced definitions remain and export once
with a preview diagnostic. Missing/duplicate/conflicting/nested definitions and
malformed recognizable citation metadata block Apply before product writes,
with a bounded label and source path. Code and escaped syntax stay literal;
deployed citations keep Sources. Obtain a fresh preview after this cutover;
existing experimental documents are not migrated or deleted. Selected
`![[Note#Heading|alias]]` and `![[Note#^anchor|alias]]` embeds now retain their
native target, section/subtree semantics and alias. Obtain a fresh Preview after
this mapping change. A section ends at the next same-or-higher heading; a block
includes its children. Renaming headings preserves existing native references.
Deleted, ambiguous or inaccessible sources stay explicitly unavailable; they
never expand to the whole note. Public hosts require independently published
sources. HTML/PDF contain admitted output-time content; native captures retain
live dependencies rather than freezing another document's revision.
Native snapshots and Myoxus HTML preserve Footnote/Endnote placement. Standard
Markdown/vault export preserves complete definitions and assets but cannot carry
that placement: the existing export report lists `NormalizedEndnote` for each
affected definition. Standard Obsidian reimport yields footnotes. Preserve native
snapshots when placement fidelity is required; no proprietary Markdown or extra
archive file is emitted.
Preview identifies excluded,
unsupported and recovery-only content. Canvas, Bases, plugin execution,
Dataview evaluation, themes/CSS and synchronization are not supported.

A native precise link whose target was deleted, trashed or made inaccessible is
shown as unavailable and does not navigate to a substitute document root. Undo
of a block deletion restores its original target identity. Check access and the
actual target before treating an unavailable link as an import error; heading
renames and moves alone do not invalidate the native ID.

Inline and standalone display formulas use the existing native LaTeX models and
retain authored source. Paragraphs, lists and inline formulas in supported table
cells are supported. Currency, escaped dollar signs, code and literal annotation
bodies remain literal. Unsupported formula placements retain source with preview
diagnostics rather than a native-math claim. This codec cutover invalidates older
preview confirmations; obtain a fresh preview before applying.

#### Preview and apply

Review Preview before Apply: malformed or ambiguous content blocks Apply,
while normalized and source-preserved content requires explicit product
confirmation. The server repeats the bound plan before publication; client
confirmation is not permission to bypass blocking findings. Policy/configuration
changes invalidate old confirmations. Cancel the obsolete job where possible
and submit the original source as a new import to obtain a current preview;
already imported recovery content is never automatically reinterpreted.

The CLI `preview` and `apply` commands each stage a new job. `apply` performs
its own preview before applying; it does not consume the ID printed by a prior
`preview` command. See the command reference for this distinction before retrying.

#### Status and recovery

Jobs, status and previews are durable server state. The product remembers the
active ID only within its current client session: closing and reopening that
dialog reconnects to the same job, but a new browser session is not a promise of
automatic rediscovery. Record the import ID for operator status inspection.
Worker retries within one job reuse its planned identities rather than create
another workspace. Starting a new upload is a deliberate new import, not that
retry mechanism; the product's Start over requests cancellation first for an
active job.

Cancellation or failed Apply compensates the job's created documents, assets and
hidden workspace. If status is `cleanup_required`, inspect it and use the
existing CLI `cleanup` operation to retry compensation before treating the
failure as clean. A waiting CLI timeout does not itself cancel the server job:
inspect the recorded ID instead of immediately repeating `apply`. Do not delete
staged bytes, import records or compensation state by hand. Safe staging/terminal
records are subject to configured retention; cleanup-required records are held
for operator recovery. Successful publication is not undone by import cleanup.

Source-preserved files are authorized recovery attachments, not editable native
notes and not public reading content. They do not overwrite subsequent edits.
Retention of a source is explicit; neither a report nor a later export can
recover bytes that were never retained.

#### Export and inspect

For a server-backed workspace, Workspace Settings can download the current
supported content as an Obsidian vault ZIP. The same projection is available to
operators through `myoxus-cli export-docs --format obsidian`; both callers use
the server-owned exporter and include `myoxus-export-report.json`. Re-importing
that ZIP intentionally creates another new workspace rather than replacing the
source workspace. Current supported note content, YAML properties and aliases,
links, folders and referenced assets are projected; explicitly unsupported
source constructs remain listed in the report and their preserved source is
kept in the nested `.myoxus-recovery/sources.zip` archive when available.

Inspect `myoxus-export-report.json` alongside the notes, links and assets. It
lists projected notes, assets, empty folders, partial-projection diagnostics and
preserved-source hashes. Recovery source does not mean every construct in the
editable projection survived. Keep the report and recovery archive together;
re-export merges existing recovery archives instead of recursively nesting them.
Sole inline annotations normalize to blocks on fresh Markdown import; multiline
inline annotations and bodies outside the supported escape/code grammar carry
loss diagnostics rather than an unqualified hidden-comment fidelity claim.
Standalone multiline annotations remain supported.

The existing document HTML download is a separate reading export, not a vault
download. With or without a mounted editor, it loads current authorized direct
embed targets, bounds nested content to authorized relation titles, and hides
annotations while keeping note callouts visible. Missing targets or revoked
access fail the download with the existing error feedback, even when target
content was previously cached. HTML clipboard and Markdown/vault exports retain
references instead of silently copying embed content.

HTML and public reading projections expose complete formula source as code;
they do not promise MathJax rendering. PDF converts standard LaTeX math through
the server's native MiTeX/Typst pipeline: fractions, roots, Greek symbols,
sub/superscripts, sums, integrals, common operators, text, scalable delimiters,
matrices/cases and inline expressions such as `E=mc^2` are supported.
Unknown commands, malformed formulas, custom macros, packages and embedded Typst
code fail the PDF export. The error identifies a formula occurrence without
exposing its source; correct that formula in the document and retry the export.
Sources are bounded to 8 KiB per formula, 64 nesting levels and 1 MiB aggregate
formula source per document. A converted formula is limited to 64 KiB and the
normal export timeout/memory limits still apply. Markdown/vault exports retain
the original formula source. Inspect exported notes and the conversion report;
placements outside the supported Markdown grammar remain explicit loss findings.

The export is bounded to 10,000 documents, 10,000 blob inventory entries and
512 MiB of uncompressed output. Each document is captured from its own current
snapshot plus tail, so the archive does not claim one workspace-wide atomic
instant while users are editing multiple documents. Missing required content or
lost read authorization fails the download instead of returning a partial ZIP.

An Obsidian vault ZIP is a document interchange artifact, not a Myoxus backup:
it does not contain authoritative memberships, permissions, audit history,
comments, jobs or all server configuration. Use the PostgreSQL/blob/font
checkpoint procedure in this document for disaster recovery.

Document snapshot ZIPs and server-backed Electron workspace SQLite exports fetch
Labels (Tags) from SQL for the explicitly exported documents. One authorized
projection contains the catalog, descriptions, semantic colors, archive timestamps
and ordered assignments. It rejects missing/forbidden documents, unavailable API
responses and metadata exceeding the configured workspace import/export limits.

Snapshot archives carry `workspaceTags` in `info.json` and ordered `meta.tags`
inside each document snapshot. When serialization replaces document IDs, the
assignment follows the source document into its new snapshot ID. Electron writes
labels into the root metadata of a temporary SQLite copy before publishing the
file; it never patches its live cache or synchronized root for export. A missing
canonical projection fails the export instead of producing a silently label-free
backup. Local-only native workspaces retain their local source.

These portable files are not a complete server backup. Full/quick native export
still follows its existing content/blob synchronization scope; SQL label metadata
does not make a partial content cache complete. Database JSON retains its own
`workspaceTagsManifest`, CSV retains its explicit loss diagnostics, and
Markdown/HTML/PDF gain no new label presentation. Use the complete checkpoint
procedure below for disaster recovery.

### Notion workspace import

Browser Web, Electron, and `myoxus-cli workspace import --format notion` import
full Notion workspace exports into a new server-owned workspace through the same
durable **Upload → Preview → Apply** lifecycle.

#### Export from Notion

1. In Notion, open **Settings → Workspace → Export all workspace content** (or
   export a top-level page tree with **Include subpages** enabled).
2. Choose either **HTML** (recommended for richest formatting, callouts,
   toggles, equations, and embedded databases) or **Markdown & CSV**.
3. Upload the resulting `.zip` directly. Myoxus unwraps Notion's standard outer
   `Export-*.zip` wrapper (up to one nested ZIP layer) on the server without
   requiring manual re-packing. Archives nested deeper than one layer are
   rejected fail-closed.

#### Preview, apply, and CLI

In Browser Web or Electron, open **Import workspace**, select **Notion
workspace ZIP**, upload the archive, and inspect the server preview counts
(documents, folders, databases, rows, assets) and diagnostics before clicking
**Apply**. Operators can run the identical server pipeline via CLI:

```bash
myoxus-cli workspace import preview --file <notion-export.zip> --actor-id <user-id> --format notion
myoxus-cli workspace import apply --file <notion-export.zip> --actor-id <user-id> --format notion
```

#### Supported constructs and honest limits

- **Preserved:** Folder and nested page hierarchy (Organizer folders), rich
  page bodies (headings, formatted prose, lists, task checklists, callouts,
  toggles, tables, literal code blocks, equations, images, and file
  attachments), rewritten internal page/database links, deduplicated assets
  validated against the server's live MIME policy and SVG sanitizer, and
  multi-database materialization with two-pass cross-database relations
  (including cyclic `A ↔ B` relations) and workspace-member People resolution.
- **Honest limits:** Every Notion workspace import creates a **new**
  server-owned workspace; merging into an existing workspace is refused
  fail-closed. Notion workspace permissions, sharing rules, comments, revision
  history, synced-block live synchronization, Notion formula/rollup evaluation,
  and custom non-table view layouts are not transferred and are reported as
  omitted or downgraded in preview diagnostics.
- **Recovery:** Failed or cancelled applies roll back created databases,
  documents, blobs, and the hidden importing workspace through the standard
  compensation ledger (`status` / `cleanup`).

### Confluence space import

Browser Web, Electron, and `myoxus-cli workspace import --format confluence`
import complete Confluence Space exports (both **HTML** and **XML** formats)
into a new server-owned workspace through the same durable **Upload → Preview →
Apply** lifecycle.

#### Export from Confluence

1. In Confluence (Cloud, Server, or Data Center), open **Space settings →
   Export space** (or **Content tools → Export**).
2. Choose **XML** (recommended for highest fidelity: preserves structured
   `ac:*`/`ri:*` storage macros, space homepage metadata, global labels,
   BlogPosts, and both Server/DC versioned and Cloud unversioned attachments)
   or **HTML** (preserves the `index.html` page tree, per-page HTML bodies,
   labels, and `attachments/` files).
3. Upload the exported `.zip` directly without modifying its structure.

#### Preview, apply, and CLI

In Browser Web or Electron, open **Import workspace**, select **Confluence
space ZIP**, upload the archive, and inspect the server preview counts (pages,
BlogPosts, folders, labels, attachments, omitted revisions/drafts/comments) and
diagnostics before clicking **Apply**. Operators can run the same server
pipeline via CLI:

```bash
myoxus-cli workspace import preview --file <confluence-space.zip> --actor-id <user-id> --format confluence
myoxus-cli workspace import apply --file <confluence-space.zip> --actor-id <user-id> --format confluence
```

#### Supported constructs and honest limits

- **Preserved:** Nested page tree (Organizer folders), Space homepage
  materialized and bound as the workspace overview document (clean empty
  overview when no homepage is declared), active current-version Pages and
  BlogPosts, global Confluence labels mapped to workspace tags, rewritten
  internal page links, deduplicated attachments validated under live MIME
  policy and SVG sanitization, and native conversion of standard Confluence
  macros: `code` (verbatim with language), `mermaid`, `info`/`note`/`tip`/
  `warning`/`panel` callouts, foldable `expand` callouts, native `toc`,
  `status` badges, `ac:task-list` / HTML task lists, `view-file` attachments,
  and bounded tables (preserving valid rectangular `colspan`/`rowspan` merges
  natively, clamping oversized spans with informational diagnostics).
- **Honest limits:** Every Confluence space import creates a **new**
  server-owned workspace; merging into an existing workspace is refused
  fail-closed. Historical page revisions, unpublished drafts, deleted pages,
  page comments, space permissions, user directories, and external integration
  credentials are omitted and counted explicitly in preview. Third-party
  marketplace macros are not executed; readable inner rich text is preserved
  with an informational diagnostic. Cross-space links degrade cleanly to
  readable text with a diagnostic, and legacy Confluence Wiki markup
  (`bodyType = 0`) falls back with an explicit diagnostic.
- **Security and recovery:** Confluence XML parsing forbids DTD/DOCTYPE and
  custom entity expansion fail-closed and enforces bounded nesting depth. Any
  failed or cancelled apply rolls back overview bindings, documents, labels,
  blobs, and the hidden workspace (`status` / `cleanup`).

## Create a checkpoint

Prerequisites: PostgreSQL client tools matching the server major version,
credentials supplied outside shell history, enough protected destination
space, and an operator-approved maintenance or snapshot mechanism.

1. Record the running source commit/image digest and Myoxus version.
2. Stop user writes at the edge and allow in-flight requests and workers to
   settle. Abort if writes cannot be quiesced and the storage provider cannot
   produce a coordinated snapshot.
3. Create and verify the complete checkpoint. Point the CLI at the owner-only
   file that contains the database URL; do not place the URL itself in an
   argument or shell variable. `backup verify` runs completely offline without
   PostgreSQL connectivity and fails closed on any missing, corrupted,
   symlinked, or unlisted extra file:

   ```bash
   myoxus-cli --database-url-file /protected/path/database-url \
     backup create --output /secure/checkpoints/myoxus-YYYYMMDD
   myoxus-cli backup verify /secure/checkpoints/myoxus-YYYYMMDD
   ```

   Legacy schema v1 (database-only, unchecksummed) checkpoints are rejected by
   default with upgrade guidance unless `--legacy-db-only` is passed.

4. Encrypt the complete checkpoint directory and place off-site copies
   according to operator policy.
5. Re-enable writes only after `backup verify` passes and off-site copies are
   stored.

For an upgrade, this checkpoint is the rollback decision point. Do not start a
schema-changing candidate until its complete checkpoint is verifiable.

## Restore drill

The restore target must be isolated and disposable. Never test a restore over a
running production database.

### Automated CI functional drill

Every CLI integration run (`server.cli.integration`, test
`backup_cli_test::backup_destroy_restore_functional_drill`) executes an
automated end-to-end **Backup → Destroy → Restore** drill against an isolated
PostgreSQL database, object-storage root, and local asset directories. The drill
seeds a workspace containing a Yjs document with version history, an attachment
blob, a Copilot output file (`copilot-output/`), an uploaded PDF font, branding
assets (`style_static` and `pdf_blob`), and a Database row; runs
`myoxus-cli backup create` and offline `myoxus-cli backup verify`; destroys and
recreates the isolated database and directories empty; runs
`myoxus-cli backup restore`; runs `migrations::run` and verifies byte-for-byte
readback parity and authoritative blob-reference classification across every
artifact.

### Operator one-command workflow and boundaries

- **Write quiesce:** `myoxus-cli backup create` captures a point-in-time
  consistent checkpoint only while writes are stopped at the edge and in-flight
  workers have settled.
- **Off-site encryption and retention:** `backup create` secures local
  checkpoint files with owner-only `0700`/`0600` permissions and SHA-256
  digests, but does **not** encrypt or replicate checkpoints off-site. Operators
  must encrypt the completed directory and copy it to off-site storage per
  retention policy.

### Manual operator drill checklist

1. Provision an empty PostgreSQL database and empty object namespaces. An unused
   Myoxus installation already has a schema and is not an empty restore target.
   Do not start the API before restoring. Keep the production edge pointed at
   the original instance.
2. Install the Myoxus version recorded in the manifest. A version mismatch makes
   `myoxus-cli backup restore` fail unless `--force` is supplied; do not use
   `--force` until compatibility has been reviewed and explicitly accepted.
3. Verify and restore the complete checkpoint:

   ```bash
   myoxus-cli backup verify /secure/checkpoints/myoxus-YYYYMMDD
   myoxus-cli --database-url-file /protected/path/database-url \
     backup restore /secure/checkpoints/myoxus-YYYYMMDD
   ```

   `backup restore` runs full schema v2 SHA-256 verification before mutating
   any target, checks version and schema-migration compatibility, refuses
   non-empty target databases, object storage, or local asset directories
   unless `--force` is supplied, restores PostgreSQL via
   `psql --single-transaction --set=ON_ERROR_STOP=1`, streams all captured
   objects back into the configured `BlobStoragePort` preserving exact keys,
   and restores local `branding.style_dir` and `templates.root_dir` files with
   their recorded paths and permissions. Stop immediately if the target is not
   the isolated restore environment.

4. Start Myoxus. The migration runner may advance only an empty database or a
   database already recorded at baseline `1000` with an exact forward prefix.
   The old 0.41.4/0.41.5 and all other pre-baseline or unknown ledgers remain
   unchanged and fail startup; restore them with their matching older server
   rather than forcing the current server.
5. Require `/health` and `/ready` to pass, then compare workspace and blob counts
   with `manifest.json`.
6. Verify sign-in, one document with history, one attachment download, one
   branded asset, one PDF using an uploaded font, and one Database journey.
7. Record duration and findings against operator RPO/RTO policy, then destroy
   the isolated target securely.

## Failed restore and rollback

Do not repair SQLx history or delete unknown rows. Preserve the failed target
for diagnosis, stop its API, and return the edge to the unchanged original
deployment. Correct the backup or use an earlier complete checkpoint in a new
empty target. A restored PostgreSQL database and mismatched object snapshot are
never an acceptable partial rollback.
