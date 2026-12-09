// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { DocService } from "@myoxus/core/modules/doc";
import { EditorService } from "@myoxus/core/modules/editor";
import { EditorSettingService } from "@myoxus/core/modules/editor-setting";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, fireEvent, render } from "@testing-library/react";
import type { Store } from "@virgultum/editor/store";
import { afterEach, describe, expect, test, vi } from "vitest";

import { computeDocumentStats, DocumentStatusBar } from "./document-status-bar";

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

  test("renders live metrics and triggers links, reading mode, width, and focus toggles", () => {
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

    expect(
      rendered.getByTestId("document-status-bar").getAttribute("style") ?? "",
    ).not.toContain("position: sticky");
    expect(rendered.getByTestId("document-status-words").textContent).toContain(
      '"count":"5"',
    );
    expect(
      rendered.getByTestId("document-status-backlinks").textContent,
    ).toContain("4");

    fireEvent.click(rendered.getByTestId("document-status-backlinks"));
    expect(openContextPanel).toHaveBeenCalledOnce();
    expect(showTool).toHaveBeenCalledWith("links");

    fireEvent.click(rendered.getByTestId("document-status-reading-mode"));
    expect(readingMode$.value).toBe(true);

    fireEvent.click(rendered.getByTestId("document-status-page-width"));
    expect(setPageWidth).toHaveBeenCalledWith("fullWidth");

    // Focus mode closes both sidebars and restores them on exit.
    fireEvent.click(rendered.getByTestId("document-status-focus-mode"));
    expect(focusMode$.value).toBe(true);
    expect(leftOpen$.value).toBe(false);
    expect(rightOpen$.value).toBe(false);

    fireEvent.click(rendered.getByTestId("document-status-focus-mode"));
    expect(focusMode$.value).toBe(false);
    expect(leftOpen$.value).toBe(true);
    expect(rightOpen$.value).toBe(true);
  });
});
