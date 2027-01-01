// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { BrushIcon } from "@myoxus/icons/react";
import { IconButton } from "@myoxus/ui-facade";
import {
  isCollapsedWordSelection,
  normalizeTextSelectionOrder,
  type WordDocSelection,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import {
  applyFormatPainterSnapshot,
  captureFormatPainterSnapshot,
  type WordDocFormatPainterSnapshot,
} from "@virgultum/content/word-doc/styles-ops";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useRef,
  useState,
} from "react";

import {
  clearPendingTypingMarks,
  findInteriorWordBounds,
  paragraphAlignedText,
  resolveWordSelection,
} from "./selection-ops";

export type WordDocFormatPainterMode = "off" | "single" | "locked";

export interface WordDocFormatPainterSlotProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
}

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function resolveCaptureSelection(
  session: WordDocSession,
  activeStoryId: string,
): WordDocSelection | null {
  if (session.selection) {
    return session.selection;
  }
  const resolved = resolveWordSelection(session, activeStoryId);
  const first = resolved.paragraphs[0];
  if (!first) return null;
  return {
    kind: "text",
    storyId: resolved.storyId,
    anchor: { blockId: first.blockId, offset: 0 },
    focus: { blockId: first.blockId, offset: 0 },
  };
}

/**
 * Mirror Word's Format Painter scope rule: include paragraph formatting when
 * sampling from a collapsed caret, a multi-paragraph span, a full-paragraph
 * selection, or table cells; restrict to character formatting for partial
 * inline phrases inside a single paragraph.
 */
function shouldCaptureParagraphFormatting(
  session: WordDocSession,
  selection: WordDocSelection,
): boolean {
  if (selection.kind === "tableCells") return true;
  if (selection.kind === "object") return false;
  if (isCollapsedWordSelection(selection)) return true;
  const { start, end } = normalizeTextSelectionOrder(session.ydoc, selection);
  if (start.blockId !== end.blockId) return true;
  const alignedLen = paragraphAlignedText(
    session,
    selection.storyId,
    start.blockId,
  ).length;
  return alignedLen === 0 || (start.offset === 0 && end.offset >= alignedLen);
}

/**
 * Resolve the effective target selection for applying a Format Painter
 * snapshot. When painting character-only formatting (`!includePara`) onto a
 * collapsed caret inside a non-empty paragraph, expand to the interior word
 * under the caret (matching Microsoft Word) and ignore clicks on bare
 * whitespace so single-shot mode does not disarm as a silent no-op.
 */
function resolvePaintTargetSelection(
  session: WordDocSession,
  selection: WordDocSelection,
  snapshot: WordDocFormatPainterSnapshot,
): WordDocSelection | null {
  if (selection.kind === "text" && isCollapsedWordSelection(selection)) {
    const aligned = paragraphAlignedText(
      session,
      selection.storyId,
      selection.focus.blockId,
    );
    if (aligned.length === 0) {
      return selection;
    }
    const word = findInteriorWordBounds(aligned, selection.focus.offset);
    if (word) {
      return {
        kind: "text",
        storyId: selection.storyId,
        anchor: { blockId: selection.focus.blockId, offset: word.from },
        focus: { blockId: selection.focus.blockId, offset: word.to },
      };
    }
    // Outside a word on a non-empty paragraph: keep paragraph-only clicks
    // painting paragraph formatting, while ignoring char-only whitespace clicks
    // so single-shot mode does not disarm as a silent no-op.
    return snapshot.includePara ? selection : null;
  }
  return selection;
}

/**
 * Home -> Clipboard Format Painter control (`WD-07b`).
 *
 * - Single click captures formatting and applies it on the next committed
 *   canvas selection.
 * - Double-click (or Shift+click for keyboard/single-click parity) locks
 *   Format Painter across multiple applications until clicked again or `Escape`
 *   is pressed.
 */
export function WordDocFormatPainterSlot({
  session,
  activeStoryId,
  readonly,
}: WordDocFormatPainterSlotProps) {
  const t = useI18n();
  const [sessionReadonly, setSessionReadonly] = useState(session.readonly);
  const disabled = readonly || sessionReadonly;
  const [mode, setMode] = useState<WordDocFormatPainterMode>("off");
  const unsubHookRef = useRef<(() => void) | null>(null);
  const snapshotRef = useRef<WordDocFormatPainterSnapshot | null>(null);

  const disarm = useCallback(() => {
    unsubHookRef.current?.();
    unsubHookRef.current = null;
    snapshotRef.current = null;
    setMode("off");
  }, []);

  const armWithSnapshot = useCallback(
    (snapshot: WordDocFormatPainterSnapshot, locked: boolean) => {
      unsubHookRef.current?.();
      snapshotRef.current = snapshot;
      unsubHookRef.current = session.registerSelectionCommitHook(
        ({ selection }) => {
          if (session.readonly) {
            disarm();
            return;
          }
          const target = resolvePaintTargetSelection(
            session,
            selection,
            snapshot,
          );
          if (!target) return;
          const applied = applyFormatPainterSnapshot(
            session.ydoc,
            target,
            snapshot,
            session.localOrigin,
            session.isTrackingChanges()
              ? { actor: session.getRevisionActor(), trackChanges: true }
              : undefined,
          );
          if (!applied) return;
          session.undoController.stopCapturing();
          clearPendingTypingMarks(session);
          if (!locked) {
            disarm();
          }
        },
      );
      setMode(locked ? "locked" : "single");
    },
    [disarm, session],
  );

  // Track runtime session.readonly transitions and reset state on session swap.
  useEffect(() => {
    setSessionReadonly(session.readonly);
    disarm();
    const unsub = session.subscribe(() => {
      setSessionReadonly(session.readonly);
      if (session.readonly) {
        disarm();
      }
    });
    return () => {
      unsub();
      unsubHookRef.current?.();
      unsubHookRef.current = null;
      snapshotRef.current = null;
    };
  }, [disarm, session]);

  useEffect(() => {
    if (disabled) {
      disarm();
    }
  }, [disabled, disarm]);

  // Allow pressing Escape (including while focused inside the story editor,
  // which calls stopPropagation in bubble phase) to cancel Format Painter,
  // while leaving Escape inside an open dialog or menu undisturbed.
  useEffect(() => {
    if (mode === "off" || typeof window === "undefined") return;
    const onKeyDown = (event: KeyboardEvent) => {
      if (event.key !== "Escape" || event.defaultPrevented) return;
      if (
        event.target instanceof Element &&
        event.target.closest('[role="dialog"], [role="menu"], [role="listbox"]')
      ) {
        return;
      }
      disarm();
    };
    window.addEventListener("keydown", onKeyDown, true);
    return () => {
      window.removeEventListener("keydown", onKeyDown, true);
    };
  }, [disarm, mode]);

  const captureCurrentSnapshot =
    useCallback((): WordDocFormatPainterSnapshot | null => {
      const sel = resolveCaptureSelection(session, activeStoryId);
      if (!sel) return null;
      const includePara = shouldCaptureParagraphFormatting(session, sel);
      // Resolve inherited character formatting when painting character-only
      // spans so sampling a word inside e.g. Heading 1 carries its visible
      // typography; keep direct-only props when copying the whole paragraph
      // style so style inheritance stays clean without redundant overrides.
      return captureFormatPainterSnapshot(session.ydoc, sel, {
        includePara,
        resolveInherited: !includePara,
      });
    }, [activeStoryId, session]);

  const handleClick = useCallback(
    (event: ReactMouseEvent<HTMLButtonElement>) => {
      if (disabled) return;

      // Double-click upgrades a fresh single-shot capture into locked mode
      // rather than toggling Format Painter off on the second click.
      if (event.detail >= 2) {
        const snapshot = snapshotRef.current ?? captureCurrentSnapshot();
        if (snapshot) {
          armWithSnapshot(snapshot, true);
        }
        return;
      }

      if (event.shiftKey) {
        if (mode === "locked") {
          disarm();
          return;
        }
        const snapshot = snapshotRef.current ?? captureCurrentSnapshot();
        if (snapshot) {
          armWithSnapshot(snapshot, true);
        }
        return;
      }

      if (mode !== "off") {
        disarm();
        return;
      }

      const snapshot = captureCurrentSnapshot();
      if (snapshot) {
        armWithSnapshot(snapshot, false);
      }
    },
    [armWithSnapshot, captureCurrentSnapshot, disabled, disarm, mode],
  );

  const tooltip =
    mode === "locked"
      ? t["com.myoxus.word-doc.format-painter.locked-tooltip"]()
      : mode === "single"
        ? t["com.myoxus.word-doc.format-painter.single-tooltip"]()
        : t["com.myoxus.word-doc.format-painter.tooltip"]();

  return (
    <IconButton
      size="xs"
      variant={
        mode === "locked" ? "primary" : mode === "single" ? "soft" : "plain"
      }
      disabled={disabled}
      aria-label={t["com.myoxus.word-doc.format-painter.label"]()}
      aria-pressed={mode !== "off"}
      tooltip={tooltip}
      data-testid="word-doc-format-painter"
      data-format-painter-mode={mode}
      onMouseDown={keepEditorFocus}
      onClick={handleClick}
    >
      <BrushIcon />
    </IconButton>
  );
}
