// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  BODY_STORY_ID,
  type WordDocSession,
  type WordDocTabStop,
} from "@virgultum/content/word-doc";
import {
  updateSectionPageSetup,
  type WordDocSectionDescriptor,
} from "@virgultum/content/word-doc/section-ops";
import {
  getWordDocStyleSheet,
  resolveEffectiveListParaIndents,
  resolveEffectiveParaProps,
} from "@virgultum/content/word-doc/styles-ops";
import {
  type CSSProperties,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type PointerEvent as ReactPointerEvent,
  type RefObject,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

const PT_PER_CM = 72 / 2.54;
const PT_PER_IN = 72;
const MIN_CONTENT_WIDTH_PT = 72;
const SNAP_STEP_PT = 3;

type DragHandleKind =
  "marginLeft" | "marginRight" | "indentFirst" | "indentLeft" | "indentRight";

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

export interface WordDocRulerProps {
  readonly session: WordDocSession;
  readonly section: WordDocSectionDescriptor;
  readonly activeStoryId: string;
  readonly activeBlockId: string | null;
  readonly readonly: boolean;
  readonly shellRef?: RefObject<HTMLDivElement | null>;
}

function snapPt(value: number): number {
  return Math.round(value / SNAP_STEP_PT) * SNAP_STEP_PT;
}

function clamp(value: number, min: number, max: number): number {
  if (!Number.isFinite(value)) return min;
  return Math.max(min, Math.min(max, value));
}

/**
 * Interactive horizontal WordCraft Ruler scaled to the active section's real
 * physical width (`pt`), accounting for section gutter & BiDi/RTL direction,
 * supporting pointer drag (with clean cancel) & keyboard adjustments for
 * left/right margins, first-line/left/right indents, and clickable tab stops.
 */
export function WordDocRuler({
  session,
  section,
  activeStoryId,
  activeBlockId,
  readonly,
  shellRef,
}: WordDocRulerProps) {
  const t = useI18n();
  const rulerRef = useRef<HTMLDivElement>(null);
  const dragCleanupRef = useRef<(() => void) | null>(null);

  useEffect(() => {
    return () => {
      dragCleanupRef.current?.();
      dragCleanupRef.current = null;
    };
  }, []);

  const useInches = t.language.toLowerCase().startsWith("en-us");
  const majorUnitPt = useInches ? PT_PER_IN : PT_PER_CM;
  const minorDivisions = useInches ? 4 : 2;
  const pageW = Math.max(144, section.props.pageW);
  const gutter = section.props.gutter;

  const activePara = useMemo(() => {
    const storyId = activeStoryId || BODY_STORY_ID;
    const candidateBlockId =
      activeBlockId ??
      (storyId === BODY_STORY_ID
        ? section.blockIds[0]
        : session.getOrderedBlocks(storyId).find((b) => b.kind === "para")
            ?.blockId) ??
      null;
    if (!candidateBlockId) return null;
    const blk = session.getBlock(storyId, candidateBlockId);
    if (!blk || blk.kind !== "para") return null;
    const sheet = getWordDocStyleSheet(session.ydoc);
    const resolved = resolveEffectiveParaProps(sheet, blk.props).resolved;
    const listIndents = resolveEffectiveListParaIndents(
      session.ydoc,
      sheet,
      blk.props,
      resolved,
    );
    return {
      storyId,
      blockId: candidateBlockId,
      resolved: {
        ...resolved,
        indentLeft: listIndents.indentLeft,
        indentFirst: listIndents.indentFirst,
      },
    };
  }, [activeBlockId, activeStoryId, section.blockIds, session]);

  const isRtl = activePara?.resolved.bidi ?? section.props.rtl;

  const [dragPreview, setDragPreview] = useState<{
    readonly kind: DragHandleKind;
    readonly valuePt: number;
  } | null>(null);

  const marginLeft =
    dragPreview?.kind === "marginLeft"
      ? dragPreview.valuePt
      : section.props.marginLeft;
  const marginRight =
    dragPreview?.kind === "marginRight"
      ? dragPreview.valuePt
      : section.props.marginRight;
  const effectiveMarginLeft = marginLeft + gutter;

  const indentLeft =
    dragPreview?.kind === "indentLeft"
      ? dragPreview.valuePt
      : (activePara?.resolved.indentLeft ?? 0);
  const indentFirst =
    dragPreview?.kind === "indentFirst"
      ? dragPreview.valuePt
      : (activePara?.resolved.indentFirst ?? 0);
  const indentRight =
    dragPreview?.kind === "indentRight"
      ? dragPreview.valuePt
      : (activePara?.resolved.indentRight ?? 0);

  const contentWidth = Math.max(
    MIN_CONTENT_WIDTH_PT,
    pageW - effectiveMarginLeft - marginRight,
  );

  // Align logical start (`indentLeft`, `indentFirst`) and end (`indentRight`)
  // handles with `paddingInlineStart`/`paddingInlineEnd` for both LTR and RTL.
  const leftIndentPos = isRtl
    ? clamp(pageW - marginRight - indentLeft, effectiveMarginLeft + 18, pageW)
    : clamp(effectiveMarginLeft + indentLeft, 0, pageW - marginRight - 18);
  const firstLinePos = isRtl
    ? clamp(
        pageW - marginRight - indentLeft - indentFirst,
        effectiveMarginLeft + 18,
        pageW,
      )
    : clamp(
        effectiveMarginLeft + indentLeft + indentFirst,
        0,
        pageW - marginRight - 18,
      );
  const rightIndentPos = isRtl
    ? clamp(effectiveMarginLeft + indentRight, 0, pageW - marginRight - 18)
    : clamp(pageW - marginRight - indentRight, effectiveMarginLeft + 18, pageW);

  const currentValueFor = useCallback(
    (kind: DragHandleKind): number => {
      switch (kind) {
        case "marginLeft":
          return section.props.marginLeft;
        case "marginRight":
          return section.props.marginRight;
        case "indentLeft":
          return activePara?.resolved.indentLeft ?? 0;
        case "indentFirst":
          return activePara?.resolved.indentFirst ?? 0;
        case "indentRight":
          return activePara?.resolved.indentRight ?? 0;
      }
    },
    [
      activePara?.resolved.indentFirst,
      activePara?.resolved.indentLeft,
      activePara?.resolved.indentRight,
      section.props.marginLeft,
      section.props.marginRight,
    ],
  );

  const commitHandleValue = useCallback(
    (kind: DragHandleKind, nextValuePt: number) => {
      if (readonly || session.readonly) return;
      const snapped = snapPt(nextValuePt);
      if (kind === "marginLeft") {
        const clamped = clamp(
          snapped,
          18,
          Math.max(
            18,
            pageW - gutter - section.props.marginRight - MIN_CONTENT_WIDTH_PT,
          ),
        );
        updateSectionPageSetup(
          session.ydoc,
          section.sectionIndex,
          { marginLeft: clamped },
          session.localOrigin,
        );
        return;
      }
      if (kind === "marginRight") {
        const clamped = clamp(
          snapped,
          18,
          Math.max(18, pageW - effectiveMarginLeft - MIN_CONTENT_WIDTH_PT),
        );
        updateSectionPageSetup(
          session.ydoc,
          section.sectionIndex,
          { marginRight: clamped },
          session.localOrigin,
        );
        return;
      }
      if (!activePara) return;
      if (kind === "indentLeft") {
        const clamped = clamp(snapped, 0, contentWidth - 18);
        session.setParagraphProps(activePara.storyId, activePara.blockId, {
          indentLeft: clamped,
        });
      } else if (kind === "indentFirst") {
        const clamped = clamp(
          snapped,
          -activePara.resolved.indentLeft,
          contentWidth - activePara.resolved.indentLeft - 18,
        );
        session.setParagraphProps(activePara.storyId, activePara.blockId, {
          indentFirst: clamped,
        });
      } else if (kind === "indentRight") {
        const clamped = clamp(snapped, 0, contentWidth - 18);
        session.setParagraphProps(activePara.storyId, activePara.blockId, {
          indentRight: clamped,
        });
      }
    },
    [
      activePara,
      contentWidth,
      effectiveMarginLeft,
      gutter,
      pageW,
      readonly,
      section.props.marginRight,
      section.sectionIndex,
      session,
    ],
  );

  const clientXToPt = useCallback(
    (clientX: number): number | null => {
      const el = rulerRef.current;
      if (!el) return null;
      const rect = el.getBoundingClientRect();
      if (rect.width <= 0) return null;
      return ((clientX - rect.left) / rect.width) * pageW;
    },
    [pageW],
  );

  const computeValueFromXPt = useCallback(
    (kind: DragHandleKind, xPt: number): number => {
      if (kind === "marginLeft") {
        return clamp(
          snapPt(xPt - gutter),
          18,
          Math.max(
            18,
            pageW - gutter - section.props.marginRight - MIN_CONTENT_WIDTH_PT,
          ),
        );
      }
      if (kind === "marginRight") {
        return clamp(
          snapPt(pageW - xPt),
          18,
          Math.max(18, pageW - effectiveMarginLeft - MIN_CONTENT_WIDTH_PT),
        );
      }
      if (kind === "indentLeft") {
        const raw = isRtl
          ? pageW - section.props.marginRight - xPt
          : xPt - effectiveMarginLeft;
        return clamp(snapPt(raw), 0, contentWidth - 18);
      }
      if (kind === "indentFirst") {
        const baseLeft = activePara?.resolved.indentLeft ?? 0;
        const raw = isRtl
          ? pageW - section.props.marginRight - baseLeft - xPt
          : xPt - effectiveMarginLeft - baseLeft;
        return clamp(snapPt(raw), -baseLeft, contentWidth - baseLeft - 18);
      }
      const raw = isRtl
        ? xPt - effectiveMarginLeft
        : pageW - section.props.marginRight - xPt;
      return clamp(snapPt(raw), 0, contentWidth - 18);
    },
    [
      activePara?.resolved.indentLeft,
      contentWidth,
      effectiveMarginLeft,
      gutter,
      isRtl,
      pageW,
      section.props.marginRight,
    ],
  );

  const handlePointerDown = useCallback(
    (kind: DragHandleKind, event: ReactPointerEvent<HTMLButtonElement>) => {
      if (readonly || session.readonly) return;
      event.preventDefault();
      event.stopPropagation();
      dragCleanupRef.current?.();

      const target = event.currentTarget;
      try {
        target.setPointerCapture(event.pointerId);
      } catch {
        // Synthetic / unsupported pointer capture; continue with element listeners.
      }

      const initialXPt = clientXToPt(event.clientX);
      let latest =
        initialXPt !== null
          ? computeValueFromXPt(kind, initialXPt)
          : currentValueFor(kind);
      setDragPreview({ kind, valuePt: latest });

      const cleanup = () => {
        target.removeEventListener("pointermove", onMove);
        target.removeEventListener("pointerup", onUp);
        target.removeEventListener("pointercancel", onCancel);
        if (dragCleanupRef.current === cleanup) {
          dragCleanupRef.current = null;
        }
      };

      const onMove = (moveEvent: PointerEvent) => {
        const xPt = clientXToPt(moveEvent.clientX);
        if (xPt === null) return;
        latest = computeValueFromXPt(kind, xPt);
        setDragPreview({ kind, valuePt: latest });
      };

      const onUp = () => {
        cleanup();
        setDragPreview(null);
        commitHandleValue(kind, latest);
      };

      const onCancel = () => {
        cleanup();
        setDragPreview(null);
      };

      dragCleanupRef.current = cleanup;
      target.addEventListener("pointermove", onMove);
      target.addEventListener("pointerup", onUp);
      target.addEventListener("pointercancel", onCancel);
    },
    [
      clientXToPt,
      commitHandleValue,
      computeValueFromXPt,
      currentValueFor,
      readonly,
      session.readonly,
    ],
  );

  const handleKeyAdjust = useCallback(
    (
      kind: DragHandleKind,
      currentValue: number,
      event: ReactKeyboardEvent<HTMLButtonElement>,
    ) => {
      if (readonly || session.readonly) return;
      const step = event.shiftKey ? 18 : 6;
      const movesRightIncreases =
        kind === "marginLeft" ||
        (!isRtl && (kind === "indentLeft" || kind === "indentFirst")) ||
        (isRtl && kind === "indentRight");
      if (event.key === "ArrowLeft") {
        event.preventDefault();
        commitHandleValue(
          kind,
          currentValue + (movesRightIncreases ? -step : step),
        );
      } else if (event.key === "ArrowRight") {
        event.preventDefault();
        commitHandleValue(
          kind,
          currentValue + (movesRightIncreases ? step : -step),
        );
      }
    },
    [commitHandleValue, isRtl, readonly, session.readonly],
  );

  const handleAddTabStop = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      if (readonly || session.readonly || !activePara) return;
      if (event.target !== event.currentTarget) return;
      const xPt = clientXToPt(event.clientX);
      if (xPt === null) return;
      const relPos = snapPt(
        isRtl ? pageW - marginRight - xPt : xPt - effectiveMarginLeft,
      );
      if (relPos <= 6 || relPos >= contentWidth - 6) return;
      const existing: readonly WordDocTabStop[] = activePara.resolved.tabs;
      if (existing.some((tab) => Math.abs(tab.pos - relPos) < 4)) return;
      const newTab: WordDocTabStop = {
        pos: relPos,
        align: "left",
        leader: "none",
      };
      const nextTabs: WordDocTabStop[] = [...existing, newTab].sort(
        (a, b) => a.pos - b.pos,
      );
      session.setParagraphProps(activePara.storyId, activePara.blockId, {
        tabs: nextTabs,
      });
    },
    [
      activePara,
      clientXToPt,
      contentWidth,
      effectiveMarginLeft,
      isRtl,
      marginRight,
      pageW,
      readonly,
      session,
    ],
  );

  const handleRemoveTabStop = useCallback(
    (pos: number, event: ReactMouseEvent<HTMLButtonElement>) => {
      event.stopPropagation();
      if (readonly || session.readonly || !activePara) return;
      const nextTabs = activePara.resolved.tabs.filter(
        (tab) => Math.abs(tab.pos - pos) >= 0.5,
      );
      session.setParagraphProps(activePara.storyId, activePara.blockId, {
        tabs: nextTabs,
      });
    },
    [activePara, readonly, session],
  );

  const ticks = useMemo(() => {
    const out: Array<{
      readonly key: string;
      readonly posPt: number;
      readonly major: boolean;
      readonly label?: string;
    }> = [];
    const stepPt = majorUnitPt / minorDivisions;
    const maxSteps = Math.floor(pageW / stepPt);
    for (let i = 1; i <= maxSteps; i += 1) {
      const posPt = i * stepPt;
      const isMajor = i % minorDivisions === 0;
      const majorIndex = Math.round(i / minorDivisions);
      const fitsLabel = posPt <= pageW - 12;
      out.push({
        key: `t-${i}`,
        posPt,
        major: isMajor,
        label: isMajor && fitsLabel ? String(majorIndex) : undefined,
      });
    }
    return out;
  }, [majorUnitPt, minorDivisions, pageW]);

  return (
    <div
      ref={shellRef}
      className="word-doc-ruler-shell"
      data-testid="word-doc-ruler"
      role="region"
      aria-label={t["com.myoxus.word-doc.ruler.label"]()}
    >
      <div
        ref={rulerRef}
        className="word-doc-ruler"
        style={
          {
            "--word-ruler-width": `${pageW}pt`,
            "--word-ruler-margin-left": `${effectiveMarginLeft}pt`,
            "--word-ruler-margin-right": `${marginRight}pt`,
          } as CssVarsStyle
        }
        onClick={handleAddTabStop}
      >
        <div
          className="word-doc-ruler-content-zone"
          onClick={handleAddTabStop}
        />

        <div className="word-doc-ruler-ticks">
          {ticks.map((tick) => (
            <div key={tick.key}>
              <span
                className="word-doc-ruler-tick"
                data-major={tick.major ? "true" : undefined}
                style={{ "--word-tick-pos": `${tick.posPt}pt` } as CssVarsStyle}
              />
              {tick.label ? (
                <span
                  className="word-doc-ruler-tick-label"
                  style={
                    { "--word-tick-pos": `${tick.posPt}pt` } as CssVarsStyle
                  }
                >
                  {tick.label}
                </span>
              ) : null}
            </div>
          ))}
        </div>

        {(activePara?.resolved.tabs ?? []).map((tab) => {
          const tabXPt = isRtl
            ? pageW - marginRight - tab.pos
            : effectiveMarginLeft + tab.pos;
          return (
            <button
              key={`tab-${tab.pos}`}
              type="button"
              className="word-doc-ruler-tab-stop"
              data-align={tab.align ?? "left"}
              disabled={readonly}
              title={t["com.myoxus.word-doc.ruler.remove-tab"]()}
              aria-label={t["com.myoxus.word-doc.ruler.remove-tab"]()}
              style={{ "--word-tab-pos": `${tabXPt}pt` } as CssVarsStyle}
              onDoubleClick={(event) => handleRemoveTabStop(tab.pos, event)}
            />
          );
        })}

        <button
          type="button"
          className="word-doc-ruler-margin-handle"
          role="slider"
          disabled={readonly}
          aria-label={t["com.myoxus.word-doc.ruler.margin-left"]()}
          aria-valuemin={18}
          aria-valuemax={Math.round(
            Math.max(18, pageW - gutter - marginRight - MIN_CONTENT_WIDTH_PT),
          )}
          aria-valuenow={Math.round(marginLeft)}
          data-testid="word-doc-ruler-margin-left"
          style={
            {
              "--word-handle-pos": `${effectiveMarginLeft}pt`,
            } as CssVarsStyle
          }
          onPointerDown={(event) => handlePointerDown("marginLeft", event)}
          onKeyDown={(event) =>
            handleKeyAdjust("marginLeft", marginLeft, event)
          }
        />

        <button
          type="button"
          className="word-doc-ruler-margin-handle"
          role="slider"
          disabled={readonly}
          aria-label={t["com.myoxus.word-doc.ruler.margin-right"]()}
          aria-valuemin={18}
          aria-valuemax={Math.round(
            Math.max(18, pageW - effectiveMarginLeft - MIN_CONTENT_WIDTH_PT),
          )}
          aria-valuenow={Math.round(marginRight)}
          data-testid="word-doc-ruler-margin-right"
          style={
            { "--word-handle-pos": `${pageW - marginRight}pt` } as CssVarsStyle
          }
          onPointerDown={(event) => handlePointerDown("marginRight", event)}
          onKeyDown={(event) =>
            handleKeyAdjust("marginRight", marginRight, event)
          }
        />

        {activePara ? (
          <>
            <button
              type="button"
              className="word-doc-ruler-indent-handle"
              data-kind="first-line"
              role="slider"
              disabled={readonly}
              aria-label={t["com.myoxus.word-doc.ruler.indent-first"]()}
              aria-valuemin={Math.round(-indentLeft)}
              aria-valuemax={Math.round(contentWidth - indentLeft - 18)}
              aria-valuenow={Math.round(indentFirst)}
              data-testid="word-doc-ruler-indent-first"
              style={
                { "--word-handle-pos": `${firstLinePos}pt` } as CssVarsStyle
              }
              onPointerDown={(event) => handlePointerDown("indentFirst", event)}
              onKeyDown={(event) =>
                handleKeyAdjust("indentFirst", indentFirst, event)
              }
            />

            <button
              type="button"
              className="word-doc-ruler-indent-handle"
              data-kind="left"
              role="slider"
              disabled={readonly}
              aria-label={t["com.myoxus.word-doc.ruler.indent-left"]()}
              aria-valuemin={0}
              aria-valuemax={Math.round(contentWidth - 18)}
              aria-valuenow={Math.round(indentLeft)}
              data-testid="word-doc-ruler-indent-left"
              style={
                { "--word-handle-pos": `${leftIndentPos}pt` } as CssVarsStyle
              }
              onPointerDown={(event) => handlePointerDown("indentLeft", event)}
              onKeyDown={(event) =>
                handleKeyAdjust("indentLeft", indentLeft, event)
              }
            />

            <button
              type="button"
              className="word-doc-ruler-indent-handle"
              data-kind="right"
              role="slider"
              disabled={readonly}
              aria-label={t["com.myoxus.word-doc.ruler.indent-right"]()}
              aria-valuemin={0}
              aria-valuemax={Math.round(contentWidth - 18)}
              aria-valuenow={Math.round(indentRight)}
              data-testid="word-doc-ruler-indent-right"
              style={
                { "--word-handle-pos": `${rightIndentPos}pt` } as CssVarsStyle
              }
              onPointerDown={(event) => handlePointerDown("indentRight", event)}
              onKeyDown={(event) =>
                handleKeyAdjust("indentRight", indentRight, event)
              }
            />
          </>
        ) : null}
      </div>
    </div>
  );
}
