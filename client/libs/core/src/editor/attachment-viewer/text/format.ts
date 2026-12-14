// SPDX-License-Identifier: AGPL-3.0-or-later

const INERT_TEXT_MIMES = new Set([
  "text/plain",
  "text/csv",
  "application/json",
  "application/yaml",
  "text/yaml",
  "application/x-yaml",
  "application/xml",
  "text/xml",
  "text/html",
]);

/**
 * Classify a plain/structured text attachment for inert inline preview.
 *
 * Security invariant (fail-closed): `.html`, `.htm`, `.xml`, and `text/html`
 * MUST route to `"text"` (inert plain-text rendering via `TextAttachmentPreview`)
 * and never to active HTML, iframe, or DOM execution.
 */
export function textAttachmentFormat(name: string, mime: string) {
  const normalizedMime = mime.toLowerCase().split(";", 1)[0]?.trim() ?? "";
  if (/\.html?$/i.test(name) || normalizedMime === "text/html") {
    return "text";
  }
  if (
    /\.(md|markdown)$/i.test(name) ||
    /^text\/(markdown|x-markdown)$/i.test(normalizedMime)
  ) {
    return "markdown";
  }
  return /\.(txt|csv|json|ya?ml|xml)$/i.test(name) ||
    INERT_TEXT_MIMES.has(normalizedMime)
    ? "text"
    : null;
}
