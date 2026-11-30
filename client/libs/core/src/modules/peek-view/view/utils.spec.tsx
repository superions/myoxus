// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import en from "../../../../../i18n/src/resources/en.json";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  renderHook,
  screen,
  waitFor,
} from "@testing-library/react";
import type { ReactNode } from "react";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { DocsService } from "../../doc";
import { GuardService } from "../../permissions";
import { WorkspaceService } from "../../workspace";
import { DocPeekPreview } from "./doc-preview/doc-peek";
import { useEditor } from "./editor-loader";
import { extractDocRefFromElement, resolvePeekPresentation } from "./manager";
import { PeekViewModalContainer } from "./modal-shell";

const mocks = vi.hoisted(() => ({
  docsService: null as unknown,
  workspace: null as unknown,
  guardService: null as unknown,
  pageDetailReadonly: [] as Array<boolean | undefined>,
}));

vi.mock("@myoxus/i18n", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  const catalog = en as Record<string, string>;
  return {
    ...actual,
    useI18n: () =>
      new Proxy(
        {},
        {
          get: (_target, key: string) => () => catalog[key] ?? key,
        },
      ),
  };
});

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  const resolveService = (service: unknown, optional: boolean) => {
    if (service === DocsService) return mocks.docsService;
    if (service === WorkspaceService) return mocks.workspace;
    if (service === GuardService) return mocks.guardService;
    if (optional) return undefined;
    throw new Error("Unexpected service requested by peek-view test");
  };
  return {
    ...actual,
    FrameworkScope: ({ children }: { children?: ReactNode }) => children,
    useService: (service: unknown) => resolveService(service, false),
    useServiceOptional: (service: unknown) => resolveService(service, true),
  };
});

vi.mock("@myoxus/core/components/page-detail-editor", () => ({
  PageDetailEditor: ({ readonly }: { readonly?: boolean }) => {
    mocks.pageDetailReadonly.push(readonly);
    return (
      <div
        data-testid="mock-page-detail-editor"
        data-readonly={String(Boolean(readonly))}
      />
    );
  },
}));

vi.mock("@myoxus/core/desktop/pages/404", async (importOriginal) => {
  const actual = await importOriginal<Record<string, unknown>>();
  return {
    ...actual,
    PageNotFound: ({ noPermission }: { noPermission?: boolean }) => (
      <div
        data-testid="mock-page-not-found"
        data-no-permission={String(Boolean(noPermission))}
      />
    ),
  };
});

vi.mock("@myoxus/core/editor/outline-viewer/editor-outline-viewer", () => ({
  EditorOutlineViewer: () => null,
}));

vi.mock("@myoxus/core/components/myoxus/myoxus-error-boundary", () => ({
  MyoxusErrorBoundary: ({ children }: { children?: ReactNode }) => children,
}));

describe("peek-view parity (FIX-B2)", () => {
  beforeEach(() => {
    mocks.guardService = null;
    mocks.pageDetailReadonly = [];
    vi.stubGlobal("requestIdleCallback", (callback: IdleRequestCallback) => {
      callback({ didTimeout: false, timeRemaining: () => 50 });
      return 1;
    });
  });

  afterEach(() => {
    cleanup();
    vi.unstubAllGlobals();
  });

  test("opens a server-created document when its root metadata arrives and preserves editor across mode/selector changes", async () => {
    const record$ = new LiveData<object | undefined>(undefined);
    const editor = {
      dispose: vi.fn(),
      setMode: vi.fn(),
      setSelector: vi.fn(),
    };
    const doc = {
      primaryMode$: new LiveData("page"),
      scope: { get: () => ({ createEditor: () => editor }) },
    };
    const release = vi.fn();
    const open = vi.fn(() => ({ doc, release }));

    mocks.docsService = {
      list: {
        doc$: () => record$,
        isReady$: new LiveData(true),
      },
      loaded: vi.fn(() => null),
      open,
    };
    mocks.workspace = {
      workspace: {
        id: "ws-1",
        engine: { doc: { addPriority: vi.fn(() => vi.fn()) } },
      },
    };

    const { result, rerender } = renderHook(
      ({
        mode,
        blockIds,
      }: {
        mode?: "page" | "edgeless";
        blockIds?: string[];
      }) =>
        useEditor(
          "server-created-doc",
          mode,
          blockIds ? { blockIds } : undefined,
          true,
        ),
      {
        initialProps: { mode: "page" as "page" | "edgeless", blockIds: ["b1"] },
      },
    );
    expect(result.current.doc).toBeNull();
    expect(open).not.toHaveBeenCalled();

    act(() => record$.next({ id: "server-created-doc" }));

    await waitFor(() =>
      expect(open).toHaveBeenCalledWith("server-created-doc"),
    );
    expect(result.current.doc).toBe(doc);

    // Changing mode or selector updates the existing editor without tearing it down.
    rerender({ mode: "edgeless", blockIds: ["b2"] });
    expect(open).toHaveBeenCalledTimes(1);
    expect(editor.dispose).not.toHaveBeenCalled();
    expect(editor.setMode).toHaveBeenCalledWith("edgeless");
    expect(editor.setSelector).toHaveBeenCalledWith({ blockIds: ["b2"] });

    act(() => record$.next(undefined));

    await waitFor(() => expect(result.current.doc).toBeNull());
    expect(release).toHaveBeenCalledOnce();
  });

  test("DocPeekPreview fails closed on undefined Doc_Update, enforces trash readonly, and renders PageNotFound when Doc_Read is denied", async () => {
    const trash$ = new LiveData(false);
    const read$ = new LiveData<boolean | undefined>(true);
    const update$ = new LiveData<boolean | undefined>(undefined);
    const record$ = new LiveData<object | undefined>({ id: "doc-1" });
    const editor = {
      mode$: new LiveData<"page" | "edgeless">("page"),
      scope: {},
      dispose: vi.fn(),
      setMode: vi.fn(),
      setSelector: vi.fn(),
      bindEditorContainer: vi.fn(() => vi.fn()),
    };
    const doc = {
      id: "doc-1",
      primaryMode$: new LiveData("page"),
      record: { trash$ },
      virgultumDoc: {},
      workspace: { id: "ws-1" },
      scope: { get: () => ({ createEditor: () => editor }) },
    };

    mocks.docsService = {
      list: {
        doc$: () => record$,
        isReady$: new LiveData(true),
      },
      loaded: vi.fn(() => ({ doc, release: vi.fn() })),
      open: vi.fn(() => ({ doc, release: vi.fn() })),
    };
    mocks.workspace = {
      workspace: {
        id: "ws-1",
        engine: { doc: { addPriority: vi.fn(() => vi.fn()) } },
      },
    };
    mocks.guardService = {
      revalidateCan: vi.fn(),
      can$: (action: string) => (action === "Doc_Read" ? read$ : update$),
    };

    render(
      <MyoxusUIProvider>
        <DocPeekPreview docRef={{ docId: "doc-1" }} />
      </MyoxusUIProvider>,
    );

    // Doc_Update === undefined must fail CLOSED (readonly = true).
    await waitFor(() =>
      expect(screen.getByTestId("mock-page-detail-editor")).toBeTruthy(),
    );
    expect(
      screen
        .getByTestId("mock-page-detail-editor")
        .getAttribute("data-readonly"),
    ).toBe("true");

    // Granting Doc_Update unlocks editing.
    act(() => update$.next(true));
    expect(
      screen
        .getByTestId("mock-page-detail-editor")
        .getAttribute("data-readonly"),
    ).toBe("false");

    // Moving doc to trash forces readonly = true even when Doc_Update === true.
    act(() => trash$.next(true));
    expect(
      screen
        .getByTestId("mock-page-detail-editor")
        .getAttribute("data-readonly"),
    ).toBe("true");

    // Denying Doc_Read renders PageNotFound (noPermission).
    act(() => read$.next(false));
    expect(screen.getByTestId("mock-page-not-found")).toBeTruthy();
    expect(
      screen
        .getByTestId("mock-page-not-found")
        .getAttribute("data-no-permission"),
    ).toBe("true");
  });

  test("resolves myoxus:embed-ai-chat, image dialogFrame=false, and Shift+Click references with workspaceId and params", () => {
    const close = vi.fn();
    const aiChatBlock = {
      model: {
        id: "chat-1",
        flavour: "myoxus:embed-ai-chat",
        store: { id: "doc-1" },
        props: { messages: "[]" },
      },
      host: { store: { readonly: true } },
    };
    const aiPresentation = resolvePeekPresentation(
      {
        id: 1,
        info: { element: aiChatBlock as never },
        targetElement: null,
      },
      close,
    );
    expect(aiPresentation).not.toBeNull();
    expect(aiPresentation?.dialogFrame).toBe(true);

    // Wrong legacy flavour "myoxus:ai-chat" must not match.
    const wrongAiPresentation = resolvePeekPresentation(
      {
        id: 2,
        info: {
          element: {
            ...aiChatBlock,
            model: { ...aiChatBlock.model, flavour: "myoxus:ai-chat" },
          } as never,
        },
        targetElement: null,
      },
      close,
    );
    expect(wrongAiPresentation).toBeNull();

    // Image lightbox must use dark translucent backdrop (dialogFrame = false).
    const imageListPresentation = resolvePeekPresentation(
      {
        id: 3,
        info: {
          type: "image-list",
          data: { total: 1, image: { index: 0, url: "blob:test" } },
        },
        targetElement: null,
      },
      close,
    );
    expect(imageListPresentation?.mode).toBe("full");
    expect(imageListPresentation?.dialogFrame).toBe(false);

    // <myoxus-reference> Shift+Click ref preserves workspaceId & params.
    const refEl = document.createElement("myoxus-reference") as HTMLElement & {
      referenceInfo?: {
        pageId: string;
        workspaceId?: string;
        params?: { mode?: "page" | "edgeless"; blockIds?: string[] };
      };
    };
    refEl.referenceInfo = {
      pageId: "doc-99",
      workspaceId: "ws-foreign",
      params: { mode: "edgeless", blockIds: ["blk-1"] },
    };
    expect(extractDocRefFromElement(refEl)).toEqual({
      docId: "doc-99",
      workspaceId: "ws-foreign",
      mode: "edgeless",
      blockIds: ["blk-1"],
    });

    // myoxus:surface-ref preserves workspaceId, edgeless mode & xywh.
    const surfaceRefEl = {
      model: {
        id: "sr-1",
        flavour: "myoxus:surface-ref",
        store: { id: "doc-src" },
        props: { workspaceId: "ws-2" },
      },
      host: {},
      referenceModel: {
        store: { id: "doc-edgeless" },
        xywh: "[10,20,300,400]",
      },
    };
    expect(extractDocRefFromElement(surfaceRefEl)).toEqual({
      docId: "doc-edgeless",
      workspaceId: "ws-2",
      mode: "edgeless",
      xywh: "[10,20,300,400]",
    });

    // <a> link extracts workspaceId, docId, mode & blockIds via resolveLinkToDoc.
    const anchor = document.createElement("a");
    anchor.href = new URL(
      "/workspace/ws-anchor/doc-anchor?mode=edgeless&blockIds=blk-7",
      window.location.origin,
    ).toString();
    const resolvedAnchor = extractDocRefFromElement(anchor);
    expect(resolvedAnchor?.docId).toBe("doc-anchor");
    expect(resolvedAnchor?.workspaceId).toBe("ws-anchor");
    expect(resolvedAnchor?.mode).toBe("edgeless");
    expect(resolvedAnchor?.blockIds).toEqual(["blk-7"]);
  });

  test("PeekViewModalContainer closes on backdrop click and keeps open when Escape fires with a nested slash-menu", () => {
    const onOpenChange = vi.fn();
    render(
      <MyoxusUIProvider>
        <PeekViewModalContainer
          open
          onOpenChange={onOpenChange}
          controls={<button data-action-name="close">Close</button>}
        >
          <div data-testid="peek-body">Editable content</div>
        </PeekViewModalContainer>
      </MyoxusUIProvider>,
    );

    const peekBody = screen.getByTestId("peek-body");
    // Simulate an open slash menu inside the document.
    const slashMenu = document.createElement("div");
    slashMenu.setAttribute("data-myoxus-ui-role", "slash-menu");
    document.body.append(slashMenu);

    try {
      // Pressing Escape while slash menu is open must NOT close PeekView.
      fireEvent.keyDown(peekBody, { key: "Escape" });
      expect(onOpenChange).not.toHaveBeenCalled();
    } finally {
      slashMenu.remove();
    }

    // Once nested overlay is gone, Escape closes PeekView.
    fireEvent.keyDown(peekBody, { key: "Escape" });
    expect(onOpenChange).toHaveBeenCalledTimes(1);
    expect(onOpenChange).toHaveBeenCalledWith(false);

    // Clicking the Mantine overlay backdrop also closes PeekView.
    const overlay = document.querySelector(".mantine-Modal-overlay");
    expect(overlay).toBeTruthy();
    fireEvent.click(overlay!);
    expect(onOpenChange).toHaveBeenCalledTimes(2);
    expect(onOpenChange).toHaveBeenLastCalledWith(false);
  });
});
