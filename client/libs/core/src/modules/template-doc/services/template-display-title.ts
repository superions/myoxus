// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

const PLACEHOLDER_PATTERN = /\{\{[^{}]+\}\}/;
const PRECEDED_PLACEHOLDER = / ?[·•—–\-|:/] ?\{\{[^{}]+\}\}/g;
const FOLLOWED_PLACEHOLDER = /\{\{[^{}]+\}\} ?[·•—–\-|:/] ?/g;
const BARE_PLACEHOLDER = /\{\{[^{}]+\}\}/g;
const PRECEDED_EMPTY_WRAPPER = / ?[·•—–\-|:/] ?(?:\( ?\)|\[ ?\])/g;
const FOLLOWED_EMPTY_WRAPPER = /(?<=^|[([]) ?(?:\( ?\)|\[ ?\]) ?[·•—–\-|:/] ?/g;
const BARE_EMPTY_WRAPPER = /\( ?\)|\[ ?\]/g;
const OUTER_SEPARATOR_CHARS = new Set([
  " ",
  "·",
  "•",
  "—",
  "–",
  "-",
  "|",
  ":",
  "/",
]);

function trimOuterSeparators(value: string): string {
  let start = 0;
  let end = value.length;
  while (start < end && OUTER_SEPARATOR_CHARS.has(value[start]!)) {
    start += 1;
  }
  while (end > start && OUTER_SEPARATOR_CHARS.has(value[end - 1]!)) {
    end -= 1;
  }
  return value.slice(start, end);
}

/**
 * Projects a raw template title into a clean human-readable display name by
 * stripping dynamic template placeholders (`{{date}}`, `{{input.*}}`, etc.)
 * together with adjacent title separators and now-empty `()`/`[]` wrappers.
 *
 * Only used for presentation (pickers, catalog cards/rows, settings triggers).
 * Persisted Yjs `prop:title`, template editor authoring inputs, and template
 * instantiation must keep the raw title intact so placeholder substitution
 * continues working automatically.
 */
export function formatTemplateDisplayTitle(rawTitle: string): string {
  const trimmed = rawTitle.trim();
  if (!trimmed || !PLACEHOLDER_PATTERN.test(trimmed)) {
    return trimmed;
  }

  let cleaned = trimmed.replace(/\s+/g, " ");
  let previous = "";
  while (cleaned !== previous) {
    previous = cleaned;
    cleaned = cleaned
      .replace(PRECEDED_PLACEHOLDER, "")
      .replace(FOLLOWED_PLACEHOLDER, "")
      .replace(BARE_PLACEHOLDER, "")
      .replace(PRECEDED_EMPTY_WRAPPER, "")
      .replace(FOLLOWED_EMPTY_WRAPPER, "")
      .replace(BARE_EMPTY_WRAPPER, "")
      .replace(/ {2,}/g, " ")
      .trim();
  }

  cleaned = trimOuterSeparators(cleaned).replace(/ {2,}/g, " ").trim();

  return cleaned || trimmed;
}
