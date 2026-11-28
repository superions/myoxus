// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { hasPendingAnnotationInput } from "@virgultum/core/adapters";
import { IS_MOBILE } from "@virgultum/core/primitives/env";
import { BLOCK_ID_ATTR, type BlockComponent } from "@virgultum/core/runtime";
import {
  INLINE_ROOT_ATTR,
  type InlineEditor,
  type InlineRootElement,
} from "@virgultum/core/runtime/inline";

import type { LinkedWidgetConfig } from "./document-link-sources.js";

export interface LinkedDocShowOptions {
  inlineEditor?: InlineEditor;
  primaryTriggerKey?: string;
  mode?: "desktop" | "mobile";
  addTriggerKey?: boolean;
}

export interface LinkedDocTriggerHost {
  isActive: () => boolean;
  config: Pick<
    LinkedWidgetConfig,
    "triggerKeys" | "convertTriggerKey" | "ignoreSelector" | "ignoreBlockTypes"
  >;
  getRange: () => Range | null;
  show: (options: LinkedDocShowOptions) => void;
}

export const DEFAULT_LINKED_DOC_TRIGGERS: [string, ...string[]] = [
  "@",
  "[[",
  "【【",
];

export const DEFAULT_IGNORED_LINK_SELECTORS =
  "edgeless-text-editor, edgeless-shape-text-editor, edgeless-group-title-editor, edgeless-frame-title-editor, edgeless-connector-label-editor";

/** Finds the first trigger token ending right at `caret`, or null. */
export function matchTriggerAtCaret(
  text: string,
  caret: number,
  triggers: readonly string[],
): { token: string; start: number } | null {
  for (const token of triggers) {
    const start = caret - token.length;
    if (start >= 0 && text.slice(start, caret) === token)
      return { token, start };
  }
  return null;
}

/** Evaluates `beforeInput` against triggers while skipping ignored blocks and `%%` annotations. */
export function handleLinkedDocBeforeInput(
  host: LinkedDocTriggerHost,
  ev: Event,
): void {
  if (host.isActive() || !(ev instanceof InputEvent) || ev.data === null)
    return;
  const range = host.getRange();
  if (!range?.collapsed) return;

  const node = range.commonAncestorContainer;
  const el = node instanceof Element ? node : node.parentElement;
  const cfg = host.config;
  if (!el || (cfg.ignoreSelector && el.closest(cfg.ignoreSelector))) return;

  const block = el.closest<BlockComponent>(`[${BLOCK_ID_ATTR}]`);
  if (!block || cfg.ignoreBlockTypes.includes(block.flavour)) return;

  const ed = el.closest<InlineRootElement>(
    `[${INLINE_ROOT_ATTR}]`,
  )?.inlineEditor;
  const caret = ed?.getInlineRange();
  if (!ed || !caret) return;

  // Keep unfinished `%%...` annotation input literal so it never hijacks `@`/`[[`.
  if (
    hasPendingAnnotationInput(
      block.model.text?.sliceToDelta(0, caret.index) ?? [],
    )
  )
    return;

  const hit = matchTriggerAtCaret(ed.yTextString, caret.index, cfg.triggerKeys);
  if (!hit) return;

  const key = cfg.convertTriggerKey ? cfg.triggerKeys[0] : hit.token;
  if (key !== hit.token) {
    ed.deleteText({ index: hit.start, length: hit.token.length });
    ed.insertText({ index: hit.start, length: 0 }, key);
    ed.setInlineRange({ index: hit.start + key.length, length: 0 });
  }

  void ed
    .waitForUpdate()
    .then(() =>
      host.show({
        inlineEditor: ed,
        primaryTriggerKey: key,
        mode: IS_MOBILE ? "mobile" : "desktop",
      }),
    )
    .catch(console.error);
}
