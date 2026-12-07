// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { SelectableEmbedTarget } from "@virgultum/core/adapters";
import type { MyoxusIconExportName } from "@myoxus/icons/names";
import { fuzzyMatchText } from "../../../utils/fuzzy-match";

export interface ParsedWikilinkQuery {
  readonly docQuery: string;
  readonly targetKind: "whole" | "section" | "subtree";
  readonly targetQuery: string;
  readonly alias?: string;
  /** True when `#` or `^` was typed to narrow to headings/blocks. */
  readonly hasTargetQualifier: boolean;
}

/**
 * Parses interactive wikilink / transclusion picker input:
 * - `Note` -> whole doc
 * - `Note|Alias` -> whole doc with custom display alias
 * - `Note#Heading|Alias` -> heading section with optional alias
 * - `Note#^block` or `Note^block` -> block subtree with optional alias
 * - `#Heading` or `^block` -> target inside the current document
 */
export function parseWikilinkQuery(raw: string): ParsedWikilinkQuery {
  const pipeIndex = raw.indexOf("|");
  const left = pipeIndex === -1 ? raw : raw.slice(0, pipeIndex);
  const rawAlias =
    pipeIndex === -1 ? undefined : raw.slice(pipeIndex + 1).trim();
  const alias = rawAlias && rawAlias.length > 0 ? rawAlias : undefined;

  const hashCaretIndex = left.indexOf("#^");
  if (hashCaretIndex !== -1) {
    return {
      docQuery: left.slice(0, hashCaretIndex).trim(),
      targetKind: "subtree",
      targetQuery: left.slice(hashCaretIndex + 2).trim(),
      alias,
      hasTargetQualifier: true,
    };
  }

  const hashIndex = left.indexOf("#");
  const caretIndex = left.indexOf("^");

  if (hashIndex !== -1 && (caretIndex === -1 || hashIndex < caretIndex)) {
    const afterHash = left.slice(hashIndex + 1);
    if (afterHash.startsWith("^")) {
      return {
        docQuery: left.slice(0, hashIndex).trim(),
        targetKind: "subtree",
        targetQuery: afterHash.slice(1).trim(),
        alias,
        hasTargetQualifier: true,
      };
    }
    return {
      docQuery: left.slice(0, hashIndex).trim(),
      targetKind: "section",
      targetQuery: afterHash.trim(),
      alias,
      hasTargetQualifier: true,
    };
  }

  if (caretIndex !== -1) {
    return {
      docQuery: left.slice(0, caretIndex).trim(),
      targetKind: "subtree",
      targetQuery: left.slice(caretIndex + 1).trim(),
      alias,
      hasTargetQualifier: true,
    };
  }

  return {
    docQuery: left.trim(),
    targetKind: "whole",
    targetQuery: "",
    alias,
    hasTargetQualifier: false,
  };
}

export interface RankedEmbedTarget {
  readonly target: SelectableEmbedTarget;
  readonly score: number;
  readonly highlights?: readonly (readonly [number, number])[];
}

export function filterEmbedTargets(
  targets: readonly SelectableEmbedTarget[],
  targetKind: "section" | "subtree",
  query: string,
): RankedEmbedTarget[] {
  const scoped = targets.filter((t) => t.selectionKind === targetKind);
  const trimmed = query.trim();
  if (!trimmed) {
    return scoped.map((target, index) => ({
      target,
      score: scoped.length - index,
    }));
  }

  const ranked: RankedEmbedTarget[] = [];
  for (const target of scoped) {
    const labelHit = fuzzyMatchText(target.label, trimmed);
    if (labelHit.matched) {
      ranked.push({
        target,
        score: labelHit.score + 50,
        highlights: labelHit.ranges,
      });
      continue;
    }
    const pathText = (target.headingPath ?? []).join(" / ");
    const pathHit = pathText ? fuzzyMatchText(pathText, trimmed) : null;
    if (pathHit?.matched) {
      ranked.push({ target, score: pathHit.score });
      continue;
    }
    if (target.blockId.toLowerCase().includes(trimmed.toLowerCase())) {
      ranked.push({ target, score: 30 });
    }
  }
  return ranked.sort((a, b) => b.score - a.score);
}

export function iconForEmbedTarget(
  target: SelectableEmbedTarget,
): MyoxusIconExportName {
  if (target.selectionKind === "section") {
    switch (target.headingLevel) {
      case 1:
        return "Heading1Icon";
      case 2:
        return "Heading2Icon";
      case 3:
        return "Heading3Icon";
      case 4:
        return "Heading4Icon";
      case 5:
        return "Heading5Icon";
      case 6:
        return "Heading6Icon";
      default:
        return "BlockLinkIcon";
    }
  }
  switch (target.flavour) {
    case "myoxus:list":
      return "BulletedListIcon";
    case "myoxus:code":
      return "CodeBlockIcon";
    case "myoxus:table":
      return "TableIcon";
    case "myoxus:image":
      return "ImageIcon";
    case "myoxus:callout":
      return "QuoteIcon";
    case "myoxus:table-of-contents":
      return "TocIcon";
    default:
      return "BlockIcon";
  }
}
