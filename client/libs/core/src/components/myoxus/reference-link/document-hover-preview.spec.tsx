// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { DocSummaryService } from "@myoxus/core/modules/doc-summary";
import {
  EditorSettingService,
  type HoverPreviewMode,
} from "@myoxus/core/modules/editor-setting";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { PeekViewService } from "@myoxus/core/modules/peek-view";
import { TagService } from "@myoxus/core/modules/tag";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  waitFor,
} from "@testing-library/react";
import { of } from "rxjs";
import { afterEach, describe, expect, test, vi } from "vitest";

import { DocumentHoverPreview } from "./document-hover-preview";

const services = vi.hoisted(() => new Map<unknown, unknown>());

vi.mock("@myoxus/infra", async (original) => ({
  ...(await original<typeof import("@myoxus/infra")>()),
  useService: (service: unknown) => services.get(service),
  useServiceOptional: (service: unknown) => services.get(service),
}));
vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      {},
      {
        get: (_target, key) => () => String(key),
      },
    ),
  i18nTime: () => "1 minute ago",
}));

function setupServices(mode: HoverPreviewMode = "always") {
  const mode$ = new LiveData<HoverPreviewMode>(mode);
  const peekOpen = vi.fn(async () => {});
  const openDoc = vi.fn();
  const watchDocSummary = vi.fn(() =>
    of("Summary excerpt of architecture notes."),
  );
  const tag = {
    id: "tag-1",
    value$: new LiveData("Architecture"),
    color$: new LiveData("tag.blue"),
  };
  const docRecord = {
    id: "doc-1",
    updatedAt$: new LiveData(Date.now() - 60_000),
  };

  services.clear();
  services.set(EditorSettingService, {
    editorSetting: { hoverPreviewMode: { $: mode$ } },
  });
  services.set(DocDisplayMetaService, {
    title$: vi.fn(() => new LiveData("Architecture RFC")),
    icon$: vi.fn(() => new LiveData(() => null)),
  });
  services.set(DocsService, {
    list: { doc$: vi.fn(() => new LiveData(docRecord)) },
  });
  services.set(DocSummaryService, { watchDocSummary });
  services.set(OrganizeService, {
    folderTree: {
      folderPathNamesForLinkedDoc$: vi.fn(
        () => new LiveData(["Engineering", "RFCs"]),
      ),
    },
  });
  services.set(TagService, {
    tagList: { tagsByPageId$: vi.fn(() => new LiveData([tag])) },
  });
  services.set(PeekViewService, { peekView: { open: peekOpen } });
  services.set(WorkbenchService, { workbench: { openDoc } });
  services.set(WorkspaceService, {
    workspace: { id: "ws-1", flavour: "local" },
  });

  return { mode$, peekOpen, openDoc, watchDocSummary };
}

afterEach(() => {
  cleanup();
  services.clear();
});

describe("DocumentHoverPreview", () => {
  test("lazily mounts preview metadata, excerpt and quick actions on hover", async () => {
    const { peekOpen, openDoc, watchDocSummary } = setupServices("always");

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentHoverPreview pageId="doc-1" openDelay={0} closeDelay={0}>
          <div data-testid="hover-div-target">
            <a href="/doc-1">Architecture RFC</a>
          </div>
        </DocumentHoverPreview>
      </MyoxusUIProvider>,
    );

    // Must not subscribe or fetch summary before hover opens the card.
    expect(watchDocSummary).not.toHaveBeenCalled();
    expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();

    const target = rendered.getByTestId("hover-div-target");
    expect(target.getAttribute("aria-expanded")).toBeNull();
    expect(target.getAttribute("aria-haspopup")).toBeNull();
    expect(target.getAttribute("aria-controls")).toBeNull();
    fireEvent.mouseEnter(target);

    const body = await rendered.findByTestId("document-hover-preview-body");
    expect(target.getAttribute("aria-expanded")).toBeNull();
    expect(target.getAttribute("aria-haspopup")).toBeNull();
    expect(target.getAttribute("aria-controls")).toBeNull();
    expect(body.textContent).toContain("Architecture RFC");
    expect(body.textContent).toContain("Engineering / RFCs");
    expect(body.textContent).toContain("Architecture");
    expect(body.textContent).toContain(
      "Summary excerpt of architecture notes.",
    );
    expect(watchDocSummary).toHaveBeenCalledWith("doc-1");

    fireEvent.click(rendered.getByTestId("hover-preview-open-peek"));
    expect(peekOpen).toHaveBeenCalledWith(
      expect.objectContaining({
        type: "doc",
        docRef: expect.objectContaining({ docId: "doc-1" }),
      }),
    );

    // Quick actions dismiss the hover card; re-hover to test the next action.
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.click(rendered.getByTestId("hover-preview-open-split"));
    expect(openDoc).toHaveBeenCalledWith(
      expect.objectContaining({ docId: "doc-1" }),
      { at: "beside" },
    );

    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.click(rendered.getByTestId("hover-preview-open-doc"));
    expect(openDoc).toHaveBeenCalledWith(
      expect.objectContaining({ docId: "doc-1" }),
    );
  });

  test("dismisses hover preview deterministically on outside pointermove, pointerdown, scroll, and window blur", async () => {
    setupServices("always");

    const rendered = render(
      <MyoxusUIProvider env="test">
        <div data-testid="outside-document">Document body</div>
        <DocumentHoverPreview pageId="doc-1" openDelay={0} closeDelay={20}>
          <div data-testid="hover-row-target">Sidebar row</div>
        </DocumentHoverPreview>
      </MyoxusUIProvider>,
    );

    const target = rendered.getByTestId("hover-row-target");
    const outside = rendered.getByTestId("outside-document");

    // 1. Outside pointermove (simulating missed mouseleave crossing sidebar border)
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.pointerMove(outside);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 2. Outside pointerdown dismisses immediately
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.pointerDown(outside);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 3. Outside scroll (capture phase) dismisses immediately
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.scroll(outside);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 4. Window blur dismisses immediately
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.blur(window);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 5. Continuous outside pointermove does not reset the closeDelay timer
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.pointerMove(outside);
    await new Promise((resolve) => setTimeout(resolve, 10));
    fireEvent.pointerMove(outside);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 6. Moving pointer out of documentElement dismisses
    fireEvent.mouseEnter(target);
    await rendered.findByTestId("document-hover-preview-body");
    fireEvent.mouseLeave(document.documentElement);
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });

    // 7. Native non-bubbling mouseenter (used by LazyDocumentHoverPreview in Document Graph) opens preview
    act(() => {
      target.dispatchEvent(new MouseEvent("mouseenter", { bubbles: false }));
    });
    await rendered.findByTestId("document-hover-preview-body");
  });

  test("respects hoverPreviewMode 'off' and 'mod-key'", async () => {
    const { mode$, watchDocSummary } = setupServices("off");

    const rendered = render(
      <MyoxusUIProvider env="test">
        <DocumentHoverPreview pageId="doc-1" openDelay={0} closeDelay={0}>
          <a href="/doc-1">Architecture RFC</a>
        </DocumentHoverPreview>
      </MyoxusUIProvider>,
    );

    const link = rendered.getByRole("link", { name: "Architecture RFC" });
    fireEvent.mouseEnter(link);
    expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    expect(watchDocSummary).not.toHaveBeenCalled();

    // Switch to mod-key: hovering without Cmd/Ctrl must stay closed.
    act(() => mode$.next("mod-key"));
    const modLink = rendered.getByRole("link", { name: "Architecture RFC" });
    fireEvent.mouseLeave(modLink);
    fireEvent.mouseEnter(modLink);
    expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();

    // Holding Cmd/Ctrl enables hover opening.
    act(() => {
      window.dispatchEvent(
        new KeyboardEvent("keydown", { key: "Meta", metaKey: true }),
      );
    });
    fireEvent.mouseLeave(modLink);
    fireEvent.mouseEnter(modLink);
    await waitFor(() => {
      expect(
        rendered.queryByTestId("document-hover-preview-body"),
      ).not.toBeNull();
    });
  });

  test("opens only on right-click and dismisses on Escape when trigger is contextmenu", async () => {
    const { watchDocSummary } = setupServices("always");
    const parentContextMenu = vi.fn();

    const rendered = render(
      <MyoxusUIProvider env="test">
        <div onContextMenu={parentContextMenu}>
          <DocumentHoverPreview pageId="doc-1" trigger="contextmenu">
            <div data-testid="contextmenu-div-target">
              <a href="/doc-1">Architecture RFC</a>
            </div>
          </DocumentHoverPreview>
        </div>
      </MyoxusUIProvider>,
    );

    const target = rendered.getByTestId("contextmenu-div-target");
    expect(target.getAttribute("aria-expanded")).toBeNull();
    expect(target.getAttribute("aria-haspopup")).toBeNull();
    expect(target.getAttribute("aria-controls")).toBeNull();
    fireEvent.mouseEnter(target);
    expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    expect(watchDocSummary).not.toHaveBeenCalled();

    fireEvent.contextMenu(target);
    expect(parentContextMenu).not.toHaveBeenCalled();
    await waitFor(() => {
      expect(
        rendered.queryByTestId("document-hover-preview-body"),
      ).not.toBeNull();
    });
    expect(target.getAttribute("aria-expanded")).toBeNull();
    expect(target.getAttribute("aria-haspopup")).toBeNull();
    expect(target.getAttribute("aria-controls")).toBeNull();

    const link = rendered.getByRole("link", { name: "Architecture RFC" });
    link.focus();
    expect(document.activeElement).toBe(link);

    fireEvent.keyDown(window, { key: "Escape" });
    await waitFor(() => {
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
    });
    expect(document.activeElement).not.toBe(link);
  });

  test("cancels pending openDelay hover timer on outside scroll or pointermove before delay elapses", () => {
    vi.useFakeTimers();
    try {
      const { watchDocSummary } = setupServices("always");
      const rendered = render(
        <MyoxusUIProvider env="test">
          <div>
            <DocumentHoverPreview pageId="doc-1" openDelay={450} closeDelay={0}>
              <a href="/doc-1">Sidebar Row</a>
            </DocumentHoverPreview>
            <div data-testid="outside-document">Document Body</div>
          </div>
        </MyoxusUIProvider>,
      );

      const link = rendered.getByRole("link", { name: "Sidebar Row" });
      const outside = rendered.getByTestId("outside-document");

      // Case 1: hover sidebar row, then scroll before 450ms elapses.
      fireEvent.mouseEnter(link);
      act(() => {
        vi.advanceTimersByTime(200);
        document.dispatchEvent(new Event("scroll"));
        vi.advanceTimersByTime(400);
      });
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
      expect(watchDocSummary).not.toHaveBeenCalled();

      // Case 2: hover sidebar row, then move pointer into document without mouseleave.
      fireEvent.mouseEnter(link);
      act(() => {
        vi.advanceTimersByTime(200);
        outside.dispatchEvent(new MouseEvent("pointermove", { bubbles: true }));
        vi.advanceTimersByTime(400);
      });
      expect(rendered.queryByTestId("document-hover-preview-body")).toBeNull();
      expect(watchDocSummary).not.toHaveBeenCalled();
    } finally {
      vi.useRealTimers();
    }
  });
});
