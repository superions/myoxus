// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { DocsService } from "@myoxus/core/modules/doc";
import { EditorsService } from "@myoxus/core/modules/editor";
import { FetchService, ServerService } from "@myoxus/core/modules/server";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { WorkspacesService } from "@myoxus/core/modules/workspace";
import { LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import { cleanup, render, screen } from "@testing-library/react";
import type { ReactNode } from "react";
import { MemoryRouter } from "react-router";
import { afterEach, beforeEach, describe, expect, test, vi } from "vitest";

import { SharePage } from "./public-share-view";

const {
  createEditorMock,
  disposeWorkspaceMock,
  docState,
  fetchMock,
  lifecycleLog,
  loadMock,
  openWorkspaceMock,
  releaseMock,
  setModeMock,
  setSelectorMock,
  shareHeaderPropsSpy,
  updateBasenameMock,
  wordDocPrintViewerSpy,
} = vi.hoisted(() => ({
  createEditorMock: vi.fn(),
  disposeWorkspaceMock: vi.fn(),
  docState: { hasRoot: true, readonly: false },
  fetchMock: vi.fn(),
  lifecycleLog: [] as string[],
  loadMock: vi.fn(),
  openWorkspaceMock: vi.fn(),
  releaseMock: vi.fn(),
  setModeMock: vi.fn(),
  setSelectorMock: vi.fn(),
  shareHeaderPropsSpy: vi.fn(),
  updateBasenameMock: vi.fn(),
  wordDocPrintViewerSpy: vi.fn(),
}));

vi.mock("@myoxus/core/components/cloud/share-header-actions", () => ({
  ShareHeaderActions: (props: Record<string, unknown>) => {
    shareHeaderPropsSpy(props);
    return <div data-testid="mock-share-header-actions" />;
  },
}));

vi.mock("@myoxus/core/components/page-detail-editor", () => ({
  PageDetailEditor: () => <div data-testid="mock-page-detail-editor" />,
}));

vi.mock("@myoxus/core/desktop/components/app-container", () => ({
  AppContainer: ({ children }: { children: ReactNode }) => children,
}));

vi.mock("@myoxus/core/components/myoxus/myoxus-error-boundary", () => ({
  MyoxusErrorBoundary: ({ children }: { children: ReactNode }) => children,
}));

vi.mock("@myoxus/core/desktop/pages/404", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/core/desktop/pages/404")>();
  return {
    ...actual,
    PageNotFound: ({ noPermission }: { noPermission?: boolean }) => (
      <div
        data-no-permission={String(Boolean(noPermission))}
        data-testid="mock-404"
      >
        404
      </div>
    ),
  };
});

vi.mock("@myoxus/core/editor/outline-viewer/editor-outline-viewer", () => ({
  EditorOutlineViewer: () => <div data-testid="mock-outline-viewer" />,
}));

vi.mock("@myoxus/core/editor/virgultum/doc-header/title", () => ({
  VirgultumHeaderTitle: () => <div data-testid="mock-header-title" />,
}));

vi.mock("@myoxus/core/editor/virgultum/mode-switch", () => ({
  EditorModeSwitch: () => <div data-testid="mock-mode-switch" />,
}));

vi.mock("@myoxus/core/modules/peek-view", () => ({
  PeekViewManagerModal: () => <div data-testid="mock-peek-modal" />,
}));

const { navigateHelperStub, setActiveEditorStub } = vi.hoisted(() => ({
  navigateHelperStub: {
    jumpToPageBlock: vi.fn(),
    openPage: vi.fn(),
  },
  setActiveEditorStub: vi.fn(),
}));

vi.mock("@myoxus/core/components/hooks/use-navigate-helper", () => ({
  useNavigateHelper: () => navigateHelperStub,
}));

vi.mock("@myoxus/core/components/hooks/use-virgultum-editor", () => ({
  useActiveVirgultumEditor: () => [null, setActiveEditorStub] as const,
}));

vi.mock("@myoxus/core/modules/workbench", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/core/modules/workbench")>();
  return {
    ...actual,
    ViewIcon: () => null,
    ViewTitle: () => null,
  };
});

vi.mock("@myoxus/core/editor/virgultum/word-doc/print-viewer", () => ({
  WordDocPrintViewer: (props: Record<string, unknown>) => {
    wordDocPrintViewerSpy(props);
    return <div data-testid="mock-word-doc-print-viewer" />;
  },
}));

vi.mock("./share-page-branding-footer", () => ({
  SharePageBrandingFooter: () => <div data-testid="mock-branding-footer" />,
}));

function buildMockWorkspace() {
  const virgultumDoc = {
    load: () => {
      lifecycleLog.push("virgultumDoc.load");
      loadMock();
    },
    get readonly() {
      return docState.readonly;
    },
    set readonly(val: boolean) {
      lifecycleLog.push(`virgultumDoc.readonly=${val}`);
      docState.readonly = val;
    },
    get root() {
      return docState.hasRoot ? { id: "root-block" } : null;
    },
  };

  const editor = {
    bindEditorContainer: vi.fn(() => () => {}),
    doc: { id: "doc-1" },
    mode$: new LiveData<"page" | "edgeless">("page"),
    scope: { get: vi.fn() },
    setMode: setModeMock,
    setSelector: setSelectorMock,
  };

  const doc = {
    id: "doc-1",
    scope: {
      get: (token: unknown) => {
        if (token === EditorsService) {
          return {
            createEditor: () => {
              lifecycleLog.push("doc.scope.EditorsService.createEditor");
              createEditorMock();
              return editor;
            },
          };
        }
        throw new Error(`Unexpected token on doc.scope: ${String(token)}`);
      },
    },
    title$: new LiveData("Public Doc Title"),
    virgultumDoc,
  };

  return {
    dispose: disposeWorkspaceMock,
    workspace: {
      engine: {
        doc: {
          waitForDocLoaded: vi.fn(async (id: string) => {
            lifecycleLog.push(`waitForDocLoaded:${id}`);
          }),
        },
      },
      id: "ws-1",
      scope: {
        get: (token: unknown) => {
          if (token === DocsService) {
            return {
              open: () => ({ doc, release: releaseMock }),
            };
          }
          if (token === WorkbenchService) {
            return { workbench: { updateBasename: updateBasenameMock } };
          }
          if (token === EditorsService) {
            throw new Error(
              "EditorsService MUST be resolved from doc.scope, never workspace.scope",
            );
          }
          throw new Error(
            `Unexpected token on workspace.scope: ${String(token)}`,
          );
        },
      },
    },
  };
}

const fetchServiceSingleton = { fetch: fetchMock };
const serverServiceSingleton = {
  server: { baseUrl: "https://myoxus.example", id: "myoxus-cloud" },
};
const workspacesServiceSingleton = {
  open: (...args: unknown[]) => {
    openWorkspaceMock(...args);
    return buildMockWorkspace();
  },
};

vi.mock("@myoxus/infra", async (importOriginal) => {
  const actual = await importOriginal<typeof import("@myoxus/infra")>();
  return {
    ...actual,
    FrameworkScope: ({ children }: { children: ReactNode }) => children,
    useService: (token: unknown) => {
      if (token === FetchService) return fetchServiceSingleton;
      if (token === ServerService) return serverServiceSingleton;
      if (token === WorkspacesService) return workspacesServiceSingleton;
      return {};
    },
    useServiceOptional: (token: unknown) => {
      if (token === FetchService) return fetchServiceSingleton;
      if (token === ServerService) return serverServiceSingleton;
      if (token === WorkspacesService) return workspacesServiceSingleton;
      return undefined;
    },
  };
});

describe("PublicShareView / SharePage parity (FIX-A1)", () => {
  beforeEach(() => {
    lifecycleLog.length = 0;
    docState.hasRoot = true;
    docState.readonly = false;
    fetchMock.mockReset();
    createEditorMock.mockReset();
    setModeMock.mockReset();
    setSelectorMock.mockReset();
    updateBasenameMock.mockReset();
    loadMock.mockReset();
    openWorkspaceMock.mockReset();
    releaseMock.mockReset();
    disposeWorkspaceMock.mockReset();
    shareHeaderPropsSpy.mockReset();
    wordDocPrintViewerSpy.mockReset();
  });

  afterEach(() => {
    cleanup();
  });

  test("resolves EditorsService from doc.scope, locks readonly before createEditor, parses comma blockIds & valueless isTemplate, and places outline/footer inside PublicSharePageMain", async () => {
    fetchMock.mockResolvedValue({
      headers: new Headers({ "publish-mode": "page" }),
      ok: true,
    });

    const { container } = render(
      <MyoxusUIProvider>
        <MemoryRouter
          initialEntries={[
            "/workspace/ws-1/doc-1?blockIds=b1,b2&elementIds=e1,e2&isTemplate&templateName=Brief&snapshotUrl=https://example/snap",
          ]}
        >
          <SharePage docId="doc-1" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const editor = await screen.findByTestId("mock-page-detail-editor");

    // HEAD probe with throwOnHttpError=false prevents duplicate binary fetch
    expect(fetchMock).toHaveBeenCalledWith(
      "/api/workspaces/ws-1/docs/doc-1",
      expect.objectContaining({
        method: "HEAD",
        throwOnHttpError: false,
      }),
    );

    // load() + readonly=true happen before doc.scope.get(EditorsService).createEditor()
    expect(lifecycleLog).toEqual([
      "waitForDocLoaded:ws-1",
      "virgultumDoc.load",
      "virgultumDoc.readonly=true",
      "waitForDocLoaded:doc-1",
      "doc.scope.EditorsService.createEditor",
    ]);

    // Comma-separated blockIds & elementIds parsed cleanly
    expect(setSelectorMock).toHaveBeenCalledWith({
      blockIds: ["b1", "b2"],
      elementIds: ["e1", "e2"],
      refreshKey: undefined,
    });

    // Valueless ?isTemplate activates template import mode
    expect(shareHeaderPropsSpy).toHaveBeenCalledWith(
      expect.objectContaining({
        isTemplate: true,
        templateImport: {
          mode: "page",
          name: "Brief",
          snapshotUrl: "https://example/snap",
        },
      }),
    );

    // Containing-block invariant (619aa25be): outline & branding footer live inside PublicSharePageMain
    const main = container.querySelector(
      '[data-myoxus-ui-role="public-share-page-main"]',
    );
    expect(main?.contains(editor)).toBe(true);
    expect(main?.contains(screen.getByTestId("mock-outline-viewer"))).toBe(
      true,
    );
    expect(main?.contains(screen.getByTestId("mock-branding-footer"))).toBe(
      true,
    );

    // Workbench basename synced
    expect(updateBasenameMock).toHaveBeenCalledWith("/workspace/ws-1");
  });

  test("renders PageNotFound when HEAD probe returns non-ok without throwing", async () => {
    fetchMock.mockResolvedValue({
      headers: new Headers(),
      ok: false,
      status: 404,
    });

    render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-1"]}>
          <SharePage docId="doc-1" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const notFound = await screen.findByTestId("mock-404");
    expect(notFound.dataset.noPermission).toBe("true");
    expect(createEditorMock).not.toHaveBeenCalled();
  });

  test("renders PageNotFound and cleans up when virgultumDoc.root is empty", async () => {
    docState.hasRoot = false;
    fetchMock.mockResolvedValue({
      headers: new Headers({ "publish-mode": "page" }),
      ok: true,
    });

    render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-1"]}>
          <SharePage docId="doc-1" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const notFound = await screen.findByTestId("mock-404");
    expect(notFound.dataset.noPermission).toBe("true");
    expect(releaseMock).toHaveBeenCalled();
    expect(disposeWorkspaceMock).toHaveBeenCalled();
    expect(createEditorMock).not.toHaveBeenCalled();
  });

  test("probes anonymous /public/{ws}/{doc}/word-meta on 401/403 or editor-kind: word_document and renders WordDocPrintViewer without StaticCloudDocStorage", async () => {
    const publicMetaPayload = {
      title: "Public Spec",
      pageCount: 2,
      pages: [
        { widthPt: 595, heightPt: 842 },
        { widthPt: 595, heightPt: 842 },
      ],
      outline: [{ title: "Intro", level: 1, pageIndex: 0 }],
    };

    // 1. Anonymous 401 -> word-meta 200 -> WordDocPrintViewer with primed publicTransport
    fetchMock
      .mockResolvedValueOnce({ headers: new Headers(), ok: false, status: 401 })
      .mockResolvedValueOnce(
        new Response(JSON.stringify(publicMetaPayload), {
          status: 200,
          headers: { "content-type": "application/json" },
        }),
      );

    const view = render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-wd"]}>
          <SharePage docId="doc-wd" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    await screen.findByTestId("mock-word-doc-print-viewer");
    expect(screen.getByTestId("public-word-doc-title").textContent).toBe(
      "Public Spec",
    );
    expect(openWorkspaceMock).not.toHaveBeenCalled();
    expect(fetchMock).toHaveBeenNthCalledWith(
      2,
      "/public/ws-1/doc-wd/word-meta",
      expect.objectContaining({
        method: "GET",
        credentials: "omit",
        throwOnHttpError: false,
      }),
    );
    const props = wordDocPrintViewerSpy.mock.calls[0]?.[0] as {
      publicTransport?: {
        isPublic: boolean;
        fetchMeta: (opts: {
          markupMode: "no_markup";
          showComments: boolean;
          signal?: AbortSignal;
        }) => Promise<{ outline: Array<{ pageNumber: number }> }>;
      };
    };
    expect(props.publicTransport?.isPublic).toBe(true);
    // StrictMode / aborted first call must preserve the primed cache.
    const aborted = new AbortController();
    aborted.abort();
    await expect(
      props.publicTransport!.fetchMeta({
        markupMode: "no_markup",
        showComments: false,
        signal: aborted.signal,
      }),
    ).rejects.toBeDefined();
    const primed = await props.publicTransport!.fetchMeta({
      markupMode: "no_markup",
      showComments: false,
    });
    expect(primed.outline).toEqual([
      { level: 1, title: "Intro", pageIndex: 0, pageNumber: 1 },
    ]);
    // Primed hit consumed without issuing a duplicate word-meta fetch.
    expect(fetchMock).toHaveBeenCalledTimes(2);
    view.unmount();

    // 2. Non-member 403 -> word-meta 504 -> primes transient busy error without
    // firing an immediate duplicate fetch.
    fetchMock.mockReset();
    openWorkspaceMock.mockReset();
    wordDocPrintViewerSpy.mockReset();
    fetchMock
      .mockResolvedValueOnce({ headers: new Headers(), ok: false, status: 403 })
      .mockResolvedValueOnce(new Response("", { status: 504 }));

    const busyView = render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-busy-wd"]}>
          <SharePage docId="doc-busy-wd" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    await screen.findByTestId("mock-word-doc-print-viewer");
    const busyProps = wordDocPrintViewerSpy.mock.calls[0]?.[0] as {
      publicTransport?: {
        fetchMeta: (opts: {
          markupMode: "no_markup";
          showComments: boolean;
        }) => Promise<unknown>;
      };
    };
    await expect(
      busyProps.publicTransport!.fetchMeta({
        markupMode: "no_markup",
        showComments: false,
      }),
    ).rejects.toMatchObject({ status: 504 });
    expect(fetchMock).toHaveBeenCalledTimes(2);
    expect(openWorkspaceMock).not.toHaveBeenCalled();
    busyView.unmount();

    // 3. Authenticated HEAD with editor-kind: word_document whose public share is disabled (404)
    // must fail closed to 404 without touching StaticCloudDocStorage.
    fetchMock.mockReset();
    openWorkspaceMock.mockReset();
    fetchMock
      .mockResolvedValueOnce({
        headers: new Headers({ "editor-kind": "word_document" }),
        ok: true,
        status: 200,
      })
      .mockResolvedValueOnce(new Response("", { status: 404 }));

    const deniedView = render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-private-wd"]}>
          <SharePage docId="doc-private-wd" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );

    const denied = await screen.findByTestId("mock-404");
    expect(denied.dataset.noPermission).toBe("true");
    expect(openWorkspaceMock).not.toHaveBeenCalled();
    deniedView.unmount();

    // 4. Anonymous 401 on a non-Word doc (word-meta 404) fails closed to 404.
    fetchMock.mockReset();
    openWorkspaceMock.mockReset();
    fetchMock
      .mockResolvedValueOnce({ headers: new Headers(), ok: false, status: 401 })
      .mockResolvedValueOnce(new Response("", { status: 404 }));

    render(
      <MyoxusUIProvider>
        <MemoryRouter initialEntries={["/workspace/ws-1/doc-std"]}>
          <SharePage docId="doc-std" workspaceId="ws-1" />
        </MemoryRouter>
      </MyoxusUIProvider>,
    );
    const stdDenied = await screen.findByTestId("mock-404");
    expect(stdDenied.dataset.noPermission).toBe("true");
    expect(openWorkspaceMock).not.toHaveBeenCalled();
  });
});
