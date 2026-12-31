// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorDocumentOutline } from "@myoxus/core/editor/view-extensions/editor-view/editor-chrome/document-outline";
import { createWordDocOutlineController } from "@myoxus/core/editor/virgultum/word-doc/outline-controller";
import { ViewContextSurface } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { InfoIcon, TagsIcon, TreePanelIcon } from "@myoxus/icons/react";
import {
  DetailPageContextScrollRoot,
  Scrollable,
  Stack,
} from "@myoxus/ui-facade";
import { useMemo } from "react";

import {
  DocumentInfoToolBody,
  DocumentToolContentProvider,
} from "./context/document-context-overview";
import { DocumentTagsSidecard } from "./context/document-tags-sidecard";
import { useWordDocSessionContext } from "./word-doc-session-context";
import { WordDocCommentsSidecard } from "./word-doc-sidecards/comments";
import { WordDocFindReplaceSidecard } from "./word-doc-sidecards/find-replace";
import { WordDocReviewSidecard } from "./word-doc-sidecards/review";
import { WordDocStylesSidecard } from "./word-doc-sidecards/styles";

const WORD_DOC_VIEW_FAMILIES = ["document-page"] as const;

function WordDocOutlineToolBody({ readonly }: { readonly readonly: boolean }) {
  const t = useI18n();
  const ctx = useWordDocSessionContext();
  const session = ctx?.session ?? null;
  const viewMode = ctx?.viewMode ?? "print";
  const outlineEntries = ctx?.outlineEntries;
  const container$ = ctx?.container$;
  const jumpToPage = ctx?.jumpToPage;

  const labels = useMemo(
    () => ({
      title: t["com.myoxus.sidebar.outline.title"](),
      emptyPlaceholder: t["com.myoxus.sidebar.outline.empty-placeholder"](),
      previewSettings: t["com.myoxus.sidebar.outline.preview-settings"](),
      settings: t["com.myoxus.sidebar.outline.settings"](),
      showTypeIcon: t["com.myoxus.sidebar.outline.show-type-icon"](),
      visibilityAndSort: t["com.myoxus.sidebar.outline.visibility-and-sort"](),
      hiddenContents: t["com.myoxus.sidebar.outline.hidden-contents"](),
      hiddenNoticeTitle: t["com.myoxus.sidebar.outline.hidden-notice-title"](),
      hiddenNoticeBody: t["com.myoxus.sidebar.outline.hidden-notice-body"](),
      hiddenNoticeActionPrefix:
        t["com.myoxus.sidebar.outline.hidden-notice-action-prefix"](),
      hiddenNoticeActionSuffix:
        t["com.myoxus.sidebar.outline.hidden-notice-action-suffix"](),
      modeBoth: t["com.myoxus.sidebar.outline.mode-both"](),
      modeEdgeless: t["Edgeless"](),
      modePage: t["Page"](),
      next: t["common.next"](),
      previous: t["common.previous"](),
    }),
    [t],
  );

  const controller = useMemo(
    () =>
      createWordDocOutlineController({
        session,
        staticEntries: outlineEntries,
        preferStaticEntries: !session || viewMode === "print",
        container$,
        labels,
        readonly,
        compactWindowRadius: 0,
        hideHeader: true,
        onNavigate:
          !session || viewMode === "print"
            ? (target) => {
                if (target.pageIndex !== undefined) {
                  jumpToPage?.(target.pageIndex);
                }
              }
            : undefined,
      }),
    [
      container$,
      jumpToPage,
      labels,
      outlineEntries,
      readonly,
      session,
      viewMode,
    ],
  );

  return (
    <Stack
      data-myoxus-ui-role="document-outline-tool"
      data-testid="word-doc-outline-tool"
    >
      <EditorDocumentOutline controls={controller} />
    </Stack>
  );
}

/**
 * Declarative right-sidebar context surfaces for `WordDocument`s.
 *
 * Pre-wires the 4 disjoint Wave 3 sidecard slots (`styles`, `find-replace`,
 * `comments`, `review`) so Wave 3 tracks replace only their own module file
 * while consuming the live `WordDocSessionContext`.
 */
export function WordDocSidecards({
  docId,
  docTitle,
  readonly,
  workspaceId,
}: {
  readonly docId: string;
  readonly docTitle: string;
  readonly readonly: boolean;
  readonly workspaceId: string;
}) {
  const t = useI18n();

  return (
    <DocumentToolContentProvider
      docId={docId}
      docTitle={docTitle}
      editor={null}
      workspaceId={workspaceId}
    >
      <ViewContextSurface
        surfaceId="outline"
        order={10}
        label={t["com.myoxus.structureTree.sidebar.title"]()}
        tooltip={t["com.myoxus.structureTree.sidebar.title"]()}
        icon={<TreePanelIcon />}
        viewFamilies={WORD_DOC_VIEW_FAMILIES}
      >
        <WordDocOutlineToolBody readonly={readonly} />
      </ViewContextSurface>
      <ViewContextSurface
        surfaceId="tags"
        order={15}
        label={t["Tags"]()}
        tooltip={t["Tags"]()}
        icon={<TagsIcon />}
        viewFamilies={WORD_DOC_VIEW_FAMILIES}
      >
        <DocumentTagsSidecard docId={docId} readonly={readonly} />
      </ViewContextSurface>
      <ViewContextSurface
        surfaceId="document-info"
        order={20}
        label={t["com.myoxus.document-metadata.tab.information"]()}
        tooltip={t["com.myoxus.document-metadata.tab.information"]()}
        icon={<InfoIcon />}
        viewFamilies={WORD_DOC_VIEW_FAMILIES}
      >
        <DetailPageContextScrollRoot>
          <Scrollable.Viewport>
            <DocumentInfoToolBody />
          </Scrollable.Viewport>
          <Scrollable.Scrollbar />
        </DetailPageContextScrollRoot>
      </ViewContextSurface>
      <WordDocStylesSidecard
        docId={docId}
        workspaceId={workspaceId}
        readonly={readonly}
      />
      <WordDocFindReplaceSidecard
        docId={docId}
        workspaceId={workspaceId}
        readonly={readonly}
      />
      <WordDocCommentsSidecard
        docId={docId}
        workspaceId={workspaceId}
        readonly={readonly}
      />
      <WordDocReviewSidecard
        docId={docId}
        workspaceId={workspaceId}
        readonly={readonly}
      />
    </DocumentToolContentProvider>
  );
}
