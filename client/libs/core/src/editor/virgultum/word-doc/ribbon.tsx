// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type {
  WordDocMarkupViewMode,
  WordDocProtectedFlags,
} from "@myoxus/core/modules/word-doc/api";
import { useI18n } from "@myoxus/i18n";
import {
  ToolbarRibbon,
  ToolbarRibbonRow,
  ToolbarRibbonTabs,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  CELL_STORY_PREFIX,
  getWordDocObjects,
  toPlainObject,
  type WordDocSession,
} from "@virgultum/content/word-doc";
import { useEffect, useMemo, useRef, useState } from "react";

import { renderWordDocInsertGroups } from "./insert-groups";
import { WordDocHeaderFooterContextRibbon } from "./ribbon-header-footer-context";
import { WordDocHomeRibbon } from "./ribbon-home";
import { WordDocImageContextRibbon } from "./ribbon-image-context";
import { WordDocLayoutRibbon } from "./ribbon-layout";
import { WordDocReviewRibbon } from "./ribbon-review";
import { WordDocTableContextRibbon } from "./ribbon-table-context";
import { WordDocViewRibbon } from "./ribbon-view";
import type { WordDocActiveHeaderFooterBand } from "./section-sheet";

export type WordDocRibbonTabId =
  | "home"
  | "insert"
  | "layout"
  | "review"
  | "view"
  | "table"
  | "image"
  | "header-footer";

export interface WordDocRibbonProps {
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly activeSectionIndex: number;
  readonly activeBand: WordDocActiveHeaderFooterBand | null;
  readonly viewMode: "edit" | "print";
  readonly viewSwitching?: boolean;
  readonly readonly: boolean;
  readonly showRuler: boolean;
  readonly showPageGuides: boolean;
  readonly showFormattingMarks: boolean;
  readonly showFieldCodes?: boolean;
  readonly zoom?: number;
  readonly isFitWidth?: boolean;
  readonly printBusy?: boolean;
  readonly markupMode?: WordDocMarkupViewMode;
  readonly showComments?: boolean;
  readonly protectedFlags?: WordDocProtectedFlags | null;
  readonly workspaceId?: string;
  readonly docId?: string;
  readonly onViewModeChange?: (next: "edit" | "print") => void;
  readonly onToggleRuler?: () => void;
  readonly onTogglePageGuides?: () => void;
  readonly onToggleFormattingMarks: () => void;
  readonly onToggleFieldCodes?: () => void;
  readonly onZoomChange?: (next: number) => void;
  readonly onMarkupModeChange?: (next: WordDocMarkupViewMode) => void;
  readonly onToggleShowComments?: (next: boolean) => void;
  readonly onActivateStory?: (storyId: string) => void;
  readonly onActivateBand?: (
    band: WordDocActiveHeaderFooterBand,
    storyId?: string,
  ) => void;
  readonly onCloseHeaderFooter?: () => void;
  readonly onOpenTabsDialog: () => void;
  readonly onOpenLinkEditor: (anchorEl: HTMLElement | null) => void;
  readonly onOpenStylesInspector?: () => void;
  readonly onOpenCommentsSidecard?: () => void;
  readonly onOpenReviewSidecard?: () => void;
  readonly onOpenFindReplaceSidecard?: () => void;
  readonly onRefreshPreview?: () => void;
  readonly onPrint?: () => void;
  readonly onClipboardCut: () => void;
  readonly onClipboardCopy: () => void;
  readonly onClipboardPaste: () => void;
  readonly onRestoreEditorFocus?: () => void;
}

function isSelectedObjectGraphic(session: WordDocSession): boolean {
  const sel = session.selection;
  if (!sel || sel.kind !== "object") return false;
  const raw = getWordDocObjects(session.ydoc)?.get(sel.objId);
  const plain = toPlainObject(raw);
  const kind = typeof plain?.type === "string" ? plain.type : "";
  if (kind === "shape") {
    return (
      plain?.kind === "freeform" &&
      !(typeof plain?.storyId === "string" && plain.storyId.length > 0)
    );
  }
  return kind === "image" || kind === "graphic" || kind === "group";
}

/**
 * Modular 2-row WordCraft Studio Ribbon composed from `ToolbarRibbonTabs` +
 * `ToolbarRibbon*`.
 *
 * Pre-wires every Wave 3 and Wave 4 tab/group stub once (`insert-groups/*`,
 * `ribbon-layout`, `ribbon-review`, `ribbon-view`, `ribbon-table-context`,
 * `ribbon-image-context`, `ribbon-header-footer-context`) so downstream tracks
 * replace only their own disjoint module file without touching `ribbon.tsx`.
 */
export function WordDocRibbon(props: WordDocRibbonProps) {
  const t = useI18n();
  const {
    session,
    activeStoryId,
    activeSectionIndex,
    activeBand,
    viewMode,
    viewSwitching,
    readonly,
    showRuler,
    showPageGuides,
    showFormattingMarks,
    showFieldCodes,
    zoom,
    isFitWidth,
    printBusy,
    markupMode,
    showComments,
    protectedFlags,
    workspaceId,
    docId,
    onViewModeChange,
    onToggleRuler,
    onTogglePageGuides,
    onToggleFormattingMarks,
    onToggleFieldCodes,
    onZoomChange,
    onMarkupModeChange,
    onToggleShowComments,
    onActivateStory,
    onActivateBand,
    onCloseHeaderFooter,
    onOpenTabsDialog,
    onOpenLinkEditor,
    onOpenStylesInspector,
    onOpenCommentsSidecard,
    onOpenReviewSidecard,
    onOpenFindReplaceSidecard,
    onRefreshPreview,
    onPrint,
    onClipboardCut,
    onClipboardCopy,
    onClipboardPaste,
    onRestoreEditorFocus,
  } = props;

  const [activeTab, setActiveTab] = useState<WordDocRibbonTabId>("home");
  const [sessionTick, setSessionTick] = useState(0);
  const prevShowHeaderFooterRef = useRef(false);
  // Original markup view and Print Preview are strictly read-only for authoring
  // tools while keeping Review display-mode switching and View actions live.
  const authoringReadonly =
    readonly || markupMode === "original" || viewMode === "print";

  useEffect(() => {
    return session.subscribe(() => {
      setSessionTick((tick) => tick + 1);
    });
  }, [session]);

  const { showTableTab, showImageTab, showHeaderFooterTab } = useMemo(() => {
    void sessionTick;
    if (viewMode === "print") {
      return {
        showTableTab: false,
        showImageTab: false,
        showHeaderFooterTab: false,
      };
    }
    return {
      showTableTab:
        activeStoryId.startsWith(CELL_STORY_PREFIX) ||
        Boolean(session.selection?.storyId.startsWith(CELL_STORY_PREFIX)) ||
        session.selection?.kind === "tableCells",
      showImageTab: isSelectedObjectGraphic(session),
      showHeaderFooterTab: activeBand !== null,
    };
  }, [activeBand, activeStoryId, session, sessionTick, viewMode]);

  // Auto-open contextual Header & Footer tab when entering a header/footer band,
  // and fall back to Home whenever a contextual tab disappears.
  useEffect(() => {
    if (showHeaderFooterTab && !prevShowHeaderFooterRef.current) {
      setActiveTab("header-footer");
    }
    prevShowHeaderFooterRef.current = showHeaderFooterTab;

    if (activeTab === "table" && !showTableTab) setActiveTab("home");
    if (activeTab === "image" && !showImageTab) setActiveTab("home");
    if (activeTab === "header-footer" && !showHeaderFooterTab) {
      setActiveTab("home");
    }
  }, [activeTab, showHeaderFooterTab, showImageTab, showTableTab]);

  return (
    <ToolbarRibbon
      className="word-doc-ribbon-shell"
      data-testid="word-doc-ribbon"
    >
      <ToolbarRibbonTabs
        value={activeTab}
        keepMounted={false}
        onChange={(next) => {
          if (next) setActiveTab(next as WordDocRibbonTabId);
        }}
      >
        <ToolbarRibbonTabs.List
          aria-label={t["com.myoxus.word-doc.ribbon.tablist-label"]()}
          data-testid="word-doc-ribbon-tablist"
        >
          <ToolbarRibbonTabs.Tab
            value="home"
            data-testid="word-doc-ribbon-tab-home"
          >
            {t["com.myoxus.word-doc.ribbon.tab.home"]()}
          </ToolbarRibbonTabs.Tab>
          <ToolbarRibbonTabs.Tab
            value="insert"
            data-testid="word-doc-ribbon-tab-insert"
          >
            {t["com.myoxus.common.insert"]()}
          </ToolbarRibbonTabs.Tab>
          <ToolbarRibbonTabs.Tab
            value="layout"
            data-testid="word-doc-ribbon-tab-layout"
          >
            {t["com.myoxus.editor.toolbar.layout"]()}
          </ToolbarRibbonTabs.Tab>
          <ToolbarRibbonTabs.Tab
            value="review"
            data-testid="word-doc-ribbon-tab-review"
          >
            {t["com.myoxus.word-doc.ribbon.tab.review"]()}
          </ToolbarRibbonTabs.Tab>
          <ToolbarRibbonTabs.Tab
            value="view"
            data-testid="word-doc-ribbon-tab-view"
          >
            {t["com.myoxus.desktop.menu.view"]()}
          </ToolbarRibbonTabs.Tab>

          {showTableTab ? (
            <ToolbarRibbonTabs.Tab
              value="table"
              variant="contextual"
              data-testid="word-doc-ribbon-tab-table"
            >
              {t["com.myoxus.editor.slash.table"]()}
            </ToolbarRibbonTabs.Tab>
          ) : null}
          {showImageTab ? (
            <ToolbarRibbonTabs.Tab
              value="image"
              variant="contextual"
              data-testid="word-doc-ribbon-tab-image"
            >
              {t["com.myoxus.word-doc.object.image"]()}
            </ToolbarRibbonTabs.Tab>
          ) : null}
          {showHeaderFooterTab ? (
            <ToolbarRibbonTabs.Tab
              value="header-footer"
              variant="contextual"
              data-testid="word-doc-ribbon-tab-header-footer"
            >
              {t["com.myoxus.word-doc.ribbon.tab.header-footer"]()}
            </ToolbarRibbonTabs.Tab>
          ) : null}
        </ToolbarRibbonTabs.List>

        <ToolbarRibbonTabs.Panel value="home" className="word-doc-ribbon-panel">
          <WordDocHomeRibbon
            session={session}
            activeStoryId={activeStoryId}
            readonly={authoringReadonly}
            showFormattingMarks={showFormattingMarks}
            onToggleFormattingMarks={onToggleFormattingMarks}
            onOpenTabsDialog={onOpenTabsDialog}
            onOpenLinkEditor={onOpenLinkEditor}
            onOpenStylesInspector={onOpenStylesInspector}
            onClipboardCut={onClipboardCut}
            onClipboardCopy={onClipboardCopy}
            onClipboardPaste={onClipboardPaste}
            onRestoreEditorFocus={onRestoreEditorFocus}
          />
        </ToolbarRibbonTabs.Panel>

        <ToolbarRibbonTabs.Panel
          value="insert"
          className="word-doc-ribbon-panel"
          data-testid="word-doc-ribbon-panel-insert"
        >
          <ToolbarRibbonRow band="primary">
            <ToolbarScrollGroup>
              {renderWordDocInsertGroups({
                session,
                activeStoryId,
                activeSectionIndex,
                readonly: authoringReadonly,
                markupMode,
                showComments,
                workspaceId,
                docId,
                onActivateStory,
                onActivateBand,
              })}
            </ToolbarScrollGroup>
          </ToolbarRibbonRow>
        </ToolbarRibbonTabs.Panel>

        <ToolbarRibbonTabs.Panel
          value="layout"
          className="word-doc-ribbon-panel"
          data-testid="word-doc-ribbon-panel-layout"
        >
          <WordDocLayoutRibbon
            session={session}
            activeStoryId={activeStoryId}
            activeSectionIndex={activeSectionIndex}
            readonly={authoringReadonly}
            workspaceId={workspaceId}
            docId={docId}
          />
        </ToolbarRibbonTabs.Panel>

        <ToolbarRibbonTabs.Panel
          value="review"
          className="word-doc-ribbon-panel"
          data-testid="word-doc-ribbon-panel-review"
        >
          <WordDocReviewRibbon
            session={session}
            activeStoryId={activeStoryId}
            readonly={readonly || viewMode === "print"}
            viewMode={viewMode}
            workspaceId={workspaceId}
            docId={docId}
            markupMode={markupMode}
            onMarkupModeChange={onMarkupModeChange}
            showComments={showComments}
            onToggleShowComments={onToggleShowComments}
            protectedFlags={protectedFlags}
            onOpenCommentsSidecard={onOpenCommentsSidecard}
            onOpenReviewSidecard={onOpenReviewSidecard}
            onOpenFindReplaceSidecard={onOpenFindReplaceSidecard}
            onRefreshPreview={onRefreshPreview}
          />
        </ToolbarRibbonTabs.Panel>

        <ToolbarRibbonTabs.Panel
          value="view"
          className="word-doc-ribbon-panel"
          data-testid="word-doc-ribbon-panel-view"
        >
          <WordDocViewRibbon
            session={session}
            viewMode={viewMode}
            viewSwitching={viewSwitching}
            onViewModeChange={onViewModeChange}
            showRuler={showRuler}
            onToggleRuler={onToggleRuler}
            showPageGuides={showPageGuides}
            onTogglePageGuides={onTogglePageGuides}
            showFieldCodes={showFieldCodes}
            onToggleFieldCodes={onToggleFieldCodes}
            showComments={showComments}
            onToggleShowComments={onToggleShowComments}
            zoom={zoom}
            isFitWidth={isFitWidth}
            onZoomChange={onZoomChange}
            printBusy={printBusy}
            onOpenFindReplaceSidecard={onOpenFindReplaceSidecard}
            onPrint={onPrint}
          />
        </ToolbarRibbonTabs.Panel>

        {showTableTab ? (
          <ToolbarRibbonTabs.Panel
            value="table"
            className="word-doc-ribbon-panel"
            data-testid="word-doc-ribbon-panel-table"
          >
            <WordDocTableContextRibbon
              session={session}
              activeStoryId={activeStoryId}
              readonly={authoringReadonly}
            />
          </ToolbarRibbonTabs.Panel>
        ) : null}

        {showImageTab ? (
          <ToolbarRibbonTabs.Panel
            value="image"
            className="word-doc-ribbon-panel"
            data-testid="word-doc-ribbon-panel-image"
          >
            <WordDocImageContextRibbon
              session={session}
              activeStoryId={activeStoryId}
              readonly={authoringReadonly}
              workspaceId={workspaceId}
              docId={docId}
              onOpenLinkEditor={onOpenLinkEditor}
            />
          </ToolbarRibbonTabs.Panel>
        ) : null}

        {showHeaderFooterTab ? (
          <ToolbarRibbonTabs.Panel
            value="header-footer"
            className="word-doc-ribbon-panel"
            data-testid="word-doc-ribbon-panel-header-footer"
          >
            <WordDocHeaderFooterContextRibbon
              session={session}
              activeStoryId={activeStoryId}
              activeBand={activeBand}
              readonly={authoringReadonly}
              onActivateBand={onActivateBand}
              onCloseHeaderFooter={onCloseHeaderFooter}
            />
          </ToolbarRibbonTabs.Panel>
        ) : null}
      </ToolbarRibbonTabs>
    </ToolbarRibbon>
  );
}
