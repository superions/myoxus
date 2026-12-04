// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useUserPreferencesService } from "@myoxus/core/components/hooks/myoxus/use-user-preferences";
import type { WorkbenchViewFamily } from "@myoxus/core/modules/server/services/user-preferences";
import { useLiveData, useService } from "@myoxus/infra";
import { useEffect, useRef } from "react";

import { ViewService } from "../services/view";
import { WorkbenchService } from "../services/workbench";

/** Bind one route-owned view family to the account preference projection. */
export function WorkbenchToolLayoutBinding({
  workspaceId,
  viewFamily,
}: {
  workspaceId: string;
  viewFamily: WorkbenchViewFamily;
}) {
  const preferences = useUserPreferencesService();
  const projection = useLiveData(preferences.workbenchToolLayouts$);
  const view = useService(ViewService).view;
  const workbench = useService(WorkbenchService).workbench;
  const contextPanelOpen = useLiveData(workbench.contextPanelOpen$);
  const wasContextPanelOpenRef = useRef(Boolean(contextPanelOpen));
  const override =
    projection.projected?.find(
      (layout) =>
        layout.workspaceId === workspaceId && layout.viewFamily === viewFamily,
    ) ?? null;

  useEffect(
    () =>
      view.bindToolLayout({
        workspaceId,
        viewFamily,
        override,
        persist: (layout) => void preferences.updateWorkbenchToolLayout(layout),
        openToolHost: () => workbench.openContextPanel(),
        closeToolHost: () => workbench.closeContextPanel(),
        isToolHostOpen: () => workbench.contextPanelOpen$.value,
      }),
    [override, preferences, view, viewFamily, workbench, workspaceId],
  );

  // Closing the Context Panel (via header toggle or drawer close button)
  // dismisses transient tools so they do not linger invisibly on the next open.
  useEffect(() => {
    const isOpen = Boolean(contextPanelOpen);
    if (wasContextPanelOpenRef.current && !isOpen) {
      view.clearTransientTools({ closeHost: false });
    }
    wasContextPanelOpenRef.current = isOpen;
  }, [contextPanelOpen, view]);

  return null;
}
