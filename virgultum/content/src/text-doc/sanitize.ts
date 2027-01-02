// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { parseRgbHex, type WordTextColor } from "./palettes";

export type WordUrlSanitizeResult =
  | { readonly ok: true; readonly href: string }
  | { readonly ok: false; readonly reason: string };

const MAX_URL_LENGTH = 8192;
const MAX_FONT_NAME_LENGTH = 120;
const BCP47_PATTERN = /^[A-Za-z]{2,8}(?:-[A-Za-z0-9]{1,8})*$/;

function hasControlChars(value: string): boolean {
  for (let i = 0; i < value.length; i++) {
    const code = value.charCodeAt(i);
    if (code <= 0x1f || code === 0x7f) {
      return true;
    }
  }
  return false;
}

function stripAsciiWhitespace(value: string): string {
  let out = "";
  for (const ch of value) {
    if (
      ch !== " " &&
      ch !== "\t" &&
      ch !== "\n" &&
      ch !== "\r" &&
      ch !== "\f" &&
      ch !== "\v"
    ) {
      out += ch;
    }
  }
  return out;
}

/**
 * Enforce the Edit Canvas URL scheme allowlist:
 * - Allows internal `#bookmark` anchors (non-empty, no whitespace/control chars)
 * - Allows `http:`, `https:`, and `mailto:`
 * - Rejects `javascript:`, `vbscript:`, `data:`, `file:`, `blob:`,
 *   protocol-relative `//...`, Windows UNC `\\...`, control characters,
 *   and all other schemes.
 */
export function sanitizeWordUrl(raw: string): WordUrlSanitizeResult {
  if (typeof raw !== "string") {
    return { ok: false, reason: "invalid_type" };
  }
  const trimmed = raw.trim();
  if (!trimmed) {
    return { ok: false, reason: "empty_url" };
  }
  if (trimmed.length > MAX_URL_LENGTH) {
    return { ok: false, reason: "url_too_long" };
  }
  if (hasControlChars(trimmed)) {
    return { ok: false, reason: "control_characters" };
  }

  // Reject Windows UNC paths and protocol-relative network paths.
  if (
    trimmed.startsWith("\\\\") ||
    trimmed.startsWith("//") ||
    trimmed.startsWith("/\\")
  ) {
    return { ok: false, reason: "network_path_rejected" };
  }

  // Internal document bookmark anchor.
  if (trimmed.startsWith("#")) {
    if (trimmed.length === 1 || /\s/.test(trimmed)) {
      return { ok: false, reason: "invalid_bookmark_anchor" };
    }
    return { ok: true, href: trimmed };
  }

  // Inspect scheme after removing any embedded ASCII whitespace so obfuscated
  // schemes cannot bypass scheme checks.
  const compact = stripAsciiWhitespace(trimmed);
  const schemeMatch = /^([a-zA-Z][a-zA-Z0-9+.-]*):/.exec(compact);
  if (!schemeMatch) {
    return { ok: false, reason: "missing_or_disallowed_scheme" };
  }

  const scheme = schemeMatch[1].toLowerCase();
  if (scheme !== "http" && scheme !== "https" && scheme !== "mailto") {
    return { ok: false, reason: `disallowed_scheme:${scheme}` };
  }

  if (scheme === "mailto") {
    const rest = trimmed.slice(trimmed.indexOf(":") + 1).trim();
    if (!rest || rest.startsWith("//") || /\s/.test(rest)) {
      return { ok: false, reason: "invalid_mailto" };
    }
    return { ok: true, href: `mailto:${rest}` };
  }

  try {
    const parsed = new URL(trimmed);
    const protocol = parsed.protocol.toLowerCase();
    if (protocol !== "http:" && protocol !== "https:") {
      return { ok: false, reason: `disallowed_scheme:${protocol}` };
    }
    if (!parsed.hostname) {
      return { ok: false, reason: "missing_hostname" };
    }
    return { ok: true, href: parsed.toString() };
  } catch {
    return { ok: false, reason: "malformed_url" };
  }
}

export function isSafeWordUrl(raw: string): boolean {
  return sanitizeWordUrl(raw).ok;
}

export function trySanitizeWordUrl(raw: string): string | null {
  const result = sanitizeWordUrl(raw);
  return result.ok ? result.href : null;
}

/**
 * Validate and normalize a single font family name before embedding it in a
 * quoted CSS `font-family` declaration. Rejects CSS injection metacharacters.
 */
export function sanitizeWordFontName(raw: string): string | null {
  if (typeof raw !== "string") return null;
  let trimmed = raw.trim();
  if (
    (trimmed.startsWith('"') && trimmed.endsWith('"')) ||
    (trimmed.startsWith("'") && trimmed.endsWith("'"))
  ) {
    trimmed = trimmed.slice(1, -1).trim();
  }
  if (!trimmed || trimmed.length > MAX_FONT_NAME_LENGTH) {
    return null;
  }
  if (hasControlChars(trimmed)) {
    return null;
  }
  if (/[;{}\\\\*()<>:"'/@]/.test(trimmed)) {
    return null;
  }
  const lower = trimmed.toLowerCase();
  if (
    lower.includes("expression(") ||
    lower.includes("url(") ||
    lower.includes("@import")
  ) {
    return null;
  }
  return trimmed;
}

/**
 * Quote a sanitized font name safely for React `style.fontFamily`.
 */
export function quoteCssFontName(raw: string): string | null {
  const clean = sanitizeWordFontName(raw);
  if (!clean) return null;
  return `"${clean}"`;
}

const GENERIC_FONT_FAMILIES = new Set([
  "serif",
  "sans-serif",
  "monospace",
  "cursive",
  "fantasy",
  "system-ui",
]);

/**
 * Build a sanitized CSS `font-family` string with safe quoted font names and
 * optional generic/named fallbacks.
 */
export function formatCssFontFamily(
  primaryFont: string | null | undefined,
  fallbacks: readonly string[] = ["sans-serif"],
): string {
  const parts: string[] = [];
  if (primaryFont) {
    const quoted = quoteCssFontName(primaryFont);
    if (quoted) parts.push(quoted);
  }
  for (const fb of fallbacks) {
    const trimmed = fb.trim();
    if (!trimmed) continue;
    if (GENERIC_FONT_FAMILIES.has(trimmed.toLowerCase())) {
      parts.push(trimmed.toLowerCase());
    } else {
      const quoted = quoteCssFontName(trimmed);
      if (quoted) parts.push(quoted);
    }
  }
  return parts.length > 0 ? parts.join(", ") : "inherit";
}

export function sanitizeWordBcp47Lang(raw: string): string | null {
  if (typeof raw !== "string") return null;
  const trimmed = raw.trim();
  if (!trimmed || trimmed.length > 35) return null;
  return BCP47_PATTERN.test(trimmed) ? trimmed : null;
}

export function sanitizeWordColor(raw: unknown): WordTextColor | null {
  if (raw === "Auto" || raw === "auto" || raw === "automatic") {
    return "Auto";
  }
  if (typeof raw === "string") {
    const parsed = parseRgbHex(raw);
    return parsed ? { Rgb: parsed } : null;
  }
  if (
    typeof raw === "object" &&
    raw !== null &&
    "Rgb" in raw &&
    Array.isArray((raw as { Rgb: unknown }).Rgb) &&
    (raw as { Rgb: unknown[] }).Rgb.length === 3
  ) {
    const tuple = (raw as { Rgb: unknown[] }).Rgb;
    if (
      tuple.every(
        (n) =>
          typeof n === "number" && Number.isInteger(n) && n >= 0 && n <= 255,
      )
    ) {
      return {
        Rgb: [tuple[0] as number, tuple[1] as number, tuple[2] as number],
      };
    }
  }
  return null;
}
