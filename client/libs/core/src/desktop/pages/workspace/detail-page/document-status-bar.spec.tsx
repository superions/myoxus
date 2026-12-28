// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { LiveData } from "@myoxus/infra";
import type {
  DocFrontendDocState,
  TransportConnectionState,
} from "@myoxus/storage";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { act, cleanup, fireEvent, render } from "@testing-library/react";
import type { Store } from "@virgultum/editor/store";
import { BehaviorSubject } from "rxjs";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  computeDocumentStats,
  deriveDocumentSyncStatus,
  DocumentStatusBar,
} from "./document-status-bar";

const services = vi.hoisted(() => new Map<unknown, unknown>());

vi.mock(
  "@myoxus/core/components/document-links/document-links-content",
  () => ({
    useDocumentLinkCounts: () => ({ backlinkCount: 4, outgoingCount: 2 }),
  }),
);

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (service: unknown) => services.get(service),
  useServiceOptional: (service: unknown) => services.get(service),
}));

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get(target, key) {
          if (key === "language") return target.language;
          return (params?: Record<string, string>) =>
            params ? `${String(key)}:${JSON.stringify(params)}` : String(key);
        },
      },
    ),
}));

function makeMockStore(paragraphs: string[]): Store {
  const children = paragraphs.map((text, index) => ({
    id: `p-${index}`,
    flavour: "myoxus:paragraph",
    role: "content",
    text: { toString: () => text },
    children: [],
  }));
  return {
    root: {
      id: "root",
      flavour: "myoxus:page",
      role: "root",
      children: [
        {
          id: "surface",
          flavour: "myoxus:surface",
          role: "hub",
          children: [
            {
              id: "ignored",
              flavour: "myoxus:paragraph",
              role: "content",
              text: { toString: () => "ignored canvas text" },
              children: [],
            },
          ],
        },
        {
          id: "note",
          flavour: "myoxus:note",
          role: "hub",
          children,
        },
      ],
    },
    slots: {
      ready: { subscribe: () => ({ unsubscribe: () => {} }) },
      blockUpdated: { subscribe: () => ({ unsubscribe: () => {} }) },
    },
  } as unknown as Store;
}

afterEach(() => {
  cleanup();
  services.clear();
});

describe("DocumentStatusBar", () => {
  test("computes word count, character count, and reading time excluding canvas surfaces", () => {
    const store = makeMockStore([
      "Myoxus combines local-first speed with structured collaboration.",
      "Every backlink updates live.",
    ]);
    const stats = computeDocumentStats(store);
    expect(stats.words).toBe(11);
    expect(stats.characters).toBe(92);
    expect(stats.readingMinutes).toBe(1);
  });

  test("counts words and characters inside table cells and block captions", () => {
    const store = {
      root: {
        id: "root",
        flavour: "myoxus:page",
        role: "root",
        children: [
          {
            id: "note",
            flavour: "myoxus:note",
            role: "hub",
            children: [
              {
                id: "tbl-1",
                flavour: "myoxus:table",
                role: "content",
                props: {
                  cells: {
                    "r1:c1": { text: { toString: () => "Needed" } },
                    "r1:c2": { text: { toString: () => "From Team" } },
                    "r2:c1": { text: { toString: () => "Deadline" } },
                  },
                },
                children: [],
              },
              {
                id: "img-1",
                flavour: "myoxus:image",
                role: "content",
                props: { caption: "Architecture diagram" },
                children: [],
              },
            ],
          },
        ],
      },
      slots: {
        ready: { subscribe: () => ({ unsubscribe: () => {} }) },
        blockUpdated: { subscribe: () => ({ unsubscribe: () => {} }) },
      },
    } as unknown as Store;

    const stats = computeDocumentStats(store);
    expect(stats.words).toBe(6);
    expect(stats.characters).toBe(43);
    expect(stats.readingMinutes).toBe(1);
  });

  test("renders live metrics and triggers links, reading mode, width, and focus toggles", async () => {
    const readingMode$ = new LiveData(false);
    const focusMode$ = new LiveData(false);
    const pageWidth$ = new LiveData<string | undefined>(undefined);
    const fullWidth$ = new LiveData({ fullWidthLayout: false });
    const leftOpen$ = new LiveData(true);
    const rightOpen$ = new LiveData(true);
    const setLeftOpen = vi.fn((next: boolean) => leftOpen$.next(next));
    const showTool = vi.fn();
    const openContextPanel = vi.fn();
    const setPageWidth = vi.fn((next: string) => pageWidth$.next(next));

    let saved: { leftOpen: boolean; rightOpen: boolean } | null = null;
    const toggleFocusMode = vi.fn(
      (sidebar?: {
        open$: { value: boolean };
        setOpen: (open: boolean) => void;
      }) => {
        if (focusMode$.value) {
          focusMode$.next(false);
          if (saved) {
            sidebar?.setOpen(saved.leftOpen);
            rightOpen$.next(saved.rightOpen);
            saved = null;
          }
          return;
        }
        saved = {
          leftOpen: Boolean(sidebar?.open$.value),
          rightOpen: rightOpen$.value,
        };
        sidebar?.setOpen(false);
        rightOpen$.next(false);
        focusMode$.next(true);
      },
    );

    services.set(DocService, {
      doc: {
        virgultumDoc: makeMockStore(["One two three four five."]),
        pageWidth$,
        setPageWidth,
      },
    });
    services.set(EditorService, {
      editor: {
        readingMode$,
        setReadingMode: (reading: boolean) => readingMode$.next(reading),
        toggleReadingMode: () => readingMode$.next(!readingMode$.value),
      },
    });
    services.set(EditorSettingService, {
      editorSetting: {
        settings$: fullWidth$,
      },
    });
    services.set(WorkbenchService, {
      workbench: {
        focusMode$,
        openContextPanel,
        activeView$: new LiveData({ showTool }),
        toggleFocusMode,
      },
    });
    services.set(AppSidebarService, {
      sidebar: { open$: leftOpen$, setOpen: setLeftOpen },
    });

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentStatusBar permissionReadonly={false} />
      </MyoxusUIProvider>,
    );

    const statusBar = rendered.getByTestId("document-status-bar");
    expect(statusBar.getAttribute("style") ?? "").not.toContain(
      "position: sticky",
    );
    expect(
      statusBar.classList.contains("myoxus-document-status-bar-surface"),
    ).toBe(true);
    const outerGroup = statusBar.firstElementChild as HTMLElement;
    const innerLeftGroup = outerGroup.firstElementChild as HTMLElement;
    const rightGroup = outerGroup.lastElementChild as HTMLElement;
    expect(outerGroup.style.getPropertyValue("--group-wrap")).toBe("nowrap");
    expect(innerLeftGroup.style.getPropertyValue("--group-wrap")).toBe(
      "nowrap",
    );
    expect(innerLeftGroup.dataset.myoxusUiRole).toBe(
      "document-status-bar-metrics",
    );
    expect(rightGroup.dataset.myoxusUiRole).toBe("document-status-bar-actions");
    const focusButton = rendered.getByTestId("document-status-focus-mode");
    expect(focusButton.dataset.myoxusUiRole).toBe(
      "document-status-focus-toggle",
    );
    expect(focusButton.style.color).toBe("");
    expect(focusButton.style.getPropertyValue("--ai-color")).toContain(
      "--myoxus-icon-button-color",
    );
    expect(rendered.getByTestId("document-status-words").textContent).toContain(
      '"count":"5"',
    );
    expect(
      rendered.getByTestId("document-status-backlinks").textContent,
    ).toContain("4");

    fireEvent.click(rendered.getByTestId("document-status-backlinks"));
    expect(openContextPanel).toHaveBeenCalledOnce();
    expect(showTool).toHaveBeenCalledWith("links");

    const readingModeControl = rendered.getByTestId(
      "document-status-reading-mode",
    );
    const editSegment = rendered.getByTestId("document-status-mode-editing");
    const readSegment = rendered.getByTestId("document-status-mode-reading");
    expect(readingModeControl.textContent).toContain(
      "com.myoxus.editor.editing-mode.short",
    );
    expect(readingModeControl.textContent).toContain(
      "com.myoxus.editor.reading-mode.short",
    );
    expect(editSegment.dataset.active).toBe("true");
    expect(readSegment.dataset.active).toBe("false");

    fireEvent.click(readSegment);
    expect(readingMode$.value).toBe(true);
    expect(editSegment.dataset.active).toBe("false");
    expect(readSegment.dataset.active).toBe("true");

    // Clicking the already active segment keeps the current mode without flipping.
    fireEvent.click(readSegment);
    expect(readingMode$.value).toBe(true);

    fireEvent.click(editSegment);
    expect(readingMode$.value).toBe(false);
    expect(editSegment.dataset.active).toBe("true");
    expect(readSegment.dataset.active).toBe("false");

    fireEvent.click(rendered.getByTestId("document-status-page-width"));
    expect(setPageWidth).toHaveBeenCalledWith("fullWidth");

    // Focus mode closes both sidebars, dismisses its pointer-click tooltip, and restores sidebars on exit.
    const focusModeButton = rendered.getByTestId("document-status-focus-mode");
    fireEvent.mouseEnter(focusModeButton);
    expect(
      await rendered.findByText("com.myoxus.editor.focus-mode.enter"),
    ).toBeInstanceOf(HTMLElement);
    fireEvent.click(focusModeButton, { detail: 1 });
    expect(focusMode$.value).toBe(true);
    expect(leftOpen$.value).toBe(false);
    expect(rightOpen$.value).toBe(false);
    expect(
      rendered.queryByText("com.myoxus.editor.focus-mode.exit"),
    ).toBeNull();
    fireEvent.mouseLeave(focusModeButton);
    fireEvent.mouseEnter(focusModeButton);
    expect(
      await rendered.findByText("com.myoxus.editor.focus-mode.exit"),
    ).toBeInstanceOf(HTMLElement);

    fireEvent.click(focusModeButton, { detail: 1 });
    expect(focusMode$.value).toBe(false);
    expect(leftOpen$.value).toBe(true);
    expect(rightOpen$.value).toBe(true);
  });

  test("derives and renders truthful document sync status without claiming Synced before durable ACK", () => {
    expect(
      deriveDocumentSyncStatus(
        { synced: false, syncing: true, updating: false, syncRetrying: false },
        { phase: "connected" },
        true,
      ),
    ).toBe("saving");
    expect(
      deriveDocumentSyncStatus(
        { synced: true, syncing: false, updating: true, syncRetrying: false },
        { phase: "connected" },
        true,
      ),
    ).toBe("saving");
    expect(
      deriveDocumentSyncStatus(
        { synced: true, syncing: false, updating: false, syncRetrying: false },
        { phase: "connected" },
        false,
      ),
    ).toBe("offline");
    expect(
      deriveDocumentSyncStatus(
        { synced: false, syncing: false, updating: false, syncRetrying: false },
        { phase: "offline" },
        false,
      ),
    ).toBe("pending_offline");
    expect(
      deriveDocumentSyncStatus(
        { synced: false, syncing: false, updating: false, syncRetrying: false },
        { phase: "reconnecting" },
        true,
      ),
    ).toBe("reconnecting");
    expect(
      deriveDocumentSyncStatus(
        { synced: true, syncing: false, updating: false, syncRetrying: false },
        { phase: "auth_required" },
        true,
      ),
    ).toBe("auth_required");
    expect(
      deriveDocumentSyncStatus(
        { synced: false, syncing: false, updating: false, syncRetrying: true },
        { phase: "error" },
        true,
      ),
    ).toBe("error");
    expect(
      deriveDocumentSyncStatus(
        { synced: true, syncing: false, updating: false, syncRetrying: false },
        null,
        true,
      ),
    ).toBe("connecting");
    expect(
      deriveDocumentSyncStatus(
        {
          synced: false,
          syncing: false,
          updating: false,
          syncRetrying: false,
          syncErrorMessage: "Permission denied",
        },
        { phase: "connected" },
        true,
      ),
    ).toBe("error");
    expect(
      deriveDocumentSyncStatus(
        { synced: true, syncing: false, updating: false, syncRetrying: false },
        { phase: "connected" },
        true,
      ),
    ).toBe("synced");

    const docState$ = new BehaviorSubject<DocFrontendDocState>({
      ready: true,
      loaded: true,
      updating: false,
      syncing: true,
      synced: false,
      remoteMissing: false,
      syncRetrying: false,
      syncErrorMessage: null,
    });
    const connectionState$ = new BehaviorSubject<TransportConnectionState>({
      phase: "connected",
      retryAttempt: 0,
      errorMessage: null,
    });
    const store = makeMockStore(["Sync status contract"]);
    services.set(DocService, {
      doc: {
        id: "doc-sync-test",
        virgultumDoc: store,
        pageWidth$: new LiveData<string | undefined>(undefined),
        setPageWidth: vi.fn(),
      },
    });
    services.set(EditorService, {
      editor: {
        readingMode$: new LiveData(false),
        toggleReadingMode: vi.fn(),
      },
    });
    services.set(EditorSettingService, {
      editorSetting: {
        settings$: new LiveData({ fullWidthLayout: false }),
      },
    });
    services.set(WorkbenchService, {
      workbench: {
        focusMode$: new LiveData(false),
        openContextPanel: vi.fn(),
        activeView$: new LiveData({ showTool: vi.fn() }),
        toggleFocusMode: vi.fn(),
      },
    });
    services.set(WorkspaceService, {
      workspace: {
        id: "ws-1",
        flavour: "myoxus-cloud",
        engine: {
          doc: { docState$: () => docState$ },
          connection: { state$: connectionState$, reconnect: vi.fn() },
        },
      },
    });

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentStatusBar permissionReadonly={false} />
      </MyoxusUIProvider>,
    );

    const badge = rendered.getByTestId("document-sync-status");
    expect(badge.dataset.syncState).toBe("saving");
    expect(badge.getAttribute("role")).toBe("status");

    act(() => {
      docState$.next({
        ...docState$.value,
        syncing: false,
        synced: true,
      });
    });
    expect(badge.dataset.syncState).toBe("synced");

    act(() => {
      connectionState$.next({
        phase: "auth_required",
        retryAttempt: 1,
        errorMessage: "AUTHENTICATION_REQUIRED",
      });
    });
    expect(badge.dataset.syncState).toBe("auth_required");
    expect(badge.getAttribute("role")).toBe("alert");
  });
});
