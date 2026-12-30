// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  createMyoxusHotkeyHandler,
  type MyoxusHotkey,
} from "@myoxus/ui-facade";

import type { LiveData } from "@myoxus/infra";

import type { WorkbenchView } from "../workbench";
import type { FindFocusRequest } from "./session";
import type { FindMatch, FindMode, FindOptions, ReplaceSummary } from "./types";

/**
 * Host-neutral Find & Replace controller contract used by `FindReplaceSidecard`,
 * `FindReplacePanel`, and keyboard/command shortcuts outside `EditorScope`.
 */
export interface FindReplaceController {
  readonly active$: LiveData<boolean>;
  readonly query$: LiveData<string>;
  readonly replacement$: LiveData<string>;
  readonly options$: LiveData<FindOptions>;
  readonly hasSelection$: LiveData<boolean>;
  readonly matches$: LiveData<readonly FindMatch[]>;
  readonly capped$: LiveData<boolean>;
  readonly activeIndex$: LiveData<number>;
  readonly otherModeMatchCount$?: LiveData<number>;
  readonly regexError$: LiveData<string | null>;
  readonly replaceExpanded$: LiveData<boolean>;
  readonly readonlyNotice$: LiveData<boolean>;
  readonly focusRequest$: LiveData<FindFocusRequest>;
  readonly mode$?: LiveData<FindMode | undefined>;
  setMode?(mode: FindMode): void;
  restoreFocus?(): void;
  activate(options?: {
    isJournal?: boolean;
    query?: string;
    expandReplace?: boolean;
    jump?: boolean;
    resetOptions?: boolean;
  }): void;
  deactivate(): void;
  syncContext(context: { isJournal?: boolean }): void;
  setQuery(query: string, opts?: { jump?: boolean }): void;
  setReplacement(replacement: string): void;
  toggleOption(key: keyof FindOptions): void;
  setReplaceExpanded(expanded: boolean): void;
  next(): void;
  previous(): void;
  selectIndex(index: number, opts?: { jump?: boolean }): void;
  replaceActive(): ReplaceSummary;
  replaceAll(): ReplaceSummary;
  refreshSelectionAvailability(opts?: {
    preserveLastWhenEmpty?: boolean;
  }): unknown;
  showReadonlyNotice(): void;
  clearReadonlyNotice(): void;
  requestFocus(target: "find" | "replace"): void;
  selectFirstInBlock?(blockId: string, opts?: { jump?: boolean }): boolean;
  selectFirstBodyMatch?(opts?: { jump?: boolean }): boolean;
}

const MAX_PREFILL_SELECTION_LENGTH = 200;

const MODAL_OR_VIEWER_SELECTOR = [
  '[role="dialog"]',
  '[aria-modal="true"]',
  '[data-testid="pdf-viewer"]',
  '[data-testid="pdf-viewer-embedded"]',
  '[data-testid="pdf-find-bar"]',
  '[data-myoxus-ui-role="pdf-preview"]',
].join(", ");

/**
 * Guard checked BEFORE `event.preventDefault()` so modal-owned Find bars
 * (such as the attachment/PDF viewer) and dialogs are never hijacked by
 * document or Electron find shortcuts.
 */
export function shouldIgnoreFindHotkey(event: KeyboardEvent): boolean {
  if (event.defaultPrevented || event.isComposing) return true;

  const targetEl = event.target instanceof Element ? event.target : null;
  if (targetEl?.closest(MODAL_OR_VIEWER_SELECTOR)) {
    return true;
  }

  const activeEl =
    typeof document !== "undefined" && document.activeElement instanceof Element
      ? document.activeElement
      : null;
  if (activeEl?.closest(MODAL_OR_VIEWER_SELECTOR)) {
    return true;
  }

  // Only block document-wide for open modal dialogs, not unrelated inline
  // or split-pane PDF viewers when focus is inside the document editor.
  if (
    typeof document !== "undefined" &&
    document.querySelector('[aria-modal="true"]')
  ) {
    return true;
  }

  return false;
}

/**
 * Capture a short single-line editor selection for `$mod+f` prefill, including
 * selections inside code-block / caption `<textarea>` elements, while ignoring
 * selections inside the Find & Replace dashlet itself.
 */
export function captureSingleLineSelection(
  maxLength = MAX_PREFILL_SELECTION_LENGTH,
): string | null {
  if (typeof window === "undefined") return null;

  let text = "";
  const activeEl =
    typeof document !== "undefined" ? document.activeElement : null;
  if (
    (activeEl instanceof HTMLTextAreaElement ||
      (activeEl instanceof HTMLInputElement && activeEl.type !== "password")) &&
    !activeEl.closest('[data-testid="find-replace-panel"]')
  ) {
    const start = activeEl.selectionStart;
    const end = activeEl.selectionEnd;
    if (start !== null && end !== null && end > start) {
      text = activeEl.value.slice(start, end);
    }
  }

  if (!text) {
    const sel = window.getSelection();
    if (!sel || sel.isCollapsed) return null;

    const anchorEl =
      sel.anchorNode instanceof Element
        ? sel.anchorNode
        : sel.anchorNode?.parentElement;
    if (anchorEl?.closest('[data-testid="find-replace-panel"]')) {
      return null;
    }

    text = sel.toString();
  }

  if (!text || text.trim().length === 0) return null;
  if (text.length > maxLength) return null;
  if (/[\r\n]/.test(text)) return null;
  return text;
}

export function openDocumentFind(params: {
  readonly view: Pick<WorkbenchView, "showTransientTool">;
  readonly findReplace: FindReplaceController;
  readonly expandReplace: boolean;
  readonly readonly: boolean;
  readonly captureSelection: boolean;
}): void {
  const { view, findReplace, expandReplace, readonly, captureSelection } =
    params;
  const selected = captureSelection ? captureSingleLineSelection() : null;
  // Snapshot any active editor selection before opening/focusing the Find input
  // collapses the browser's DOM selection inside contenteditable.
  findReplace.refreshSelectionAvailability();

  view.showTransientTool("find-replace");

  if (selected) {
    findReplace.setQuery(selected, { jump: true });
  }

  if (expandReplace) {
    if (readonly) {
      findReplace.setReplaceExpanded(false);
      findReplace.showReadonlyNotice();
      findReplace.requestFocus("find");
      return;
    }
    findReplace.setReplaceExpanded(true);
    findReplace.requestFocus(
      findReplace.query$.value.length > 0 ? "replace" : "find",
    );
    return;
  }

  findReplace.clearReadonlyNotice();
  findReplace.requestFocus("find");
}

function isMacPlatform(): boolean {
  const platform = typeof navigator === "object" ? navigator.platform : "";
  return /Mac|iPod|iPhone|iPad/.test(platform);
}

/**
 * Create the conditional document-level Find & Replace keydown handler via
 * `@myoxus/ui-facade`'s `createMyoxusHotkeyHandler`.
 */
export function createDocumentFindHotkeyListener(params: {
  readonly view: Pick<WorkbenchView, "showTransientTool">;
  readonly findReplace: FindReplaceController;
  readonly isReadonly: () => boolean;
}): (event: KeyboardEvent) => void {
  const handleFind = (event: KeyboardEvent) => {
    if (shouldIgnoreFindHotkey(event)) return;
    event.preventDefault();
    openDocumentFind({
      view: params.view,
      findReplace: params.findReplace,
      expandReplace: false,
      readonly: params.isReadonly(),
      captureSelection: true,
    });
  };

  const handleFindReplace = (event: KeyboardEvent) => {
    if (shouldIgnoreFindHotkey(event)) return;
    event.preventDefault();
    openDocumentFind({
      view: params.view,
      findReplace: params.findReplace,
      expandReplace: true,
      readonly: params.isReadonly(),
      captureSelection: true,
    });
  };

  const bindings: MyoxusHotkey[] = [
    ["$mod+f", handleFind],
    ["$mod+Shift+h", handleFindReplace],
  ];

  if (isMacPlatform()) {
    bindings.push(["Meta+Alt+f", handleFindReplace]);
  } else {
    bindings.push(["Ctrl+h", handleFindReplace]);
  }

  return createMyoxusHotkeyHandler(bindings);
}
