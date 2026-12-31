// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorActionMenu } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/action-menu";
import { useI18n } from "@myoxus/i18n";
import type { WordDocSession } from "@virgultum/content/word-doc";
import type {
  EditorActionMenuControls,
  SelectionAction,
} from "@virgultum/editor/shared/services";
import { useMemo } from "react";
import { createPortal } from "react-dom";

import { readSelectedQuoteInDeltaSpace } from "./selection-ops";

const PX_TO_PT = 72 / 96;

export interface WordDocContextMenuPosition {
  readonly x: number;
  readonly y: number;
}

export interface WordDocContextMenuProps {
  readonly position: WordDocContextMenuPosition | null;
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly onClose: (restoreFocus?: boolean) => void;
  readonly onCut: () => void;
  readonly onCopy: () => void;
  readonly onPaste: () => void;
  readonly onToggleMark: (mark: "bold" | "italic" | "underline") => void;
  readonly onClearFormatting: () => void;
  readonly onOpenLinkEditor: (position: WordDocContextMenuPosition) => void;
  readonly onOpenTabsDialog: () => void;
}

/**
 * WordCraft right-click context menu reusing `EditorActionMenu` unmodified via
 * standalone `EditorActionMenuControls`, portaled to `document.body` so
 * ancestor transforms never offset viewport coordinates and keyed by anchor
 * position so consecutive right-clicks always re-anchor cleanly.
 *
 * Pre-wires the `"New comment"` entry directly against
 * `session.hasNewCommentHook()` / `session.requestNewComment(...)` so `WD-10c`
 * activates commenting without ever touching `context-menu.tsx`.
 */
export function WordDocContextMenu({
  position,
  session,
  activeStoryId,
  readonly,
  onClose,
  onCut,
  onCopy,
  onPaste,
  onToggleMark,
  onClearFormatting,
  onOpenLinkEditor,
  onOpenTabsDialog,
}: WordDocContextMenuProps) {
  const t = useI18n();
  const disabled = readonly || session.readonly;
  const hasCommentHook = session.hasNewCommentHook();

  const controls = useMemo<EditorActionMenuControls | null>(() => {
    if (!position) return null;
    const runAndClose =
      (fn: () => void, restoreFocus = true) =>
      () => {
        onClose(restoreFocus);
        fn();
      };

    const actions: SelectionAction[] = [
      {
        id: "word-doc-ctx-clipboard",
        label: "",
        disabled: false,
        actions: [
          {
            id: "word-doc-ctx-cut",
            label: t["com.myoxus.context-menu.cut"](),
            icon: "ScissorsIcon",
            showLabel: true,
            disabled,
            run: runAndClose(onCut),
          },
          {
            id: "word-doc-ctx-copy",
            label: t["Copy"](),
            icon: "CopyIcon",
            showLabel: true,
            disabled: false,
            run: runAndClose(onCopy),
          },
          {
            id: "word-doc-ctx-paste",
            label: t["com.myoxus.context-menu.paste"](),
            icon: "PasteIcon",
            showLabel: true,
            disabled,
            run: runAndClose(onPaste),
          },
        ],
      },
      {
        id: "word-doc-ctx-format",
        label: "",
        disabled: false,
        actions: [
          {
            id: "word-doc-ctx-bold",
            label: t["Bold"](),
            icon: "BoldIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("bold")),
          },
          {
            id: "word-doc-ctx-italic",
            label: t["com.myoxus.keyboardShortcuts.italic"](),
            icon: "ItalicIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("italic")),
          },
          {
            id: "word-doc-ctx-underline",
            label: t["com.myoxus.keyboardShortcuts.underline"](),
            icon: "UnderLineIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onToggleMark("underline")),
          },
          {
            id: "word-doc-ctx-clear-format",
            label: t["com.myoxus.presentation.toolbar.clear-formatting"](),
            icon: "FontIcon",
            showLabel: true,
            disabled,
            run: runAndClose(onClearFormatting),
          },
        ],
      },
      {
        id: "word-doc-ctx-tools",
        label: "",
        disabled: false,
        actions: [
          {
            id: "word-doc-ctx-link",
            label: t["com.myoxus.editor.keyboard.link"](),
            icon: "LinkIcon",
            showLabel: true,
            disabled,
            run: runAndClose(() => onOpenLinkEditor(position), false),
          },
          {
            id: "word-doc-ctx-tabs",
            label: t["com.myoxus.word-doc.tabs.menu-item"](),
            icon: "SettingsIcon",
            showLabel: true,
            disabled,
            run: runAndClose(onOpenTabsDialog, false),
          },
          {
            id: "word-doc-ctx-new-comment",
            label: t["com.myoxus.word-doc.context-menu.new-comment"](),
            icon: "CommentIcon",
            showLabel: true,
            disabled: !hasCommentHook,
            run: runAndClose(() => {
              const quote = readSelectedQuoteInDeltaSpace(
                session,
                activeStoryId,
              );
              void session.requestNewComment(quote || undefined);
            }, false),
          },
        ],
      },
    ];

    return {
      label: t["com.myoxus.word-doc.context-menu.label"](),
      actions,
      close: () => onClose(true),
      setAnchor: (node) => {
        if (!node) return;
        Object.assign(node.style, {
          position: "fixed",
          display: "block",
          left: `${position.x * PX_TO_PT}pt`,
          top: `${position.y * PX_TO_PT}pt`,
          width: "0",
          height: "0",
          pointerEvents: "none",
        });
      },
    };
  }, [
    activeStoryId,
    disabled,
    hasCommentHook,
    onClearFormatting,
    onClose,
    onCopy,
    onCut,
    onOpenLinkEditor,
    onOpenTabsDialog,
    onPaste,
    onToggleMark,
    position,
    session,
    t,
  ]);

  if (!position || !controls) return null;

  const menu = (
    <EditorActionMenu key={`${position.x}:${position.y}`} controls={controls} />
  );

  return typeof document !== "undefined"
    ? createPortal(menu, document.body)
    : menu;
}
