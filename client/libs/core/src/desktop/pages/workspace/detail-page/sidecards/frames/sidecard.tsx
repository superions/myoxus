// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { consumePresentationAutoOpenFrames } from "@myoxus/core/components/page-list/use-create-presentation";
import {
  ViewContextSurface,
  ViewService,
} from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import { FrameIcon } from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import {
  DetailPageContextScrollRoot,
  Scrollable,
  useResponsiveMdQuery,
} from "@myoxus/ui-facade";
import type { EditorHost } from "@virgultum/editor/std";

import { lazy, Suspense, useEffect } from "react";
const EditorFramePanel = lazy(async () => ({
  default: (await import("./panel")).EditorFramePanel,
}));

const DOCUMENT_EDGELESS_VIEW_FAMILY = ["document-edgeless"] as const;

export function FramesSidecard({
  editor,
  isJournal,
  mode,
}: {
  editor: EditorHost | null;
  isJournal: boolean;
  mode: "page" | "edgeless";
}) {
  const t = useI18n();
  const view = useServiceOptional(ViewService)?.view;
  const isCompactViewport = useResponsiveMdQuery();
  const docId = editor?.store.id;

  useEffect(() => {
    if (isJournal || mode !== "edgeless" || !docId || !view) return;
    if (consumePresentationAutoOpenFrames(docId) && !isCompactViewport) {
      view.showTransientTool("frame");
    }
  }, [docId, isCompactViewport, isJournal, mode, view]);

  if (isJournal || mode !== "edgeless") {
    return null;
  }

  return (
    <ViewContextSurface
      surfaceId="frame"
      order={10}
      label={t["com.myoxus.sidebar.tab.frames"]()}
      tooltip={t["com.myoxus.sidebar.tab.frames.tooltip"]()}
      icon={<FrameIcon />}
      viewFamilies={DOCUMENT_EDGELESS_VIEW_FAMILY}
    >
      <DetailPageContextScrollRoot>
        <Scrollable.Viewport>
          <Suspense>
            <EditorFramePanel editor={editor} />
          </Suspense>
        </Scrollable.Viewport>
        <Scrollable.Scrollbar />
      </DetailPageContextScrollRoot>
    </ViewContextSurface>
  );
}
