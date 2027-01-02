// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { TextDocMarkupViewMode } from "@myoxus/core/modules/text-doc/api";
import { useI18n } from "@myoxus/i18n";
import { Badge, Button, Group } from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  formatCssFontFamily,
  getParagraphDelta,
  rgbToHex,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import { getHeaderFooterConfig } from "@virgultum/content/text-doc/notes-ops";
import {
  getPageBackground,
  getWatermark,
  linkSectionHeaderFooterStory,
  resolveEffectiveHeaderFooterStoryId,
  type TextDocHeaderFooterKind,
  type TextDocHeaderFooterSlot,
  type TextDocSectionDescriptor,
} from "@virgultum/content/text-doc/section-ops";
import {
  getTextDocStyleSheet,
  isBorderDrawn,
  resolveEffectiveParaProps,
  type TextDocBorder,
} from "@virgultum/content/text-doc/styles-ops";
import {
  type CSSProperties,
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { TextDocStoryEditor } from "./story-editor";

const PX_TO_PT = 72 / 96;

type CssVarsStyle = CSSProperties & Record<string, string | number | undefined>;

export interface TextDocActiveHeaderFooterBand {
  readonly storyId: string;
  readonly sectionIndex: number;
  readonly kind: TextDocHeaderFooterKind;
  readonly slot?: TextDocHeaderFooterSlot;
}

export interface TextDocSectionSheetProps {
  readonly session: TextDocSession;
  readonly section: TextDocSectionDescriptor;
  readonly startPageNumber: number;
  readonly activeBand: TextDocActiveHeaderFooterBand | null;
  readonly readonly: boolean;
  readonly showPageGuides: boolean;
  readonly zoom?: number;
  readonly showFormattingMarks?: boolean;
  readonly showFieldCodes?: boolean;
  readonly onToggleFieldCodes?: () => void;
  readonly markupMode?: TextDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onActivateBody: (storyId: string, sectionIndex: number) => void;
  readonly onActivateBand: (
    band: TextDocActiveHeaderFooterBand,
    activeStoryId?: string,
  ) => void;
  readonly onNavigateNote?: (noteStoryId: string) => void;
  readonly onEstimatedPagesChange?: (
    sectionIndex: number,
    pageCount: number,
  ) => void;
  readonly onContextMenu?: (event: ReactMouseEvent<HTMLDivElement>) => void;
}

function resolveBandLabel(
  t: ReturnType<typeof useI18n>,
  kind: TextDocHeaderFooterKind,
  slot: TextDocHeaderFooterSlot,
  sectionNumber: number,
): string {
  const section = String(sectionNumber);
  if (kind === "header") {
    if (slot === "first") {
      return t["com.myoxus.text-doc.hf.header-first-label"]({ section });
    }
    if (slot === "even") {
      return t["com.myoxus.text-doc.hf.header-even-label"]({ section });
    }
    return t["com.myoxus.text-doc.canvas.header-label"]({ section });
  }
  if (slot === "first") {
    return t["com.myoxus.text-doc.hf.footer-first-label"]({ section });
  }
  if (slot === "even") {
    return t["com.myoxus.text-doc.hf.footer-even-label"]({ section });
  }
  return t["com.myoxus.text-doc.canvas.footer-label"]({ section });
}

function pageBorderCss(border: TextDocBorder | null | undefined): string {
  if (!isBorderDrawn(border)) return "thin solid var(--myoxus-border-color)";
  const widthPt = Math.max(0.5, border.width);
  const style =
    border.style === "double"
      ? "double"
      : border.style === "dotted"
        ? "dotted"
        : border.style === "dashed"
          ? "dashed"
          : "solid";
  const color = border.color ? rgbToHex(border.color) : "currentColor";
  return `${widthPt}pt ${style} ${color}`;
}

/**
 * Per-Section Continuous Paper Sheet renderer.
 *
 * Mounts one single `TextDocStoryEditor` for the section's body blocks (rendering
 * inline & `pageBreakBefore` hard page breaks as full-bleed sheet dividers so
 * focus, `Ctrl+A`, Enter, Backspace, and Undo stay unbroken), honors real page
 * dimensions, orientation, margins, gutter, columns, page borders, page color,
 * watermark, dashed page-height guides, and single-owner double-click
 * Header/Footer bands.
 */
export function TextDocSectionSheet({
  session,
  section,
  startPageNumber,
  activeBand,
  readonly,
  showPageGuides,
  zoom = 1,
  showFormattingMarks,
  showFieldCodes,
  onToggleFieldCodes,
  markupMode = "no_markup",
  showComments = false,
  workspaceId,
  docId,
  onActivateBody,
  onActivateBand,
  onNavigateNote,
  onEstimatedPagesChange,
  onContextMenu,
}: TextDocSectionSheetProps) {
  const t = useI18n();
  const sheetRef = useRef<HTMLDivElement>(null);
  const [measuredPages, setMeasuredPages] = useState(1);

  const props = section.props;
  const pageBg = getPageBackground(session.ydoc);
  const watermark = getWatermark(session.ydoc);

  const hardBreakCount = useMemo(() => {
    const sheet = getTextDocStyleSheet(session.ydoc);
    let count = 0;
    section.blockIds.forEach((id, idx) => {
      const blk = session.getBlock(BODY_STORY_ID, id);
      if (!blk || blk.kind !== "para") return;
      if (idx > 0) {
        const resolved = resolveEffectiveParaProps(sheet, blk.props).resolved;
        if (resolved.pageBreakBefore) {
          count += 1;
        }
      }
      const delta = getParagraphDelta(session.ydoc, BODY_STORY_ID, id);
      for (const op of delta) {
        if (
          typeof op.insert === "object" &&
          op.insert !== null &&
          "kind" in op.insert &&
          op.insert.kind === "break" &&
          op.insert.breakType === "page"
        ) {
          count += 1;
        }
      }
    });
    return count;
  }, [section.blockIds, session]);

  useEffect(() => {
    const el = sheetRef.current;
    if (!el || typeof ResizeObserver === "undefined") return;
    const effectiveZoom = Math.max(0.25, zoom);
    const update = () => {
      const heightPt =
        (el.getBoundingClientRect().height * PX_TO_PT) / effectiveZoom;
      const heightPages = Math.max(
        1,
        Math.ceil((heightPt - 4) / Math.max(72, props.pageH)),
      );
      setMeasuredPages((prev) => (prev === heightPages ? prev : heightPages));
      onEstimatedPagesChange?.(
        section.sectionIndex,
        Math.max(heightPages, 1 + hardBreakCount),
      );
    };
    update();
    const observer = new ResizeObserver(update);
    observer.observe(el);
    return () => observer.disconnect();
  }, [
    hardBreakCount,
    onEstimatedPagesChange,
    props.pageH,
    section.sectionIndex,
    zoom,
  ]);

  const hfConfig = getHeaderFooterConfig(session.ydoc, section.sectionIndex);
  const evenOddHeaders = Boolean(hfConfig?.evenOddHeaders);

  const defaultHeaderStoryId = resolveEffectiveHeaderFooterStoryId(
    session.ydoc,
    section.sectionIndex,
    "header",
    "default",
  );
  const firstHeaderStoryId = props.titlePage
    ? resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        section.sectionIndex,
        "header",
        "first",
      )
    : null;
  const evenHeaderStoryId = evenOddHeaders
    ? resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        section.sectionIndex,
        "header",
        "even",
      )
    : null;
  const activeHeaderSlot: TextDocHeaderFooterSlot =
    activeBand !== null &&
    activeBand.kind === "header" &&
    activeBand.sectionIndex === section.sectionIndex
      ? (activeBand.slot ?? "default")
      : !defaultHeaderStoryId && firstHeaderStoryId
        ? "first"
        : !defaultHeaderStoryId && evenHeaderStoryId
          ? "even"
          : "default";

  const defaultFooterStoryId = resolveEffectiveHeaderFooterStoryId(
    session.ydoc,
    section.sectionIndex,
    "footer",
    "default",
  );
  const firstFooterStoryId = props.titlePage
    ? resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        section.sectionIndex,
        "footer",
        "first",
      )
    : null;
  const evenFooterStoryId = evenOddHeaders
    ? resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        section.sectionIndex,
        "footer",
        "even",
      )
    : null;
  const activeFooterSlot: TextDocHeaderFooterSlot =
    activeBand !== null &&
    activeBand.kind === "footer" &&
    activeBand.sectionIndex === section.sectionIndex
      ? (activeBand.slot ?? "default")
      : !defaultFooterStoryId && firstFooterStoryId
        ? "first"
        : !defaultFooterStoryId && evenFooterStoryId
          ? "even"
          : "default";

  const headerStoryId = resolveEffectiveHeaderFooterStoryId(
    session.ydoc,
    section.sectionIndex,
    "header",
    activeHeaderSlot,
  );
  const footerStoryId = resolveEffectiveHeaderFooterStoryId(
    session.ydoc,
    section.sectionIndex,
    "footer",
    activeFooterSlot,
  );

  const headerLinkedToPrevious =
    section.sectionIndex > 0 &&
    headerStoryId !== null &&
    !props.headers[activeHeaderSlot];
  const footerLinkedToPrevious =
    section.sectionIndex > 0 &&
    footerStoryId !== null &&
    !props.footers[activeFooterSlot];

  const editingHeader =
    activeBand !== null &&
    activeBand.kind === "header" &&
    activeBand.sectionIndex === section.sectionIndex &&
    activeBand.storyId === headerStoryId;
  const editingFooter =
    activeBand !== null &&
    activeBand.kind === "footer" &&
    activeBand.sectionIndex === section.sectionIndex &&
    activeBand.storyId === footerStoryId;
  const editingAnyHeaderOrFooter = activeBand !== null;

  const headerLabel = resolveBandLabel(
    t,
    "header",
    activeHeaderSlot,
    section.sectionIndex + 1,
  );
  const footerLabel = resolveBandLabel(
    t,
    "footer",
    activeFooterSlot,
    section.sectionIndex + 1,
  );

  const handleDoubleClickBand = useCallback(
    (kind: TextDocHeaderFooterKind) => {
      const slot = kind === "header" ? activeHeaderSlot : activeFooterSlot;
      const existing = kind === "header" ? headerStoryId : footerStoryId;
      if (existing) {
        onActivateBand({
          storyId: existing,
          sectionIndex: section.sectionIndex,
          kind,
          slot,
        });
        return;
      }
      if (readonly || session.readonly) return;
      const createdStoryId = linkSectionHeaderFooterStory(
        session.ydoc,
        section.sectionIndex,
        kind,
        slot,
        {},
        session.localOrigin,
      );
      onActivateBand({
        storyId: createdStoryId,
        sectionIndex: section.sectionIndex,
        kind,
        slot,
      });
    },
    [
      activeFooterSlot,
      activeHeaderSlot,
      footerStoryId,
      headerStoryId,
      onActivateBand,
      readonly,
      section.sectionIndex,
      session,
    ],
  );

  const hasPageBorders = Boolean(
    props.pageBorders &&
    (isBorderDrawn(props.pageBorders.top) ||
      isBorderDrawn(props.pageBorders.right) ||
      isBorderDrawn(props.pageBorders.bottom) ||
      isBorderDrawn(props.pageBorders.left)),
  );

  const sheetStyle: CssVarsStyle = {
    "--text-page-w": `${props.pageW}pt`,
    "--text-page-h": `${props.pageH}pt`,
    "--word-margin-left": `${props.marginLeft + props.gutter}pt`,
    "--word-margin-right": `${props.marginRight}pt`,
    "--word-header-dist": `${Math.min(props.header, props.marginTop)}pt`,
    "--word-footer-dist": `${Math.min(props.footer, props.marginBottom)}pt`,
    "--word-hf-min-h": `${Math.max(24, Math.min(props.marginTop, 72) * 0.65)}pt`,
    "--word-body-pad-top": `${Math.max(8, props.marginTop * 0.35)}pt`,
    "--word-body-pad-bottom": `${Math.max(8, props.marginBottom * 0.35)}pt`,
    "--word-col-count": props.columns.count,
    "--word-col-gap": `${props.columns.space}pt`,
  };

  if (pageBg.pageColor) {
    sheetStyle["--text-page-bg"] = rgbToHex(pageBg.pageColor);
  }
  if (hasPageBorders && props.pageBorders) {
    sheetStyle["--word-pb-top"] = pageBorderCss(props.pageBorders.top);
    sheetStyle["--word-pb-right"] = pageBorderCss(props.pageBorders.right);
    sheetStyle["--word-pb-bottom"] = pageBorderCss(props.pageBorders.bottom);
    sheetStyle["--word-pb-left"] = pageBorderCss(props.pageBorders.left);
  }

  const guideOffsets: number[] = [];
  if (showPageGuides && measuredPages > 1) {
    for (let i = 1; i < measuredPages; i += 1) {
      guideOffsets.push(i * props.pageH);
    }
  }

  return (
    <section
      ref={sheetRef}
      className="text-doc-paper-sheet"
      dir={props.rtl ? "rtl" : "ltr"}
      style={sheetStyle}
      data-word-section-index={section.sectionIndex}
      data-has-page-borders={hasPageBorders ? "true" : undefined}
      data-page-guides={showPageGuides ? "true" : "false"}
      data-testid={`text-doc-section-${section.sectionIndex}-sheet-0`}
    >
      {watermark ? (
        <div className="text-doc-watermark-layer" aria-hidden="true">
          <span
            className="text-doc-watermark-text"
            data-diagonal={watermark.diagonal ? "true" : undefined}
            style={
              {
                fontFamily: formatCssFontFamily(watermark.font, ["sans-serif"]),
                "--word-watermark-color": rgbToHex(watermark.color),
                "--word-watermark-opacity": watermark.semitransparent
                  ? 0.25
                  : 0.65,
              } as CssVarsStyle
            }
          >
            {watermark.text}
          </span>
        </div>
      ) : null}

      <div
        className="text-doc-hf-band"
        data-kind="header"
        data-active={editingHeader ? "true" : "false"}
        data-testid={`text-doc-header-band-${section.sectionIndex}-0`}
        onDoubleClick={() => handleDoubleClickBand("header")}
      >
        {editingHeader ? (
          <div className="text-doc-hf-toolbar">
            <Group gap="xs" align="center" wrap="wrap">
              <Badge tone="info" data-testid="text-doc-hf-active-badge">
                {headerLabel}
              </Badge>
              {headerLinkedToPrevious ? (
                <Badge
                  tone="neutral"
                  data-testid="text-doc-hf-same-as-previous-badge"
                >
                  {t["com.myoxus.text-doc.hf.same-as-previous"]()}
                </Badge>
              ) : null}
            </Group>
            <Button
              size="compact"
              variant="secondary"
              data-testid="text-doc-close-header-footer"
              onClick={() =>
                onActivateBody(BODY_STORY_ID, section.sectionIndex)
              }
            >
              {t["com.myoxus.text-doc.canvas.close-hf"]()}
            </Button>
          </div>
        ) : null}
        {headerStoryId ? (
          <TextDocStoryEditor
            session={session}
            storyId={headerStoryId}
            readonly={readonly || !editingHeader}
            active={editingHeader}
            showFormattingMarks={showFormattingMarks}
            showFieldCodes={showFieldCodes}
            onToggleFieldCodes={onToggleFieldCodes}
            markupMode={markupMode}
            showComments={showComments}
            workspaceId={workspaceId}
            docId={docId}
            ariaLabel={headerLabel}
            testId={`text-doc-header-editor-${section.sectionIndex}-0`}
            onActivateStory={(sid) => {
              if (editingHeader) {
                onActivateBand(
                  {
                    storyId: headerStoryId,
                    sectionIndex: section.sectionIndex,
                    kind: "header",
                    slot: activeHeaderSlot,
                  },
                  sid,
                );
              }
            }}
            onContextMenu={onContextMenu}
          />
        ) : !readonly ? (
          <span className="text-doc-hf-hint">
            {t["com.myoxus.text-doc.canvas.double-click-header"]()}
          </span>
        ) : null}
      </div>

      <div
        className="text-doc-paper-body"
        data-dimmed={editingAnyHeaderOrFooter ? "true" : undefined}
        onDoubleClick={(event) => {
          if (editingAnyHeaderOrFooter) {
            event.stopPropagation();
            onActivateBody(BODY_STORY_ID, section.sectionIndex);
          }
        }}
      >
        <div
          className="text-doc-paper-columns"
          data-columns={props.columns.count > 1 ? "multi" : "single"}
          data-col-separator={
            props.columns.count > 1 && props.columns.separator
              ? "true"
              : undefined
          }
        >
          <TextDocStoryEditor
            session={session}
            storyId={BODY_STORY_ID}
            blockIds={section.blockIds}
            readonly={readonly || editingAnyHeaderOrFooter}
            active={!editingAnyHeaderOrFooter}
            showFormattingMarks={showFormattingMarks}
            showFieldCodes={showFieldCodes}
            onToggleFieldCodes={onToggleFieldCodes}
            markupMode={markupMode}
            showComments={showComments}
            workspaceId={workspaceId}
            docId={docId}
            ariaLabel={t["com.myoxus.text-doc.canvas.body-label"]()}
            testId={`text-doc-body-editor-${section.sectionIndex}-0`}
            onActivateStory={(sid) => onActivateBody(sid, section.sectionIndex)}
            onNavigateNote={onNavigateNote}
            onContextMenu={onContextMenu}
          />
        </div>
      </div>

      <div
        className="text-doc-hf-band"
        data-kind="footer"
        data-active={editingFooter ? "true" : "false"}
        data-testid={`text-doc-footer-band-${section.sectionIndex}-0`}
        onDoubleClick={() => handleDoubleClickBand("footer")}
      >
        {editingFooter ? (
          <div className="text-doc-hf-toolbar">
            <Group gap="xs" align="center" wrap="wrap">
              <Badge tone="info" data-testid="text-doc-hf-active-badge">
                {footerLabel}
              </Badge>
              {footerLinkedToPrevious ? (
                <Badge
                  tone="neutral"
                  data-testid="text-doc-hf-same-as-previous-badge"
                >
                  {t["com.myoxus.text-doc.hf.same-as-previous"]()}
                </Badge>
              ) : null}
            </Group>
            <Button
              size="compact"
              variant="secondary"
              data-testid="text-doc-close-header-footer"
              onClick={() =>
                onActivateBody(BODY_STORY_ID, section.sectionIndex)
              }
            >
              {t["com.myoxus.text-doc.canvas.close-hf"]()}
            </Button>
          </div>
        ) : null}
        {footerStoryId ? (
          <TextDocStoryEditor
            session={session}
            storyId={footerStoryId}
            readonly={readonly || !editingFooter}
            active={editingFooter}
            showFormattingMarks={showFormattingMarks}
            showFieldCodes={showFieldCodes}
            onToggleFieldCodes={onToggleFieldCodes}
            markupMode={markupMode}
            showComments={showComments}
            workspaceId={workspaceId}
            docId={docId}
            ariaLabel={footerLabel}
            testId={`text-doc-footer-editor-${section.sectionIndex}-0`}
            onActivateStory={(sid) => {
              if (editingFooter) {
                onActivateBand(
                  {
                    storyId: footerStoryId,
                    sectionIndex: section.sectionIndex,
                    kind: "footer",
                    slot: activeFooterSlot,
                  },
                  sid,
                );
              }
            }}
            onContextMenu={onContextMenu}
          />
        ) : !readonly ? (
          <span className="text-doc-hf-hint">
            {t["com.myoxus.text-doc.canvas.double-click-footer"]()}
          </span>
        ) : null}
      </div>

      {guideOffsets.map((topPt, idx) => (
        <div
          key={idx}
          className="text-doc-page-guide"
          data-testid={`text-doc-page-guide-${section.sectionIndex}-0-${idx}`}
          style={{ "--word-guide-top": `${topPt}pt` } as CssVarsStyle}
        >
          <span className="text-doc-page-guide-label">
            {t["com.myoxus.text-doc.canvas.page-guide"]({
              page: String(startPageNumber + idx + 1),
            })}
          </span>
        </div>
      ))}
    </section>
  );
}
