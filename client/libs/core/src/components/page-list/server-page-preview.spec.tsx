/** @vitest-environment happy-dom */
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocsService } from "@myoxus/core/modules/doc";
import { DocSummaryService } from "@myoxus/core/modules/doc-summary";
import { GuardService } from "@myoxus/core/modules/permissions";
import { WorkspaceServerService } from "@myoxus/core/modules/server";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { Framework, FrameworkRoot, LiveData } from "@myoxus/infra";
import type { DocumentExcerptDocument } from "@myoxus/ui-facade";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
  waitFor,
} from "@testing-library/react";
import { BehaviorSubject, Subject } from "rxjs";
import {
  afterAll,
  afterEach,
  beforeAll,
  describe,
  expect,
  test,
  vi,
} from "vitest";

import { DocSummaryStore } from "../../modules/doc-summary/stores/doc-summary";
import { PagePreview } from "./preview-surface";
import { sanitizeTemplatePreviewExcerpt } from "./server-page-preview";
import { requestPagePreviewExcerpt } from "./server-page-preview-request";

const observed = new Set<Element>();
const callbacks = new Map<Element, IntersectionObserverCallback>();

beforeAll(() => {
  vi.stubGlobal(
    "IntersectionObserver",
    class {
      private readonly cb: IntersectionObserverCallback;
      constructor(callback: IntersectionObserverCallback) {
        this.cb = callback;
      }
      observe(target: Element) {
        observed.add(target);
        callbacks.set(target, this.cb);
      }
      unobserve(target: Element) {
        observed.delete(target);
        callbacks.delete(target);
      }
      disconnect() {
        observed.clear();
        callbacks.clear();
      }
    },
  );
});
afterAll(() => vi.unstubAllGlobals());

function visibility(visible: boolean) {
  act(() => {
    const grouped = new Map<
      IntersectionObserverCallback,
      IntersectionObserverEntry[]
    >();
    for (const target of observed) {
      const cb = callbacks.get(target);
      if (!cb) continue;
      const entries = grouped.get(cb) ?? [];
      entries.push({
        target,
        isIntersecting: visible,
      } as IntersectionObserverEntry);
      grouped.set(cb, entries);
    }
    for (const [cb, entries] of grouped) {
      cb(entries, {} as IntersectionObserver);
    }
  });
}

const disposals: Array<() => void> = [];
afterEach(() => {
  cleanup();
  for (const dispose of disposals.splice(0)) dispose();
  vi.restoreAllMocks();
});

function excerptPayload(
  text: string,
  opts?: Partial<DocumentExcerptDocument>,
): DocumentExcerptDocument {
  return {
    title: "Test Document",
    blocks: [{ kind: "paragraph", text: [{ text }] }],
    partial: false,
    truncated: false,
    ...opts,
  };
}

function batchResponse(
  items: Record<
    string,
    {
      status: "ready" | "empty" | "unsupported" | "unavailable" | "failed";
      revision?: string;
      excerpt?: DocumentExcerptDocument;
    }
  >,
): Response {
  return new Response(JSON.stringify({ items }), {
    status: 200,
    headers: { "content-type": "application/json" },
  });
}

function setup() {
  const requests: Array<{
    url: string;
    body: { docIds: string[] };
    signal: AbortSignal;
    resolve: (response: Response) => void;
  }> = [];
  const read$ = new LiveData<boolean | undefined>(true);
  const account$ = new LiveData({ id: "alice" });
  const updates = new Subject<{ docId: string }>();
  const sync = new BehaviorSubject({ syncing: false, synced: true });
  const blobs = new BehaviorSubject({ uploading: 0 });
  const workspace = {
    id: "workspace-a",
    flavour: "cloud",
    engine: {
      doc: {
        storage: {
          subscribeDocUpdate: (
            callback: (update: { docId: string }) => void,
          ) => {
            const sub = updates.subscribe(callback);
            return () => sub.unsubscribe();
          },
        },
        docState$: () => sync,
      },
      blob: { state$: blobs },
    },
  };
  const server = {
    id: "server-a",
    account$,
    config$: new LiveData({
      preview: {
        maxConcurrentRequests: 2,
        requestTimeoutMs: 5000,
        retryCount: 0,
      },
    }),
    fetch: vi.fn(
      (url: string, init: RequestInit) =>
        new Promise<Response>((resolve) =>
          requests.push({
            url,
            body: JSON.parse(String(init.body ?? "{}")) as { docIds: string[] },
            signal: init.signal!,
            resolve,
          }),
        ),
    ),
  };
  const record = {
    trash$: new LiveData(false),
    title$: new LiveData("Doc title"),
    updatedAt$: new LiveData(1),
  };
  const open = vi.fn(() => {
    throw new Error("Cloud previews must not open editor stores");
  });
  const index = vi.fn(() => {
    throw new Error("Cloud previews must not initialize the local indexer");
  });
  const framework = new Framework();
  framework.service(WorkspaceService, {
    workspace,
  } as unknown as WorkspaceService);
  framework.service(WorkspaceServerService, {
    server$: new LiveData(server),
  } as unknown as WorkspaceServerService);
  framework.service(DocsService, {
    list: { doc$: () => new LiveData(record) },
    open,
  } as unknown as DocsService);
  framework.service(GuardService, {
    can$: () => read$,
  } as unknown as GuardService);
  const cache = new BehaviorSubject<string | undefined>("Server summary");
  framework.store(
    DocSummaryStore,
    () =>
      new DocSummaryStore(
        { workspace } as never,
        {
          server: {
            gql: async () => ({
              workspace: { doc: { summary: "Server summary" } },
            }),
          },
        } as never,
        {
          watch: () => cache,
          set: async (_key: string, value: string) => cache.next(value),
        } as never,
      ),
  );
  framework.service(DocSummaryService, (provider) => {
    const store = provider.get(DocSummaryStore);
    vi.spyOn(store, "watchDocSummaryFromIndexer").mockImplementation(index);
    return new DocSummaryService(
      { workspace } as never,
      store,
      {
        flags: { enable_battery_save_mode: { value: false } },
      } as never,
      { server: null } as never,
    );
  });
  const provider = framework.provider();
  const summaries = provider.get(DocSummaryService);
  disposals.push(() => {
    requests.forEach((request) => request.resolve(batchResponse({})));
    provider.dispose();
  });
  const navigate = vi.fn();
  const content = (pageId: string, inventoryPreview?: "grid" | "masonry") => (
    <MyoxusUIProvider>
      <FrameworkRoot framework={provider}>
        <div onClick={navigate}>
          <PagePreview
            pageId={pageId}
            variant="image"
            inventoryPreview={inventoryPreview}
          />
        </div>
      </FrameworkRoot>
    </MyoxusUIProvider>
  );
  const multiContent = (
    pageIds: string[],
    inventoryPreview?: "grid" | "masonry",
  ) => (
    <MyoxusUIProvider>
      <FrameworkRoot framework={provider}>
        <div onClick={navigate}>
          {pageIds.map((id) => (
            <PagePreview
              key={id}
              pageId={id}
              variant="image"
              inventoryPreview={inventoryPreview}
            />
          ))}
        </div>
      </FrameworkRoot>
    </MyoxusUIProvider>
  );
  const textContent = (pageId: string) => (
    <MyoxusUIProvider>
      <FrameworkRoot framework={provider}>
        <PagePreview
          pageId={pageId}
          visibleListSnippet
          fallback="Snippet pending"
          emptyFallback="Snippet empty"
        />
      </FrameworkRoot>
    </MyoxusUIProvider>
  );
  const view = render(content("a"));
  return {
    ...view,
    requests,
    read$,
    account$,
    record,
    updates,
    sync,
    blobs,
    server,
    open,
    index,
    navigate,
    summaries,
    changeDoc: (id: string) => view.rerender(content(id)),
    showMany: (ids: string[], layout: "grid" | "masonry" = "grid") =>
      view.rerender(multiContent(ids, layout)),
    showInventory: (layout: "grid" | "masonry") =>
      view.rerender(content("a", layout)),
    showText: (id: string) => view.rerender(textContent(id)),
  };
}

describe("cloud PagePreview batched excerpt consumption", () => {
  test("switches between masonry and grid without re-requesting the excerpt", async () => {
    const view = setup();
    view.showInventory("masonry");
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(1));
    expect(view.requests[0]?.url).toBe(
      "/api/workspaces/workspace-a/docs/preview-excerpts",
    );
    expect(view.requests[0]?.body).toEqual({ docIds: ["a"] });

    act(() =>
      view.requests[0]?.resolve(
        batchResponse({
          a: {
            status: "ready",
            revision: "4",
            excerpt: excerptPayload("Structured body excerpt", {
              partial: true,
            }),
          },
        }),
      ),
    );
    const rendered = await screen.findByText("Structured body excerpt");
    expect(
      rendered
        .closest('[data-myoxus-ui-role="document-excerpt-preview"]')
        ?.getAttribute("data-mode"),
    ).toBe("masonry");

    view.showInventory("grid");
    expect(
      screen
        .getByText("Structured body excerpt")
        .closest('[data-myoxus-ui-role="document-excerpt-preview"]')
        ?.getAttribute("data-mode"),
    ).toBe("grid");
    expect(view.requests).toHaveLength(1);
  });

  test("coalesces multiple visible cards in the same frame into one batch POST request", async () => {
    const view = setup();
    view.showMany(["a", "b", "c"], "grid");
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(1));
    expect(view.requests[0]?.body.docIds).toEqual(["a", "b", "c"]);

    act(() =>
      view.requests[0]?.resolve(
        batchResponse({
          a: {
            status: "ready",
            revision: "1",
            excerpt: excerptPayload("Alpha"),
          },
          b: { status: "empty", revision: "1" },
          c: { status: "unsupported" },
        }),
      ),
    );
    await screen.findByText("Alpha");
    expect(
      document
        .querySelector('[data-doc-id="b"]')
        ?.getAttribute("data-page-preview"),
    ).toBe("empty");
    expect(
      document
        .querySelector('[data-doc-id="c"]')
        ?.getAttribute("data-page-preview"),
    ).toBe("unsupported");
  });

  test("acquires a list snippet only while its row is visible", async () => {
    const view = setup();
    const snippet = new BehaviorSubject<string | undefined>(undefined);
    const acquire = vi
      .spyOn(view.summaries, "watchVisibleListSnippet")
      .mockReturnValue(snippet);
    view.showText("a");

    expect(screen.getByText("Snippet pending")).toBeDefined();
    expect(acquire).not.toHaveBeenCalled();
    visibility(false);
    expect(acquire).not.toHaveBeenCalled();

    visibility(true);
    await waitFor(() => expect(acquire).toHaveBeenCalledExactlyOnceWith("a"));
    expect(screen.getByText("Snippet pending")).toBeDefined();
    act(() => snippet.next("Loaded snippet"));
    expect(screen.getByText("Loaded snippet")).toBeDefined();
    act(() => snippet.next(""));
    expect(screen.getByText("Snippet empty")).toBeDefined();
  });

  test("cancels hidden in-flight work and discards late results before resuming demand", async () => {
    const view = setup();
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(1));
    visibility(false);
    expect(view.requests[0]?.signal.aborted).toBe(true);
    await act(async () =>
      view.requests[0]?.resolve(
        batchResponse({
          a: { status: "ready", excerpt: excerptPayload("Stale text") },
        }),
      ),
    );
    expect(screen.queryByText("Stale text")).toBeNull();
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(2));
    await act(async () =>
      view.requests[1]?.resolve(
        batchResponse({
          a: { status: "ready", excerpt: excerptPayload("Fresh text") },
        }),
      ),
    );
    await screen.findByText("Fresh text");
  });

  test.each(["update", "upload", "sync", "trash", "account"])(
    "invalidates a hidden ready excerpt immediately on %s",
    async (cause) => {
      const view = setup();
      visibility(true);
      await waitFor(() => expect(view.requests).toHaveLength(1));
      await act(async () =>
        view.requests[0]?.resolve(
          batchResponse({
            a: { status: "ready", excerpt: excerptPayload("Initial excerpt") },
          }),
        ),
      );
      await screen.findByText("Initial excerpt");
      visibility(false);
      act(() => {
        if (cause === "update") view.updates.next({ docId: "a" });
        if (cause === "upload") {
          view.blobs.next({ uploading: 1 });
          view.blobs.next({ uploading: 0 });
        }
        if (cause === "sync") {
          view.sync.next({ syncing: true, synced: false });
          view.sync.next({ syncing: false, synced: true });
        }
        if (cause === "trash") view.record.trash$.next(true);
        if (cause === "account") view.account$.next({ id: "bob" });
      });
      expect(screen.queryByText("Initial excerpt")).toBeNull();
      expect(view.requests).toHaveLength(1);
      visibility(true);
      if (cause === "trash") {
        expect(view.requests).toHaveLength(1);
      } else {
        await waitFor(() => expect(view.requests).toHaveLength(2));
        await act(async () =>
          view.requests[1]?.resolve(
            batchResponse({
              a: {
                status: "ready",
                excerpt: excerptPayload("Refreshed excerpt"),
              },
            }),
          ),
        );
        await screen.findByText("Refreshed excerpt");
      }
    },
  );

  test("isolates late results across doc/account changes and clears revoked access without hydration", async () => {
    const view = setup();
    expect(view.requests).toHaveLength(0);
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(1));
    view.changeDoc("b");
    expect(view.requests[0]?.signal.aborted).toBe(true);
    await act(async () =>
      view.requests[0]?.resolve(
        batchResponse({
          a: { status: "ready", excerpt: excerptPayload("Doc A") },
        }),
      ),
    );
    await waitFor(() => expect(view.requests).toHaveLength(2));
    expect(view.requests[1]?.body.docIds).toEqual(["b"]);
    expect(screen.queryByText("Doc A")).toBeNull();
    await act(async () =>
      view.requests[1]?.resolve(
        batchResponse({
          b: { status: "ready", excerpt: excerptPayload("Doc B Alice") },
        }),
      ),
    );
    await screen.findByText("Doc B Alice");
    act(() => view.account$.next({ id: "bob" }));
    expect(screen.queryByText("Doc B Alice")).toBeNull();
    await waitFor(() => expect(view.requests).toHaveLength(3));
    await act(async () =>
      view.requests[2]?.resolve(
        batchResponse({
          b: { status: "ready", excerpt: excerptPayload("Doc B Bob") },
        }),
      ),
    );
    await screen.findByText("Doc B Bob");
    act(() => view.read$.next(false));
    expect(screen.queryByText("Doc B Bob")).toBeNull();
    expect(screen.queryByText("Server summary")).toBeNull();
    expect(view.open).not.toHaveBeenCalled();
    expect(view.index).not.toHaveBeenCalled();
  });

  test("retries a failed excerpt without opening the card and serves cached excerpts on remount", async () => {
    const view = setup();
    visibility(true);
    await waitFor(() => expect(view.requests).toHaveLength(1));
    await act(async () =>
      view.requests[0]?.resolve(new Response(null, { status: 500 })),
    );
    fireEvent.click(await screen.findByRole("button", { name: "Retry" }));
    expect(view.navigate).not.toHaveBeenCalled();
    await waitFor(() => expect(view.requests).toHaveLength(2));
    await act(async () =>
      view.requests[1]?.resolve(
        batchResponse({
          a: { status: "ready", excerpt: excerptPayload("Recovered body") },
        }),
      ),
    );
    await screen.findByText("Recovered body");

    // Switching back and forth uses the warm client LRU cache with zero extra requests.
    view.changeDoc("b");
    view.changeDoc("a");
    expect(screen.getByText("Recovered body")).toBeDefined();
  });

  test("batched request helper keeps other callers alive if one caller aborts", async () => {
    const fetch = vi.fn().mockResolvedValue(
      batchResponse({
        a: { status: "ready", excerpt: excerptPayload("A") },
        b: { status: "ready", excerpt: excerptPayload("B") },
      }),
    );
    const server = { fetch } as never;
    const policy = {
      maxConcurrentRequests: 2,
      requestTimeoutMs: 5000,
      retryCount: 0,
    };
    const abortA = new AbortController();
    const abortB = new AbortController();
    const pA = requestPagePreviewExcerpt(
      server,
      "workspace-a",
      "a",
      policy,
      abortA.signal,
    );
    const pB = requestPagePreviewExcerpt(
      server,
      "workspace-a",
      "b",
      policy,
      abortB.signal,
    );
    abortA.abort(new Error("scrolled away"));
    await expect(pA).rejects.toThrow("scrolled away");
    await expect(pB).resolves.toMatchObject({ state: "ready" });
    expect(fetch).toHaveBeenCalledTimes(1);
  });

  test("sanitizeTemplatePreviewExcerpt substitutes raw mustache tokens and suppresses repeated unset table cells", () => {
    const raw: DocumentExcerptDocument = {
      title: "Wochenrückblick {{week}} — {{workspace.name}}",
      partial: false,
      truncated: false,
      blocks: [
        {
          kind: "paragraph",
          text: [
            {
              text: "Erstellt von {{creator.name}} am {{date_long}} ({{calendar.iso_week_year}})",
            },
          ],
        },
        {
          kind: "table",
          rows: [
            [[{ text: "Feld" }], [{ text: "Wert" }]],
            [[{ text: "Status" }], [{ text: "Nicht gesetzt" }]],
            [
              [{ text: "Ort" }],
              [
                { text: "Nicht gesetzt" },
                { text: " · " },
                { text: "Nicht gesetzt" },
              ],
            ],
            [[{ text: "Bearbeiter" }], [{ text: "{{actor.name}}" }]],
          ],
        },
        {
          kind: "paragraph",
          text: [
            { text: "Fokus: " },
            { text: "Nicht gesetzt" },
            { text: " und " },
            { text: "Not set" },
          ],
        },
      ],
    };

    const clean = sanitizeTemplatePreviewExcerpt(raw, {
      locale: "de-DE",
      workspaceName: "Alpha",
      notSetLabel: "Nicht gesetzt",
    });

    expect(clean.title).toBe("Wochenrückblick KW 12 — Alpha");
    expect(clean.title).not.toContain("{{");
    expect(clean.blocks[0]).toMatchObject({
      kind: "paragraph",
      text: [
        {
          text: expect.stringMatching(
            /Erstellt von Alex Rivera am .*2026.*\(2026-W12\)/,
          ),
        },
      ],
    });
    expect(clean.blocks[1]).toEqual({
      kind: "table",
      rows: [
        [[{ text: "Feld" }], [{ text: "Wert" }]],
        [[{ text: "Status" }], [{ text: "–" }]],
        [[{ text: "Ort" }], [{ text: "–" }]],
        [[{ text: "Bearbeiter" }], [{ text: "Alex Rivera" }]],
      ],
    });
    expect(clean.blocks[2]).toEqual({
      kind: "paragraph",
      text: [
        { text: "Fokus: " },
        { text: "–" },
        { text: " und " },
        { text: "–" },
      ],
    });
  });
});
