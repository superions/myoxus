<!-- SPDX-License-Identifier: AGPL-3.0-or-later -->

# OKF v0.3 Bundle & Import/Export Reference

Summary of the Open Knowledge Format (OKF) v0.3 contract
([SPEC.md](https://github.com/open-knowledge-format/open-knowledge-format/blob/main/SPEC.md))
for authoring, reviewing, migrating, and importing/exporting file-based
knowledge bundles alongside Myoxus.

## 1. Bundle anatomy and reserved files

```text
bundle-root/
  index.md              # Optional root index; MAY carry bundle metadata frontmatter
  log.md                # Optional chronological change log; MUST NOT have frontmatter
  <concept>.md          # Concept if frontmatter has a non-empty `type`
  <subdirectory>/
    index.md            # Optional directory index; MUST NOT have frontmatter
    <concept>.md
```

- **Reserved filenames (`index.md`, `log.md`):** Never concepts at any level.
- **Concept detection:** A non-reserved `.md` file outside dot-paths whose YAML
  frontmatter defines a non-empty string `type`. Plain Markdown files without
  `type` (such as `README.md`, `AGENTS.md`, `SKILL.md`) are skipped by
  consumers without breaking conformance.
- **Assets:** Non-`.md` files (images, scripts, schemas, attesters). Never
  follow symlinks outside the bundle root.
- **Bundle-root `index.md` frontmatter keys:** `okf_version: "0.3"` (quoted
  string), `title`, one-sentence `description` (scope and when to use), and
  optional `license` (SPDX expression or in-bundle path). Preserve existing
  root `index.md` frontmatter when regenerating directory listings.
- **`log.md` rules:** No frontmatter; date headings `## YYYY-MM-DD`, newest
  date first.

## 2. YAML 1.2 frontmatter syntax and core fields

- Start with exact `---` on line 1 and close with exact `---`.
- Must parse as a YAML 1.2 mapping with **unique keys** (no duplicate keys) and
  no custom YAML tags.
- Quote timestamps, actors, and strings that look like numbers or booleans
  (`okf_version: "0.3"`). Preserve unknown keys and unchanged fields on edit.
- Name producer-specific extensions `x-<producer>-<name>`.

| Family                   | Keys                                                                                                                                                                        | Normative rules                                                                                                                                                                                                                                                                                                             |
| ------------------------ | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------- | --------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------------- |
| **Core**                 | `type` (required), `title`, `description`, `resource`, `tags`                                                                                                               | `tags` MUST be a YAML list (`[a, b]`); a scalar string is treated as a single tag (never comma-split). `description` is one sentence.                                                                                                                                                                                       |
| **Provenance**           | `sources[]` (`resource` required, `id`, `title`, `author`, `usage_count`, `last_modified`), `usage_window: { from, to }`                                                    | Cite individual claims with Markdown footnotes `[^id]` matching `sources[].id` (never positional `[^1]`). Pair every `usage_count` with a `usage_window`.                                                                                                                                                                   |
| **Trust**                | `generated: { by, at }`, `verified: [{ by, at }]`                                                                                                                           | `generated.by` is required inside `generated`; update `generated.at` only on semantic changes (not formatting/link fixes). Every `verified` entry requires both `by` and `at`. Keep verification history on updates.                                                                                                        |
| **Lifecycle**            | `status`, `superseded_by`, `stale_after`                                                                                                                                    | `status`: `draft` \| `stable` (default if omitted) \| `deprecated`. Unknown status values are not current. `superseded_by` is meaningful only with `status: deprecated`. `stale_after` is an absolute RFC 3339 instant (`now >= stale_after` ⇒ stale; malformed ⇒ stale). Omit `stale_after` when no review cycle is known. |
| **Attested Computation** | `type: Attested Computation`, `runtime` (required), `parameters[]` (`name`, `type`, `required`), `computation`, `executor: { resource, receipt }`, `attester: { resource }` | One standalone concept per sanctioned computation. Either `computation` file path OR exactly one fenced code block under heading `Computation` (not both). Never present a value as attested without both `runtime` and `attester` and a passing deterministic verdict.                                                     |

## 3. Timestamps, actors, paths, and links

- **Timestamps:** RFC 3339 `date-time` with offset (`"2026-12-06T14:00:00Z"`)
  or `full-date` (`"2026-12-06"`, meaning `00:00:00Z` UTC). Always use
  `date-time` for `generated.at` and `verified[].at`.
- **Actors:** `<producer>/<version>` (for agents/tools) or `<scheme>:<id>`
  (`human:`, `team:`, `process:`). Only `human:` yields `human-reviewed`.
- **Links vs. path fields:**
  - Body Markdown links (`[label](target)`) SHOULD be relative to the current
    file (`../tables/orders.md`). Wikilinks (`[[...]]`) are not OKF links.
  - Frontmatter path fields (`resource`, `sources[].resource`, `computation`,
    `executor.resource`, `attester.resource`, `superseded_by`) SHOULD start
    with `/` (resolved from the bundle root; bare paths resolve relative to the
    containing file in v0.3). Percent-encode spaces (`%20`).

## 4. Trust tiers and conflict precedence

A verification event is **current** only when `verified[].at >= generated.at`
(or when `generated` is absent).

1. No current event ⇒ **`unverified`** (report earlier events as verified
   before the last change).
2. Current events from non-`human:` actors only (`team:`, `process:`, agents) ⇒
   **`machine-confirmed`**.
3. At least one current `human:<id>` event ⇒ **`human-reviewed`**.

When two concepts conflict, the first difference wins:

1. Current status (`stable` or `draft`) over `deprecated` or unknown status.
2. Higher trust tier (`human-reviewed` > `machine-confirmed` > `unverified`).
3. Fresh over stale.
4. Later `generated.at`.

Always disclose conflicts, trust tiers, status, freshness, and gaps explicitly.

## 5. Migrating older bundles (v0.1 / v0.2 → v0.3)

- Add `okf_version: "0.3"`, `title`, and `description` to root `index.md`.
- Prefix root-relative path fields with `/`.
- Remove any frontmatter from `log.md` and subdirectory `index.md` files.
- Convert scalar/comma-separated `tags` to YAML lists.
- Replace v0.1 `timestamp` with `generated: { by, at }` when producer is known,
  and migrate `# Citations` body lists into `sources[]` + `[^id]` footnotes.
- Ensure every date-time includes an explicit timezone offset (`Z` or `±HH:MM`).
