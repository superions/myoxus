// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Framework } from "@myoxus/infra";
import { describe, expect, test, vi } from "vitest";

import type { WorkbenchToolLayout } from "../../../server/stores/user-preferences";
import { ViewScope } from "../../scopes/view";
import { ContextSurface } from "../context-surface";
import { moveVisibleTool, resolveWorkbenchToolLayout } from "../tool-layout";
import { View } from "../view";

const override = (
  values: Partial<WorkbenchToolLayout>,
): WorkbenchToolLayout => ({
  workspaceId: "workspace-a",
  viewFamily: "document-page",
  orderedToolIds: [],
  visibleToolIds: [],
  collapsedToolIds: [],
  ...values,
});

describe("workbench tool layout resolver", () => {
  test.each([
    [
      "document-page",
      ["outline", "tags", "document-info"],
      ["outline", "tags"],
    ],
    ["document-edgeless", ["frame", "document-info"], ["frame"]],
    ["journal", ["calendar", "agenda"], ["calendar"]],
    ["database", ["database-settings"], ["database-settings"]],
    ["graph", [], []],
    ["graph", ["graph-details"], ["graph-details"]],
  ] as const)(
    "materializes the %s default only from available capabilities",
    (viewFamily, registeredToolIds, visibleToolIds) => {
      expect(
        resolveWorkbenchToolLayout({
          viewFamily,
          registeredToolIds,
          override: null,
        }),
      ).toEqual({
        orderedToolIds: registeredToolIds,
        visibleToolIds,
        collapsedToolIds: [],
      });
    },
  );

  test("preserves an explicit empty override and appends new capabilities hidden", () => {
    expect(
      resolveWorkbenchToolLayout({
        viewFamily: "document-page",
        registeredToolIds: ["outline", "activity"],
        override: override({
          orderedToolIds: ["outline"],
          visibleToolIds: [],
        }),
      }),
    ).toEqual({
      orderedToolIds: ["outline", "activity"],
      visibleToolIds: [],
      collapsedToolIds: [],
    });
  });

  test("appends Tags hidden when resolving an explicit layout from before Tags existed", () => {
    expect(
      resolveWorkbenchToolLayout({
        viewFamily: "document-page",
        registeredToolIds: ["outline", "tags", "document-info"],
        override: override({
          orderedToolIds: ["outline", "document-info"],
          visibleToolIds: ["outline"],
        }),
      }),
    ).toEqual({
      orderedToolIds: ["outline", "document-info", "tags"],
      visibleToolIds: ["outline"],
      collapsedToolIds: [],
    });
  });

  test("retains unavailable ordered tools and repairs subset violations", () => {
    expect(
      resolveWorkbenchToolLayout({
        viewFamily: "document-page",
        registeredToolIds: ["outline", "activity"],
        override: override({
          orderedToolIds: ["comment", "outline"],
          visibleToolIds: ["comment", "outline", "chat"],
          collapsedToolIds: ["outline", "chat", "activity"],
        }),
      }),
    ).toEqual({
      orderedToolIds: ["comment", "outline", "activity"],
      visibleToolIds: ["comment", "outline"],
      collapsedToolIds: ["outline"],
    });
  });

  test("reorders visible tools without moving hidden slots", () => {
    expect(
      moveVisibleTool(
        {
          orderedToolIds: ["outline", "document-info", "activity", "comment"],
          visibleToolIds: ["outline", "activity", "comment"],
          collapsedToolIds: ["activity"],
        },
        "comment",
        0,
      ),
    ).toEqual({
      orderedToolIds: ["comment", "document-info", "outline", "activity"],
      visibleToolIds: ["comment", "outline", "activity"],
      collapsedToolIds: ["activity"],
    });
  });

  test("appends find-replace hidden when resolving an existing explicit document override", () => {
    expect(
      resolveWorkbenchToolLayout({
        viewFamily: "document-page",
        registeredToolIds: ["find-replace", "outline", "tags"],
        override: override({
          orderedToolIds: ["outline", "tags"],
          visibleToolIds: ["outline"],
        }),
      }),
    ).toEqual({
      orderedToolIds: ["outline", "tags", "find-replace"],
      visibleToolIds: ["outline"],
      collapsedToolIds: [],
    });
  });
});

function createTransientViewHarness(options?: {
  initialPanelOpen?: boolean;
  initialOverride?: WorkbenchToolLayout | null;
}) {
  const framework = new Framework();
  framework.entity(View).scope(ViewScope).entity(ContextSurface);
  const provider = framework.provider();
  const view = provider.createEntity(View, {
    id: "view-transient",
    defaultLocation: { pathname: "/doc-1" },
  });
  let panelOpen = options?.initialPanelOpen ?? false;
  const persist = vi.fn();
  const openToolHost = vi.fn(() => {
    panelOpen = true;
  });
  const closeToolHost = vi.fn(() => {
    panelOpen = false;
  });

  view.addContextSurface({
    id: "find-replace",
    order: 5,
    viewFamilies: ["document-page", "document-edgeless", "journal"],
  });
  view.addContextSurface({
    id: "outline",
    order: 10,
    viewFamilies: ["document-page"],
  });
  view.addContextSurface({
    id: "tags",
    order: 20,
    viewFamilies: ["document-page"],
  });
  view.addContextSurface({
    id: "chat",
    order: 30,
    viewFamilies: ["document-page"],
  });
  view.bindToolLayout({
    workspaceId: "workspace-a",
    viewFamily: "document-page",
    override: options?.initialOverride ?? null,
    persist,
    openToolHost,
    closeToolHost,
    isToolHostOpen: () => panelOpen,
  });

  return {
    view,
    persist,
    openToolHost,
    closeToolHost,
    isPanelOpen: () => panelOpen,
    dispose: () => provider.dispose(),
  };
}

describe("workbench transient tool lifecycle", () => {
  test("opens, collapses, and dismisses transiently without persisting and restores a closed panel", () => {
    const h = createTransientViewHarness({ initialPanelOpen: false });
    try {
      h.view.showTransientTool("find-replace");

      expect(h.persist).not.toHaveBeenCalled();
      expect(h.openToolHost).toHaveBeenCalledTimes(1);
      expect(h.isPanelOpen()).toBe(true);
      expect(h.view.isTransientTool("find-replace")).toBe(true);
      expect(h.view.persistedToolLayout$.value.visibleToolIds).toEqual([
        "outline",
        "tags",
      ]);
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual([
        "find-replace",
        "outline",
        "tags",
      ]);

      h.view.toggleToolCollapsed("find-replace");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.view.toolLayout$.value.collapsedToolIds).toEqual([
        "find-replace",
      ]);
      expect(h.view.persistedToolLayout$.value.collapsedToolIds).toEqual([]);

      h.view.dismissTransientTool("find-replace");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.closeToolHost).toHaveBeenCalledTimes(1);
      expect(h.isPanelOpen()).toBe(false);
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual([
        "outline",
        "tags",
      ]);
    } finally {
      h.dispose();
    }
  });

  test("reordering or collapsing a persisted sibling never leaks transient tools into persisted preferences", () => {
    const h = createTransientViewHarness({ initialPanelOpen: true });
    try {
      h.view.showTransientTool("find-replace");
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual([
        "find-replace",
        "outline",
        "tags",
      ]);

      h.view.toggleToolCollapsed("outline");
      expect(h.persist).toHaveBeenCalledTimes(1);
      expect(h.persist.mock.calls[0]?.[0]).toMatchObject({
        visibleToolIds: ["outline", "tags"],
        collapsedToolIds: ["outline"],
      });

      // Move "tags" ahead of "outline" in the display stack (index 1, after find-replace).
      h.view.moveTool("tags", 1);
      expect(h.persist).toHaveBeenCalledTimes(2);
      expect(h.persist.mock.calls[1]?.[0]).toMatchObject({
        visibleToolIds: ["tags", "outline"],
        collapsedToolIds: ["outline"],
      });
      // Transient find-replace remains displayed without leaking into persisted layout.
      expect(h.view.persistedToolLayout$.value.visibleToolIds).toEqual([
        "tags",
        "outline",
      ]);
      expect(h.view.toolLayout$.value.visibleToolIds).toContain("find-replace");
    } finally {
      h.dispose();
    }
  });

  test("clears transient tools on document pathname navigation but preserves them on query replace", () => {
    const h = createTransientViewHarness({ initialPanelOpen: false });
    try {
      h.view.showTransientTool("find-replace");
      expect(h.view.isTransientTool("find-replace")).toBe(true);

      h.view.replace({ pathname: "/doc-1", search: "?mode=page" });
      expect(h.view.isTransientTool("find-replace")).toBe(true);

      h.view.push({ pathname: "/doc-2" });
      expect(h.view.isTransientTool("find-replace")).toBe(false);
      expect(h.view.toolLayout$.value.visibleToolIds).not.toContain(
        "find-replace",
      );
      expect(h.closeToolHost).toHaveBeenCalledTimes(1);
      expect(h.persist).not.toHaveBeenCalled();
    } finally {
      h.dispose();
    }
  });

  test("explicit showTool or moveTool promotes a transient tool into persisted preferences", () => {
    const h1 = createTransientViewHarness({ initialPanelOpen: false });
    try {
      h1.view.showTransientTool("find-replace");
      h1.view.showTool("find-replace");

      expect(h1.view.isTransientTool("find-replace")).toBe(false);
      expect(h1.persist).toHaveBeenCalledTimes(1);
      expect(h1.persist.mock.calls[0]?.[0].visibleToolIds).toContain(
        "find-replace",
      );
    } finally {
      h1.dispose();
    }

    const h2 = createTransientViewHarness({ initialPanelOpen: true });
    try {
      h2.view.showTransientTool("find-replace");
      // Drag transient find-replace to the end of the stack.
      h2.view.moveTool("find-replace", 2);

      expect(h2.view.isTransientTool("find-replace")).toBe(false);
      expect(h2.persist).toHaveBeenCalledTimes(1);
      expect(h2.persist.mock.calls[0]?.[0].visibleToolIds).toEqual([
        "outline",
        "tags",
        "find-replace",
      ]);
    } finally {
      h2.dispose();
    }
  });

  test("clearTransientTools({ closeHost: false }) clears transient tools without closing host or persisting", () => {
    const h = createTransientViewHarness({ initialPanelOpen: false });
    try {
      h.view.showTransientTool("find-replace");
      expect(h.view.isTransientTool("find-replace")).toBe(true);

      h.view.clearTransientTools({ closeHost: false });
      expect(h.view.isTransientTool("find-replace")).toBe(false);
      expect(h.view.toolLayout$.value.visibleToolIds).not.toContain(
        "find-replace",
      );
      expect(h.closeToolHost).not.toHaveBeenCalled();
      expect(h.persist).not.toHaveBeenCalled();
    } finally {
      h.dispose();
    }
  });

  test("dismisses a transiently expanded pinned-collapsed tool back to its persisted collapsed state without persisting", () => {
    const h = createTransientViewHarness({
      initialPanelOpen: true,
      initialOverride: override({
        orderedToolIds: ["find-replace", "outline", "tags"],
        visibleToolIds: ["find-replace", "outline"],
        collapsedToolIds: ["find-replace"],
      }),
    });
    try {
      expect(h.view.toolLayout$.value.collapsedToolIds).toEqual([
        "find-replace",
      ]);

      h.view.showTransientTool("find-replace");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.view.isTransientTool("find-replace")).toBe(false);
      expect(h.view.hasTransientToolOverride("find-replace")).toBe(true);
      expect(h.view.toolLayout$.value.collapsedToolIds).toEqual([]);

      h.view.dismissTransientTool("find-replace");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.view.hasTransientToolOverride("find-replace")).toBe(false);
      expect(h.view.toolLayout$.value.collapsedToolIds).toEqual([
        "find-replace",
      ]);
      // Panel stays open because outline is still persisted visible.
      expect(h.closeToolHost).not.toHaveBeenCalled();
    } finally {
      h.dispose();
    }
  });

  test("showExclusiveTool opens only the requested tool, allows attaching siblings, and restores persisted layout on close", () => {
    const h = createTransientViewHarness({ initialPanelOpen: false });
    try {
      expect(h.view.persistedToolLayout$.value.visibleToolIds).toEqual([
        "outline",
        "tags",
      ]);

      h.view.showExclusiveTool("chat");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.openToolHost).toHaveBeenCalledTimes(1);
      expect(h.view.exclusiveToolsActive$.value).toBe(true);
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual(["chat"]);
      expect(h.view.persistedToolLayout$.value.visibleToolIds).toEqual([
        "outline",
        "tags",
      ]);

      // Adding another tool from the tools menu attaches it alongside chat without
      // mutating the persisted multi-tool layout.
      h.view.showTool("outline");
      expect(h.persist).not.toHaveBeenCalled();
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual([
        "chat",
        "outline",
      ]);

      // Removing chat leaves outline; removing the last exclusive tool closes the panel
      // and restores the persisted layout.
      h.view.hideTool("chat");
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual(["outline"]);
      h.view.hideTool("outline");
      expect(h.closeToolHost).toHaveBeenCalledTimes(1);
      expect(h.view.exclusiveToolsActive$.value).toBe(false);
      expect(h.view.toolLayout$.value.visibleToolIds).toEqual([
        "outline",
        "tags",
      ]);
      expect(h.persist).not.toHaveBeenCalled();
    } finally {
      h.dispose();
    }
  });
});
