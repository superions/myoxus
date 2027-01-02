// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import "katex/dist/katex.min.css";

import { useI18n } from "@myoxus/i18n";
import {
  deleteInlineEmbedAtOffset,
  getParagraphDelta,
  getTextDocObjects,
  type TextDocTextDeltaOp,
} from "@virgultum/content/text-doc";
import {
  getWordEquation,
  updateWordEquation,
  WORD_KATEX_RENDER_OPTIONS,
} from "@virgultum/content/text-doc/fields-ops";
import katex from "katex";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import * as Y from "yjs";

import { EditorEquation } from "../../../view-extensions/editor-view/editor-chrome/equation-editor";
import { usePageFloatingAnchor } from "../../doc-editor/page-floating-anchor";
import type { TextDocInlineObjectViewProps } from "./index";
import { focusWordStoryBlock } from "./table-view";

let pendingAutoOpenEquationId: string | null = null;

/**
 * Request the newly inserted equation's `EditorEquation` popup to open as soon
 * as its `TextDocEquationAnchor` mounts (`WD-09b-2`).
 */
export function requestAutoOpenWordEquation(objId: string): void {
  pendingAutoOpenEquationId = objId;
}

function findLiveEquationOffset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
): number | null {
  const delta = getParagraphDelta(
    ydoc,
    storyId,
    blockId,
  ) as TextDocTextDeltaOp[];
  let pos = 0;
  for (const op of delta) {
    if (typeof op.insert === "string") {
      pos += op.insert.length;
    } else if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      return pos;
    } else {
      pos += 1;
    }
  }
  return null;
}

/**
 * OMML / KaTeX equation renderer (`WD-09b-2`).
 * Renders equations safely through KaTeX with pinned security caps
 * (`{ trust: false, maxExpand: 200, maxSize: 100 }`) and edits LaTeX through
 * the unmodified `EditorEquation` component via its standalone `source` prop,
 * writing both `latex` and `linear` (and clearing stale cached OMML `math`) so
 * server materialization bridges `craft_wordmodel::math_latex` <-> OMML cleanly.
 */
export function TextDocEquationAnchor({
  session,
  storyId,
  blockId,
  objId,
  objectData,
  readonly,
  selected,
  onSelectObject,
}: TextDocInlineObjectViewProps) {
  const t = useI18n();
  const containerRef = useRef<HTMLSpanElement>(null);
  const outputRef = useRef<HTMLSpanElement>(null);
  const [objTick, setObjTick] = useState(0);
  const [open, setOpen] = useState(false);
  const [anchor, setAnchor] = useState<HTMLElement | null>(null);

  const disabled = readonly || session.readonly;

  useEffect(() => {
    const objMap = getTextDocObjects(session.ydoc)?.get(objId);
    if (!(objMap instanceof Y.Map)) return;
    const handleObjChange = () => {
      setObjTick((v) => v + 1);
    };
    objMap.observe(handleObjChange);
    return () => {
      objMap.unobserve(handleObjChange);
    };
  }, [objId, session.ydoc]);

  const equation = useMemo(() => {
    void objTick;
    const live = getWordEquation(session.ydoc, objId);
    if (live) return live;
    const fallbackLinear =
      typeof objectData.linear === "string" ? objectData.linear.trim() : "";
    const fallbackLatex =
      typeof objectData.latex === "string" ? objectData.latex.trim() : "";
    return {
      objId,
      linear: fallbackLinear,
      ...(fallbackLatex ? { latex: fallbackLatex } : {}),
      display: objectData.display === true,
    };
  }, [
    objId,
    objTick,
    objectData.display,
    objectData.latex,
    objectData.linear,
    session.ydoc,
  ]);

  const persistedSource = equation.latex || equation.linear;
  const [draft, setDraft] = useState(persistedSource);
  const draftRef = useRef(draft);
  draftRef.current = draft;

  useEffect(() => {
    if (!open) {
      setDraft(persistedSource);
    }
  }, [open, persistedSource]);

  useEffect(() => {
    if (disabled) {
      setOpen(false);
    }
  }, [disabled]);

  useEffect(() => {
    if (!disabled && pendingAutoOpenEquationId === objId) {
      pendingAutoOpenEquationId = null;
      setDraft(persistedSource);
      setOpen(true);
    }
  }, [disabled, objId, persistedSource]);

  const displayedLatex = open ? draft : persistedSource;

  useLayoutEffect(() => {
    const el = outputRef.current;
    if (!el) return;
    const sourceText = displayedLatex.trim();
    if (!sourceText) {
      el.textContent = t["com.myoxus.editor.slash.equation"]();
      el.dataset.equationError = "false";
      return;
    }
    try {
      katex.render(sourceText, el, {
        ...WORD_KATEX_RENDER_OPTIONS,
        displayMode: equation.display,
        throwOnError: true,
      });
      el.dataset.equationError = "false";
    } catch {
      el.textContent = t["com.myoxus.editor.equation.invalid"]();
      el.dataset.equationError = "true";
    }
  }, [displayedLatex, equation.display, t]);

  const commitDraft = useCallback(() => {
    if (disabled) return;
    const trimmed = draftRef.current.trim();
    if (!trimmed || trimmed === persistedSource) return;
    try {
      updateWordEquation(session.ydoc, objId, {
        linear: trimmed,
        latex: trimmed,
        origin: session.localOrigin,
      });
    } catch {
      // Keep previous valid equation if source became invalid concurrently.
    }
  }, [disabled, objId, persistedSource, session]);

  const close = useCallback(() => {
    commitDraft();
    setOpen(false);
  }, [commitDraft]);

  const restoreFocus = useCallback(() => {
    const liveOffset = findLiveEquationOffset(
      session.ydoc,
      storyId,
      blockId,
      objId,
    );
    const nextOffset = liveOffset !== null ? liveOffset + 1 : 0;
    requestAnimationFrame(() =>
      focusWordStoryBlock(session, storyId, blockId, nextOffset),
    );
  }, [blockId, objId, session, storyId]);

  const handleDeleteEquation = useCallback(() => {
    if (disabled) return;
    setOpen(false);
    const liveOffset = findLiveEquationOffset(
      session.ydoc,
      storyId,
      blockId,
      objId,
    );
    if (liveOffset === null) return;
    deleteInlineEmbedAtOffset(
      session.ydoc,
      storyId,
      blockId,
      liveOffset,
      session.localOrigin,
    );
    requestAnimationFrame(() =>
      focusWordStoryBlock(session, storyId, blockId, liveOffset),
    );
  }, [blockId, disabled, objId, session, storyId]);

  usePageFloatingAnchor({
    active: open && !disabled,
    reference: containerRef.current,
    anchor,
  });

  const handleOpen = () => {
    onSelectObject?.(objId);
    if (disabled) return;
    setDraft(persistedSource);
    setOpen(true);
  };

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLSpanElement>) => {
    if ((event.key === "Enter" || event.key === " ") && !disabled) {
      event.preventDefault();
      event.stopPropagation();
      handleOpen();
      return;
    }
    if (
      (event.key === "Backspace" || event.key === "Delete") &&
      !disabled &&
      !open
    ) {
      event.preventDefault();
      event.stopPropagation();
      handleDeleteEquation();
    }
  };

  return (
    <>
      <span
        ref={containerRef}
        role={disabled ? undefined : "button"}
        tabIndex={disabled ? undefined : 0}
        className={
          equation.display
            ? "text-doc-equation text-doc-equation-display"
            : "text-doc-equation"
        }
        contentEditable={false}
        title={
          disabled ? undefined : t["com.myoxus.text-doc.fields.equation-edit"]()
        }
        data-word-obj-id={objId}
        data-word-obj-type="equation"
        data-equation-display={equation.display ? "true" : undefined}
        data-selected={selected || open ? "true" : undefined}
        data-testid={`text-doc-equation-${objId}`}
        onClick={(event) => {
          event.stopPropagation();
          handleOpen();
        }}
        onKeyDown={handleKeyDown}
      >
        {!disabled ? (
          <span className="text-doc-sr-only">
            {t["com.myoxus.text-doc.fields.equation-edit"]()}:{" "}
          </span>
        ) : null}
        <span ref={outputRef} className="text-doc-equation-render" />
      </span>
      {open && !disabled ? (
        <EditorEquation
          controls={{
            setAnchor,
            close,
            restoreFocus,
            position: "bottom",
          }}
          source={{
            value: draft,
            change: setDraft,
          }}
        />
      ) : null}
    </>
  );
}
