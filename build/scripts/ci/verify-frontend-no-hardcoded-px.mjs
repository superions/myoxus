#!/usr/bin/env node
// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026 Daniel Scharf and Myoxus contributors

import { existsSync, readdirSync, readFileSync, statSync } from "node:fs";
import { relative, resolve } from "node:path";
import { fileURLToPath } from "node:url";

/**
 * Permanent zero-tolerance static ratchet ceiling for disallowed UI-chrome
 * pixel findings across desktop Web, Shared Core, UI Facade, and Admin.
 *
 * Locked at 0 after PX10-10; new UI code must use Mantine theme tokens,
 * semantic Facade sizes, or fluid/relative CSS units (`rem`, `%`, `min()`,
 * `clamp()`).
 */
export const MAX_FINDINGS = 0;

export const SCAN_ROOTS = [
  "client/libs/ui-facade/src",
  "client/libs/core/src",
  "client/web/workspaces/web/src",
  "client/admin/workspaces/admin/src",
];

const SCANNED_EXTENSIONS = new Set([".css", ".ts", ".tsx"]);

const IGNORED_PATH_PARTS = new Set([
  ".git",
  ".turbo",
  ".yarn",
  "coverage",
  "dist",
  "generated",
  "node_modules",
  "playwright-report",
  "test-results",
]);

const IGNORED_PATH_FRAGMENTS = ["/__fixtures__/", "/__mocks__/", "/__tests__/"];

const IGNORED_FILE_SUFFIXES = [
  ".spec.ts",
  ".spec.tsx",
  ".test.ts",
  ".test.tsx",
  ".stories.ts",
  ".stories.tsx",
];

const ALLOWED_PATH_PREFIXES = [
  // Mobile native Capacitor surfaces are outside desktop UI chrome scope.
  "client/libs/core/src/mobile/",
];

/**
 * Narrow documented technical exceptions (SVG/chart/canvas/PDF/model/macOS
 * traffic-light geometry). Ordinary UI chrome must never be added here.
 */
const ALLOWED_EXACT_PATHS = new Set([
  // SVG / data-view chart renderers (scatter-point-editor.tsx is intentionally NOT listed)
  "client/libs/ui-facade/src/data-views/charts/charts.css",
  "client/libs/ui-facade/src/data-views/charts/composite-chart.tsx",
  "client/libs/ui-facade/src/data-views/charts/sankey-chart.tsx",
  "client/libs/ui-facade/src/data-views/charts/scatter-chart.tsx",
  "client/libs/ui-facade/src/data-views/charts/treemap-chart.tsx",
  "client/libs/ui-facade/src/data-views/gantt/gantt.css",
  "client/libs/ui-facade/src/data-views/gantt/gantt-task.tsx",
  "client/libs/ui-facade/src/data-views/journey/journey.css",
  "client/libs/ui-facade/src/data-views/journey/journey-map.tsx",
  "client/libs/ui-facade/src/data-views/journey/journey-score-path.tsx",
  "client/libs/ui-facade/src/data-views/packet/packet.css",
  "client/libs/core/src/desktop/pages/workspace/diagrams/diagram-preview.tsx",

  // Canvas / Edgeless / Slide / Graph / PDF / Export / Caret / Filter geometry
  "client/libs/core/src/components/hooks/use-blur-root.ts",
  "client/libs/core/src/editor/ai/blocks/ai-chat-block/ai-chat-edgeless-block.ts",
  "client/libs/core/src/editor/ai/engine/editor-context.tsx",
  "client/libs/core/src/editor/ai/engine/copilot-dock.ts",
  "client/libs/core/src/editor/ai/slides/slide-builder.ts",
  "client/libs/core/src/editor/ai/mini-mindmap/preview.tsx",
  "client/libs/core/src/editor/view-extensions/editor-view/editor-chrome/canvas-dock-tools.tsx",
  "client/libs/core/src/editor/view-extensions/editor-view/editor-chrome/canvas-toolbar.tsx",
  "client/libs/core/src/editor/view-extensions/editor-view/editor-chrome/canvas-templates.tsx",
  "client/libs/core/src/editor/view-extensions/editor-view/editor-chrome/presentation-authoring/controller.ts",
  "client/libs/core/src/editor/attachment-viewer/pdf/viewer.tsx",
  "client/libs/core/src/components/hooks/myoxus/page-export-actions.ts",
  "client/libs/core/src/editor/virgultum/doc-editor/page-slash-registry.ts",
  "client/libs/core/src/editor/virgultum/doc-editor/page-slash.tsx",
  "client/libs/core/src/modules/document-graph/visual/graph-layout.ts",

  // Native macOS Electron traffic-light reserve (asserted in app-tab-strip.spec.tsx)
  "client/libs/ui-facade/src/shell/app-tab-strip.tsx",
]);

const CSS_PX_REGEX = /(?<![A-Za-z0-9_-])(-?\d+(?:\.\d+)?)px(?![A-Za-z0-9_-])/gi;

const JSX_NUMERIC_LAYOUT_PROP_REGEX =
  /(?<![A-Za-z0-9_-])(w|h|miw|maw|mih|mah|width|height|minWidth|maxWidth|minHeight|maxHeight|drawerSize|leftSectionWidth|gap|p|px|py|pt|pb|pl|pr|m|mx|my|mt|mb|ml|mr)\s*=\s*\{\s*(-?\d+(?:\.\d+)?)\s*\}/g;

const STYLE_NUMERIC_PROP_REGEX =
  /(?<![A-Za-z0-9_$])(width|height|minWidth|maxWidth|minHeight|maxHeight|gap|rowGap|columnGap|margin|marginTop|marginRight|marginBottom|marginLeft|marginInline|marginInlineStart|marginInlineEnd|marginBlock|marginBlockStart|marginBlockEnd|padding|paddingTop|paddingRight|paddingBottom|paddingLeft|paddingInline|paddingInlineStart|paddingInlineEnd|paddingBlock|paddingBlockStart|paddingBlockEnd)\s*:\s*(-?\d+(?:\.\d+)?)(?=\s*[,}\n\r;])/g;

const COMBOBOX_TOP_LEVEL_WIDTH_REGEX =
  /(?<![A-Za-z0-9_$])width\s*:\s*(-?\d+(?:\.\d+)?)(?=\s*[,}\n\r;])/g;

const DEFAULT_NUMERIC_UI_WIDTH_REGEX =
  /(?<![A-Za-z0-9_$])width\s*=\s*(-?\d+(?:\.\d+)?)(?=\s*[,}\n\r)])/g;

const REGEX_PREFIX_CHARS = new Set([
  "",
  "=",
  "(",
  "[",
  "{",
  ",",
  ";",
  ":",
  "!",
  "&",
  "|",
  "?",
  "+",
  "-",
  "*",
  "%",
  "^",
  "~",
]);

const REGEX_PREFIX_KEYWORDS = new Set([
  "return",
  "case",
  "throw",
  "in",
  "of",
  "typeof",
  "void",
  "delete",
  "yield",
  "await",
  "new",
  "else",
  "do",
]);

// Hairlines & outlines: 0px..2px (including fractional sub-2px hairlines like 0.5px / 1.5px).
function isAllowedHairline(rawNumber) {
  const value = Math.abs(Number(rawNumber));
  return value <= 2;
}

function extensionOf(filePath) {
  const name = filePath.split(/[\\/]/).pop() ?? "";
  const dot = name.lastIndexOf(".");
  return dot === -1 ? "" : name.slice(dot);
}

function normalizedRel(rootDir, filePath) {
  return relative(rootDir, filePath).replaceAll("\\", "/");
}

export function isIgnoredPath(rel) {
  const parts = rel.split("/");
  if (parts.some((part) => IGNORED_PATH_PARTS.has(part))) return true;
  if (IGNORED_FILE_SUFFIXES.some((suffix) => rel.endsWith(suffix))) return true;
  if (IGNORED_PATH_FRAGMENTS.some((fragment) => rel.includes(fragment)))
    return true;
  if (ALLOWED_PATH_PREFIXES.some((prefix) => rel.startsWith(prefix)))
    return true;
  return ALLOWED_EXACT_PATHS.has(rel);
}

function lineFor(source, index) {
  let line = 1;
  for (let i = 0; i < index; i += 1) {
    if (source.charCodeAt(i) === 10) line += 1;
  }
  return line;
}

function lineSlice(source, index) {
  const start = source.lastIndexOf("\n", index) + 1;
  const end = source.indexOf("\n", index);
  return source.slice(start, end === -1 ? source.length : end);
}

/**
 * Strip CSS block comments while preserving exact UTF-16 code-unit indices and
 * line breaks, without corrupting string literals.
 */
function stripCssComments(source) {
  const chars = source.split("");
  const len = chars.length;
  let i = 0;
  let state = "code"; // code | single | double | block-comment

  while (i < len) {
    const ch = chars[i];
    const next = i + 1 < len ? chars[i + 1] : "";

    if (state === "block-comment") {
      if (ch === "*" && next === "/") {
        chars[i] = " ";
        chars[i + 1] = " ";
        state = "code";
        i += 2;
        continue;
      }
      if (ch !== "\n") chars[i] = " ";
      i += 1;
      continue;
    }

    if (state === "single") {
      if (ch === "\\" && i + 1 < len) {
        i += 2;
        continue;
      }
      if (ch === "'" || ch === "\n") state = "code";
      i += 1;
      continue;
    }

    if (state === "double") {
      if (ch === "\\" && i + 1 < len) {
        i += 2;
        continue;
      }
      if (ch === '"' || ch === "\n") state = "code";
      i += 1;
      continue;
    }

    if (ch === "/" && next === "*") {
      chars[i] = " ";
      chars[i + 1] = " ";
      state = "block-comment";
      i += 2;
      continue;
    }
    if (ch === '"') state = "double";
    else if (ch === "'") state = "single";
    i += 1;
  }

  return chars.join("");
}

/**
 * Attempt to find the closing `/` of a single-line JS/TS regex literal starting
 * at `start` (where `source[start] === '/'`). Returns the end index (including
 * flags) or `-1` if no valid single-line regex literal starts here.
 */
function scanRegexLiteralEnd(source, start) {
  const len = source.length;
  let i = start + 1;
  if (i >= len || source[i] === "\n" || source[i] === "/" || source[i] === "*")
    return -1;
  let inCharClass = false;
  while (i < len) {
    const ch = source[i];
    if (ch === "\n" || ch === "\r") return -1;
    if (ch === "\\") {
      i += 2;
      continue;
    }
    if (inCharClass) {
      if (ch === "]") inCharClass = false;
      i += 1;
      continue;
    }
    if (ch === "[") {
      inCharClass = true;
      i += 1;
      continue;
    }
    if (ch === "/") {
      i += 1;
      while (i < len && /[a-z]/i.test(source[i])) i += 1;
      return i;
    }
    i += 1;
  }
  return -1;
}

/**
 * Single-pass UTF-16-index-preserving JS/TS/TSX lexer.
 *
 * Returns:
 * - `stripped`: comments replaced with spaces (preserving `\n` and exact offsets)
 * - `masked`: comments, string/template quasi contents, and regex bodies replaced
 *   with spaces so structural rules (Rules 2-4) never misread literal contents
 * - `stringLiterals`: `{ start, valueStart, value }` for quoted strings and
 *   individual template literal quasis (supporting arbitrary `${...}` nesting)
 * - `openToClose` / `closeToOpen`: exact `{` <-> `}` matching maps
 * - `braceParent`: map from each `{` index to its immediately enclosing `{` index (or `-1`)
 */
export function tokenizeTsSource(source) {
  const len = source.length;
  const stripped = source.split("");
  const masked = source.split("");
  const stringLiterals = [];
  const openToClose = new Map();
  const closeToOpen = new Map();
  const braceParent = new Map();

  const braceStack = [];
  // Stack entries track `{ braceDepthAtStart }` for active template `${...}` expressions.
  const templateStack = [];

  let i = 0;
  let state = "code"; // code | line-comment | block-comment | template
  let lastToken = "";
  let quasiStart = -1;
  let quasiValueStart = -1;

  const blankRange = (arr, from, to) => {
    for (let k = from; k < to; k += 1) {
      if (arr[k] !== "\n") arr[k] = " ";
    }
  };

  while (i < len) {
    const ch = source[i];
    const next = i + 1 < len ? source[i + 1] : "";

    if (state === "line-comment") {
      if (ch === "\n") {
        state = "code";
      } else {
        stripped[i] = " ";
        masked[i] = " ";
      }
      i += 1;
      continue;
    }

    if (state === "block-comment") {
      if (ch === "*" && next === "/") {
        stripped[i] = " ";
        stripped[i + 1] = " ";
        masked[i] = " ";
        masked[i + 1] = " ";
        state = "code";
        i += 2;
        continue;
      }
      if (ch !== "\n") {
        stripped[i] = " ";
        masked[i] = " ";
      }
      i += 1;
      continue;
    }

    if (state === "template") {
      if (ch === "\\" && i + 1 < len) {
        if (masked[i] !== "\n") masked[i] = " ";
        if (masked[i + 1] !== "\n") masked[i + 1] = " ";
        i += 2;
        continue;
      }
      if (ch === "`") {
        if (quasiValueStart !== -1) {
          stringLiterals.push({
            start: quasiStart,
            valueStart: quasiValueStart,
            value: source.slice(quasiValueStart, i),
          });
        }
        quasiStart = -1;
        quasiValueStart = -1;
        state = "code";
        lastToken = "`";
        i += 1;
        continue;
      }
      if (ch === "$" && next === "{") {
        if (quasiValueStart !== -1) {
          stringLiterals.push({
            start: quasiStart,
            valueStart: quasiValueStart,
            value: source.slice(quasiValueStart, i),
          });
        }
        quasiStart = -1;
        quasiValueStart = -1;
        const braceIdx = i + 1;
        braceParent.set(
          braceIdx,
          braceStack.length > 0 ? braceStack[braceStack.length - 1] : -1,
        );
        braceStack.push(braceIdx);
        templateStack.push(braceIdx);
        state = "code";
        lastToken = "{";
        i += 2;
        continue;
      }
      if (ch !== "\n") masked[i] = " ";
      i += 1;
      continue;
    }

    // state === "code"
    if (ch === "/" && next === "/") {
      stripped[i] = " ";
      stripped[i + 1] = " ";
      masked[i] = " ";
      masked[i + 1] = " ";
      state = "line-comment";
      i += 2;
      continue;
    }
    if (ch === "/" && next === "*") {
      stripped[i] = " ";
      stripped[i + 1] = " ";
      masked[i] = " ";
      masked[i + 1] = " ";
      state = "block-comment";
      i += 2;
      continue;
    }

    // Quoted strings ("..." or '...')
    if (
      ch === '"' ||
      (ch === "'" && (i === 0 || !/[A-Za-z0-9_]/.test(source[i - 1])))
    ) {
      const quote = ch;
      const start = i;
      i += 1;
      while (i < len && source[i] !== quote && source[i] !== "\n") {
        if (source[i] === "\\" && i + 1 < len) i += 2;
        else i += 1;
      }
      if (i < len && source[i] === quote) {
        stringLiterals.push({
          start,
          valueStart: start + 1,
          value: source.slice(start + 1, i),
        });
        blankRange(masked, start + 1, i);
        lastToken = quote;
        i += 1;
      }
      continue;
    }

    // Template literal start
    if (ch === "`") {
      quasiStart = i;
      quasiValueStart = i + 1;
      state = "template";
      i += 1;
      continue;
    }

    // Single-line JS/TS regex literal (never after `<` or before `>`, only at expression start)
    if (
      ch === "/" &&
      next !== ">" &&
      (i === 0 || source[i - 1] !== "<") &&
      (REGEX_PREFIX_CHARS.has(lastToken) ||
        REGEX_PREFIX_KEYWORDS.has(lastToken))
    ) {
      const regexEnd = scanRegexLiteralEnd(source, i);
      if (regexEnd !== -1) {
        blankRange(masked, i + 1, regexEnd);
        lastToken = "/";
        i = regexEnd;
        continue;
      }
    }

    if (ch === "{") {
      braceParent.set(
        i,
        braceStack.length > 0 ? braceStack[braceStack.length - 1] : -1,
      );
      braceStack.push(i);
      lastToken = "{";
      i += 1;
      continue;
    }

    if (ch === "}") {
      const openIdx = braceStack.pop();
      if (openIdx !== undefined) {
        openToClose.set(openIdx, i);
        closeToOpen.set(i, openIdx);
        if (
          templateStack.length > 0 &&
          templateStack[templateStack.length - 1] === openIdx
        ) {
          templateStack.pop();
          quasiStart = i;
          quasiValueStart = i + 1;
          state = "template";
          i += 1;
          continue;
        }
      }
      lastToken = "}";
      i += 1;
      continue;
    }

    if (/[A-Za-z_$]/.test(ch)) {
      const start = i;
      i += 1;
      while (i < len && /[A-Za-z0-9_$]/.test(source[i])) i += 1;
      lastToken = source.slice(start, i);
      continue;
    }

    if (/[0-9]/.test(ch)) {
      i += 1;
      while (i < len && /[0-9._]/.test(source[i])) i += 1;
      lastToken = "0";
      continue;
    }

    if (!/\s/.test(ch)) {
      lastToken = ch;
    }
    i += 1;
  }

  return {
    stripped: stripped.join(""),
    masked: masked.join(""),
    stringLiterals,
    openToClose,
    closeToOpen,
    braceParent,
  };
}

function isExemptStringPxContext(stripped, literalStart, literalValue) {
  const before = stripped.slice(Math.max(0, literalStart - 80), literalStart);
  // IntersectionObserver rootMargin strings (e.g. `rootMargin: "200px 0px"` or `PREFETCH_ROOT_MARGIN = "320px 0px"`).
  if (/(?:rootMargin|ROOT_MARGIN)\s*[:=]\s*$/.test(before)) {
    return true;
  }
  // User-visible option label strings (e.g., `{ value: ..., label: "8px" }`).
  if (
    /\blabel\s*:\s*$/.test(before) &&
    /^\d+(?:\.\d+)?px$/i.test(literalValue.trim())
  ) {
    return true;
  }
  return false;
}

/**
 * Determine the enclosing JSX opening tag name for a prop match at `index` on
 * comment-and-string-masked source, handling generic type arguments (`<Foo<Bar> ...>`).
 */
function enclosingJsxTagName(masked, index) {
  const windowStart = Math.max(0, index - 1600);
  let braceDepth = 0;
  let parenDepth = 0;
  let angleDepth = 0;
  for (let i = index - 1; i >= windowStart; i -= 1) {
    const ch = masked[i];
    if (ch === "}") {
      braceDepth += 1;
    } else if (ch === "{") {
      if (braceDepth > 0) braceDepth -= 1;
    } else if (ch === ")") {
      parenDepth += 1;
    } else if (ch === "(") {
      if (parenDepth > 0) parenDepth -= 1;
    } else if (braceDepth === 0 && parenDepth === 0) {
      if (ch === ">") {
        // Skip arrow tokens (`=>`).
        if (i > 0 && masked[i - 1] === "=") {
          i -= 1;
          continue;
        }
        // Check whether this `>` closes a TypeScript generic `<Foo<Bar>` argument
        // rather than a previous JSX tag.
        let genericDepth = 1;
        let scan = i - 1;
        let genericOpen = -1;
        while (scan >= windowStart && genericDepth > 0) {
          if (masked[scan] === ">") {
            if (scan > 0 && masked[scan - 1] === "=") {
              scan -= 2;
              continue;
            }
            genericDepth += 1;
          } else if (masked[scan] === "<") {
            genericDepth -= 1;
            if (genericDepth === 0) {
              genericOpen = scan;
              break;
            }
          }
          scan -= 1;
        }
        if (genericOpen > 0 && /[A-Za-z0-9_$.]/.test(masked[genericOpen - 1])) {
          i = genericOpen;
          continue;
        }
        return null;
      }
      if (ch === "<") {
        if (angleDepth > 0) {
          angleDepth -= 1;
          continue;
        }
        const tail = masked.slice(i + 1, Math.min(masked.length, i + 80));
        const match = /^([A-Za-z][A-Za-z0-9_.-]*)(?=[\s/><])/.exec(tail);
        return match ? match[1] : null;
      }
    }
  }
  return null;
}

function mergeRanges(ranges) {
  if (ranges.length <= 1) return ranges;
  ranges.sort((a, b) => a[0] - b[0] || b[1] - a[1]);
  const merged = [ranges[0]];
  for (let i = 1; i < ranges.length; i += 1) {
    const prev = merged[merged.length - 1];
    const curr = ranges[i];
    if (curr[0] <= prev[1]) {
      prev[1] = Math.max(prev[1], curr[1]);
    } else {
      merged.push(curr);
    }
  }
  return merged;
}

/**
 * Collect character ranges `[start, end]` of style-bearing object literals for Rule #3:
 * - JSX `style={{ ... }}` and Mantine `styles={{ ... }}`
 * - Nested `style: { ... }` and `styles: { ... }`
 * - Typed `CSSProperties` declarations (`: CSSProperties = { ... }`, `satisfies`/`as CSSProperties`)
 *
 * `comboboxProps={{ ... }}` is returned separately so only direct top-level `width`
 * properties are checked (never nested Floating UI `middlewares: { flip: { padding: 8 } }`).
 */
function collectStyleObjectRanges(masked, openToClose, closeToOpen) {
  const styleRanges = [];
  const comboboxOpenBraces = [];

  const pushByOpen = (openBrace) => {
    const closeBrace = openToClose.get(openBrace);
    if (closeBrace !== undefined && closeBrace > openBrace) {
      styleRanges.push([openBrace, closeBrace + 1]);
    }
  };

  // 1. JSX `style={{ ... }}` and Mantine `styles={{ ... }}`
  for (const match of masked.matchAll(
    /(?<![A-Za-z0-9_-])styles?\s*=\s*\{\s*\{/g,
  )) {
    pushByOpen((match.index ?? 0) + match[0].length - 1);
  }

  // 2. JSX `comboboxProps={{ ... }}` (top-level width checked separately)
  for (const match of masked.matchAll(
    /(?<![A-Za-z0-9_-])comboboxProps\s*=\s*\{\s*\{/g,
  )) {
    const openBrace = (match.index ?? 0) + match[0].length - 1;
    const closeBrace = openToClose.get(openBrace);
    if (closeBrace !== undefined && closeBrace > openBrace) {
      comboboxOpenBraces.push([openBrace, closeBrace + 1]);
    }
  }

  // 3. Nested `style: { ... }` and `styles: { ... }`
  for (const match of masked.matchAll(/(?<![A-Za-z0-9_$])styles?\s*:\s*\{/g)) {
    pushByOpen((match.index ?? 0) + match[0].length - 1);
  }

  // 4. Typed `CSSProperties` declarations (`: React.CSSProperties = { ... }`)
  for (const match of masked.matchAll(
    /:\s*(?:React\.)?CSSProperties\s*=\s*\{/g,
  )) {
    pushByOpen((match.index ?? 0) + match[0].length - 1);
  }

  // 5. `satisfies CSSProperties` / `as CSSProperties` (including optional `as const`)
  for (const match of masked.matchAll(
    /\}\s*(?:as\s+const\s+)?(?:satisfies|as)\s+(?:React\.)?CSSProperties\b/g,
  )) {
    const closeBrace = match.index ?? -1;
    const openBrace = closeToOpen.get(closeBrace);
    if (openBrace !== undefined && closeBrace > openBrace) {
      styleRanges.push([openBrace, closeBrace + 1]);
    }
  }

  return {
    styleRanges: mergeRanges(styleRanges),
    comboboxRanges: comboboxOpenBraces,
  };
}

/**
 * Find the innermost `{` enclosing `pos` using the precomputed brace pairs.
 */
function findEnclosingOpenBrace(masked, pos, openToClose) {
  let bestOpen = -1;
  for (const [open, close] of openToClose) {
    if (open < pos && pos < close && open > bestOpen) {
      bestOpen = open;
    }
  }
  return bestOpen;
}

/**
 * Scan one file's source text and return structured findings.
 */
export function scanSource(relPath, rawSource) {
  const findings = [];
  if (isIgnoredPath(relPath)) return findings;

  const ext = extensionOf(relPath);
  if (!SCANNED_EXTENSIONS.has(ext)) return findings;

  const isCss = ext === ".css";

  const pushFinding = (rule, index, detail) => {
    findings.push({
      path: relPath,
      line: lineFor(rawSource, index),
      rule,
      detail,
      snippet: lineSlice(rawSource, index).trim().slice(0, 140),
    });
  };

  if (isCss) {
    const stripped = stripCssComments(rawSource);
    for (const match of stripped.matchAll(CSS_PX_REGEX)) {
      if (isAllowedHairline(match[1])) continue;
      pushFinding("css-hardcoded-px", match.index ?? 0, match[0]);
    }
    return findings;
  }

  const { stripped, masked, stringLiterals, openToClose, closeToOpen } =
    tokenizeTsSource(rawSource);

  // Rule 1: css-hardcoded-px inside string literals and template quasis in .ts/.tsx
  for (const literal of stringLiterals) {
    if (!/px/i.test(literal.value)) continue;
    if (isExemptStringPxContext(stripped, literal.start, literal.value)) {
      continue;
    }
    for (const match of literal.value.matchAll(CSS_PX_REGEX)) {
      if (isAllowedHairline(match[1])) continue;
      const absIndex = literal.valueStart + (match.index ?? 0);
      pushFinding("css-hardcoded-px", absIndex, match[0]);
    }
  }

  // Rule 2: jsx-numeric-layout-prop (in .tsx files, scanned on literal-masked source)
  if (ext === ".tsx") {
    for (const match of masked.matchAll(JSX_NUMERIC_LAYOUT_PROP_REGEX)) {
      const propName = match[1];
      const numVal = match[2];
      if (isAllowedHairline(numVal)) continue;
      const idx = match.index ?? 0;
      const tagName = enclosingJsxTagName(masked, idx);
      if (!tagName) continue;
      // Exempt XYFlow `<Background gap={24} />` SVG pattern spacing.
      if (tagName === "Background" && propName === "gap") continue;
      pushFinding("jsx-numeric-layout-prop", idx, `${propName}={${numVal}}`);
    }
  }

  // Rule 3: style-numeric-layout-px strictly inside style/styles/CSSProperties/comboboxProps
  const { styleRanges, comboboxRanges } = collectStyleObjectRanges(
    masked,
    openToClose,
    closeToOpen,
  );
  for (const [start, end] of styleRanges) {
    const slice = masked.slice(start, end);
    for (const match of slice.matchAll(STYLE_NUMERIC_PROP_REGEX)) {
      const propName = match[1];
      const numVal = match[2];
      if (isAllowedHairline(numVal)) continue;
      pushFinding(
        "style-numeric-layout-px",
        start + (match.index ?? 0),
        `${propName}: ${numVal}`,
      );
    }
  }
  for (const [openBrace, end] of comboboxRanges) {
    const slice = masked.slice(openBrace, end);
    for (const match of slice.matchAll(COMBOBOX_TOP_LEVEL_WIDTH_REGEX)) {
      const numVal = match[1];
      if (isAllowedHairline(numVal)) continue;
      const absIdx = openBrace + (match.index ?? 0);
      // Only match direct top-level `width` properties of `comboboxProps`, never nested objects
      // (such as Floating UI `middlewares: { ... }`). Nested `style: { ... }` is already in `styleRanges`.
      if (findEnclosingOpenBrace(masked, absIdx, openToClose) !== openBrace) {
        continue;
      }
      pushFinding("style-numeric-layout-px", absIdx, `width: ${numVal}`);
    }
  }

  // Rule 4: default-numeric-ui-width (`width = <N>` in UI component parameter destructuring)
  if (ext === ".tsx") {
    for (const match of masked.matchAll(DEFAULT_NUMERIC_UI_WIDTH_REGEX)) {
      const numVal = match[1];
      if (isAllowedHairline(numVal)) continue;
      const idx = match.index ?? 0;
      // Must be preceded by `{`, `,`, or `:` (destructuring property or alias), rejecting
      // `const width = 300`, `obj.width = 300`, and `(width = 300)`.
      const prevChar = masked.slice(0, idx).trimEnd().slice(-1);
      if (prevChar !== "{" && prevChar !== "," && prevChar !== ":") {
        continue;
      }
      const openBrace = findEnclosingOpenBrace(masked, idx, openToClose);
      if (openBrace === -1) continue;
      const beforeBrace = masked.slice(0, openBrace).trimEnd();
      if (!/[,(]$/.test(beforeBrace)) continue;
      pushFinding("default-numeric-ui-width", idx, `width = ${numVal}`);
    }
  }

  return findings;
}

function* walk(rootDir, dirPath) {
  const stat = statSync(dirPath);
  if (stat.isDirectory()) {
    for (const entry of readdirSync(dirPath)) {
      yield* walk(rootDir, resolve(dirPath, entry));
    }
    return;
  }
  if (!stat.isFile()) return;
  const rel = normalizedRel(rootDir, dirPath);
  if (isIgnoredPath(rel)) return;
  if (!SCANNED_EXTENSIONS.has(extensionOf(dirPath))) return;
  yield { abs: dirPath, rel };
}

export function scanRepository(rootDir = process.cwd(), roots = SCAN_ROOTS) {
  const findings = [];
  for (const root of roots) {
    const absRoot = resolve(rootDir, root);
    if (!existsSync(absRoot)) continue;
    for (const { abs, rel } of walk(rootDir, absRoot)) {
      const source = readFileSync(abs, "utf8");
      findings.push(...scanSource(rel, source));
    }
  }
  findings.sort((a, b) =>
    `${a.path}:${String(a.line).padStart(6, "0")}:${a.rule}`.localeCompare(
      `${b.path}:${String(b.line).padStart(6, "0")}:${b.rule}`,
    ),
  );
  return findings;
}

function runCli() {
  const rawArgs = process.argv.slice(2);
  const args = new Set(rawArgs);
  const checkMode = args.has("--check");
  const reportMode = args.has("--report") || !checkMode;
  const optionArgs = new Map(
    rawArgs
      .filter((arg) => arg.startsWith("--") && arg.includes("="))
      .map((arg) => {
        const [key, ...rest] = arg.slice(2).split("=");
        return [key, rest.join("=")];
      }),
  );

  const rootDir = optionArgs.has("root")
    ? resolve(optionArgs.get("root"))
    : process.cwd();

  let maxFindings = MAX_FINDINGS;
  if (optionArgs.has("max-findings")) {
    const raw = optionArgs.get("max-findings") ?? "";
    const parsed = Number(raw);
    if (raw.trim() === "" || !Number.isInteger(parsed) || parsed < 0) {
      console.error(`Invalid --max-findings value: ${raw}`);
      process.exit(2);
    }
    maxFindings = parsed;
  }

  const findings = scanRepository(rootDir);
  const byRule = new Map();
  for (const finding of findings) {
    byRule.set(finding.rule, (byRule.get(finding.rule) ?? 0) + 1);
  }

  if (reportMode) {
    console.log("frontend no-hardcoded-px inventory");
    console.log(`mode=${checkMode ? "check" : "report"}`);
    console.log(`findings=${findings.length}`);
    console.log(`max_findings=${maxFindings}`);
    for (const [rule, count] of [...byRule.entries()].sort()) {
      console.log(`${rule}: ${count}`);
    }
    for (const finding of findings) {
      console.log(
        `${finding.rule}\t${finding.path}:${finding.line}\t${finding.detail}\t${finding.snippet}`,
      );
    }
  }

  if (checkMode && findings.length > maxFindings) {
    console.error(
      `frontend no-hardcoded-px check failed: ${findings.length} findings exceeds MAX_FINDINGS=${maxFindings}`,
    );
    if (!reportMode) {
      for (const finding of findings.slice(0, 40)) {
        console.error(
          `  ${finding.rule}\t${finding.path}:${finding.line}\t${finding.detail}\t${finding.snippet}`,
        );
      }
      if (findings.length > 40) {
        console.error(
          `  ... and ${findings.length - 40} more (run with --report for the full list)`,
        );
      }
    }
    process.exit(1);
  }

  if (checkMode && !reportMode) {
    console.log(
      `frontend no-hardcoded-px check passed: ${findings.length} findings <= MAX_FINDINGS=${maxFindings}`,
    );
  }
}

const isDirectEntry =
  process.argv[1] &&
  resolve(process.argv[1]) === fileURLToPath(import.meta.url);

if (isDirectEntry) {
  runCli();
}
