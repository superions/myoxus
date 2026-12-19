// SPDX-License-Identifier: AGPL-3.0-or-later

import type { MermaidXyTextForm } from "../source-document.js";
import { mermaidXyTextFitsForm } from "../source-document.js";
import type {
  MermaidXyCommandSelection,
  MermaidXyCommandValidation,
} from "./types.js";

/**
 * Resolves a valid Mermaid XY text form, preserving `preferred` when possible
 * and upgrading to `"quoted"` whenever characters such as umlauts, currency
 * symbols or punctuation do not fit `"plain"`.
 */
export function resolveXyTextForm(
  text: string,
  preferred?: MermaidXyTextForm,
): MermaidXyTextForm {
  const form: MermaidXyTextForm =
    preferred === "markdown" ? "quoted" : (preferred ?? "plain");
  if (mermaidXyTextFitsForm(text, form)) return form;
  if (form !== "quoted" && mermaidXyTextFitsForm(text, "quoted"))
    return "quoted";
  return form;
}

export function validXyCommand(
  selectionAfter: MermaidXyCommandSelection,
): MermaidXyCommandValidation {
  return { code: "xy.ok", selectionAfter, valid: true };
}

export function invalidXyCommand(
  code: string,
  selectionAfter: MermaidXyCommandSelection = { kind: "diagram" },
): MermaidXyCommandValidation {
  return { code, selectionAfter, valid: false };
}

export function finiteXyNumber(value: number) {
  return Number.isFinite(value);
}

export function normalizedXyText(value: string) {
  return value.trim().replace(/[\t ]{2,}/g, " ");
}

export function changesXyOrder(
  ids: readonly string[],
  id: string,
  beforeId?: string,
) {
  if (beforeId === id) return false;
  const previousIndex = ids.indexOf(id);
  if (previousIndex < 0) return false;
  const remaining = ids.filter((candidate) => candidate !== id);
  const target = beforeId ? remaining.indexOf(beforeId) : remaining.length;
  if (target < 0) return false;
  return target !== previousIndex;
}
