// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { LiveData } from "@myoxus/infra";
import type { DocMode, ReferenceParams } from "@virgultum/editor/model";
import { describe, expect, test, vi } from "vitest";

import { Editor, ensureEdgelessSurface } from "./editor";

const createDoc = ({
  hasRoot = true,
  hasSurface = false,
  readonly = false,
}: {
  hasRoot?: boolean;
  hasSurface?: boolean;
  readonly?: boolean;
}) => {
  let surface = hasSurface;
  const addBlock = vi.fn(() => {
    surface = true;
    return "surface-id";
  });

  return {
    doc: {
      getBlocksByFlavour: vi.fn(() => (surface ? [{ id: "surface-id" }] : [])),
      root: hasRoot ? { id: "root-id" } : null,
      readonly,
      addBlock,
    },
    addBlock,
  };
};

describe("ensureEdgelessSurface", () => {
  test("adds the canonical surface to a writable Page-only document", () => {
    const { doc, addBlock } = createDoc({});

    expect(ensureEdgelessSurface(doc as never)).toBe(true);
    expect(addBlock).toHaveBeenCalledWith("myoxus:surface", {}, "root-id");
  });

  test("does not duplicate an existing surface", () => {
    const { doc, addBlock } = createDoc({ hasSurface: true });

    expect(ensureEdgelessSurface(doc as never)).toBe(true);
    expect(addBlock).not.toHaveBeenCalled();
  });

  test.each([
    { hasRoot: false, readonly: false },
    { hasRoot: true, readonly: true },
  ])("keeps an unrepairable document out of Edgeless", (options) => {
    const { doc, addBlock } = createDoc(options);

    expect(ensureEdgelessSurface(doc as never)).toBe(false);
    expect(addBlock).not.toHaveBeenCalled();
  });
});

test("a route without a mode follows late metadata while an explicit Page choice remains authoritative", async () => {
  const route = new LiveData<ReferenceParams>({});
  const primaryMode = new LiveData<DocMode>("page");
  const mode = new LiveData<DocMode>("page");
  const harness = {
    workbenchView: null,
    scrollPosition: { page: null, edgeless: null },
    doc: { primaryMode$: primaryMode },
    mode$: mode,
    selector$: new LiveData(undefined),
    setMode: (value: DocMode) => {
      mode.next(value);
      return true;
    },
    setSelector: vi.fn(),
  };
  const unbind = Editor.prototype.bindWorkbenchView.call(
    harness as never,
    {
      getScrollPosition: () => null,
      queryString$: () => route,
      updateQueryString: vi.fn(),
    } as never,
  );
  try {
    primaryMode.next("edgeless");
    await vi.waitFor(() => expect(mode.value).toBe("edgeless"));
    expect(route.value).toEqual({});
    route.next({ mode: "page" });
    await vi.waitFor(() => expect(mode.value).toBe("page"));
    primaryMode.next("page");
    primaryMode.next("edgeless");
    expect(mode.value).toBe("page");
  } finally {
    unbind();
  }
});

test("a deferred source render cannot clear or select over a newer check location", async () => {
  let finishRender!: () => void;
  const updateComplete = new Promise<void>((resolve) => {
    finishRender = resolve;
  });
  const origin = document.createElement("div");
  document.body.append(origin);
  const title = document.createElement("div");
  const richText = document.createElement("rich-text");
  const inline = {
    focusEnd: vi.fn(),
    waitForUpdate: vi.fn(async () => {}),
    syncInlineRange: vi.fn(),
    setInlineRange: vi.fn(),
  };
  Object.assign(richText, { inlineEditor: inline });
  title.append(richText);
  origin.append(title);
  const old = {
    result: { sourceDocId: "source", isCurrent: vi.fn(() => false) },
    diagnostic: { kind: "title", blockId: "page", start: 0, length: 9 },
  };
  const current = {
    result: { sourceDocId: "source", isCurrent: vi.fn(() => true) },
    diagnostic: { kind: "title", blockId: "page", start: 12, length: 17 },
  };
  // Both requests enter the same asynchronous native renderer. The first
  // capture becomes stale while the newer capture is waiting for that render.
  old.result.isCurrent.mockReturnValue(true);
  const checks = { location$: new LiveData<typeof current | null>(old) };
  const harness = {
    editorContainer$: new LiveData(null),
    doc: { id: "source" },
    mode$: new LiveData("page"),
    scrollPosition: { page: null, edgeless: null },
    focusAt$: new LiveData(null),
    framework: { getOptional: () => checks },
    isPresenting$: new LiveData(false),
  };
  const unbind = Editor.prototype.bindEditorContainer.call(
    harness as never,
    {
      origin,
      updateComplete,
      host: { std: { get: () => undefined } },
    } as never,
    title as never,
  );
  try {
    old.result.isCurrent.mockReturnValue(false);
    checks.location$.setValue(current);
    finishRender();
    await vi.waitFor(() =>
      expect(inline.setInlineRange).toHaveBeenCalledOnce(),
    );
    expect(inline.syncInlineRange).toHaveBeenCalledExactlyOnceWith({
      index: 12,
      length: 17,
    });
    expect(inline.setInlineRange).toHaveBeenCalledExactlyOnceWith({
      index: 12,
      length: 17,
    });
    expect(checks.location$.value).toBeNull();
  } finally {
    unbind();
    origin.remove();
  }
});

test("cold `?mode=edgeless` route overrides primaryMode=page once root hydrates and falls back honestly for readonly Page-only docs", async () => {
  const rootAddedListeners: Array<() => void> = [];
  const blockUpdatedListeners: Array<
    (event: { type: string; flavour: string }) => void
  > = [];
  let hasSurface = false;
  const route = new LiveData<ReferenceParams>({ mode: "edgeless" });
  const primaryMode = new LiveData<DocMode>("page");
  const mode = new LiveData<DocMode>("page");
  const updateQueryString = vi.fn();
  const harness = {
    workbenchView: null as unknown,
    pendingWorkbenchMode: null as DocMode | null,
    scrollPosition: { page: null, edgeless: null },
    doc: {
      primaryMode$: primaryMode,
      virgultumDoc: {
        getBlocksByFlavour: (flavour: string) =>
          flavour === "myoxus:surface" && hasSurface
            ? [{ id: "surface-1" }]
            : [],
        slots: {
          rootAdded: {
            subscribe: (cb: () => void) => {
              rootAddedListeners.push(cb);
              return { unsubscribe: vi.fn() };
            },
          },
          blockUpdated: {
            subscribe: (
              cb: (event: { type: string; flavour: string }) => void,
            ) => {
              blockUpdatedListeners.push(cb);
              return { unsubscribe: vi.fn() };
            },
          },
        },
      },
    },
    mode$: mode,
    selector$: new LiveData(undefined),
    setMode: (value: DocMode) => {
      if (value === "edgeless" && !hasSurface) return false;
      mode.next(value);
      return true;
    },
    setSelector: vi.fn(),
  };

  const unbind = Editor.prototype.bindWorkbenchView.call(
    harness as never,
    {
      getScrollPosition: () => null,
      queryString$: () => route,
      updateQueryString,
    } as never,
  );
  try {
    expect(mode.value).toBe("page");
    expect(harness.pendingWorkbenchMode).toBe("edgeless");
    expect(updateQueryString).not.toHaveBeenCalled();

    // Without a persisted surface, rootAdded waits for permission-gated mount.
    for (const listener of rootAddedListeners) listener();
    await Promise.resolve();
    expect(mode.value).toBe("page");
    expect(harness.pendingWorkbenchMode).toBe("edgeless");

    // Late surface arrival via blockUpdated resolves Edgeless eagerly as well.
    hasSurface = true;
    for (const listener of blockUpdatedListeners) {
      listener({ type: "add", flavour: "myoxus:surface" });
    }
    await vi.waitFor(() => expect(mode.value).toBe("edgeless"));
    expect(harness.pendingWorkbenchMode).toBeNull();
  } finally {
    unbind();
  }

  // Readonly Page-only fallback via bindPageOrigin must sync `virgultumDoc.readonly`
  // before resolving a pending Edgeless route, blocking surface creation in both
  // `false -> true` and stale `true -> false` transitions.
  const readonlyUpdateQuery = vi.fn();
  const readonlyAddBlock = vi.fn();
  const readonlyDoc = {
    readonly: false,
    root: { id: "root-1" },
    getBlocksByFlavour: () => [],
    addBlock: readonlyAddBlock,
  };
  const readonlyHarness = {
    workbenchView: {
      updateQueryString: readonlyUpdateQuery,
      setScrollPosition: vi.fn(),
    },
    pendingWorkbenchMode: "edgeless" as DocMode | null,
    nativeOrigin$: new LiveData<HTMLElement | null>(null),
    pageBlockSelection: undefined,
    scrollPosition: { page: null, edgeless: null },
    mode$: new LiveData<DocMode>("page"),
    doc: {
      virgultumDoc: readonlyDoc,
    },
    framework: { getOptional: () => undefined },
    setMode: Editor.prototype.setMode,
  };
  const origin = document.createElement("div");
  const unbindPage = Editor.prototype.bindPageOrigin.call(
    readonlyHarness as never,
    origin,
    null,
    () => [],
    { readonly: true },
  );
  try {
    expect(readonlyDoc.readonly).toBe(true);
    expect(readonlyAddBlock).not.toHaveBeenCalled();
    expect(readonlyHarness.mode$.value).toBe("page");
    expect(readonlyHarness.pendingWorkbenchMode).toBeNull();
    expect(readonlyUpdateQuery).toHaveBeenCalledWith(
      { mode: "page" },
      { replace: true },
    );
    expect(readonlyHarness.nativeOrigin$.value).toBe(origin);
  } finally {
    unbindPage();
  }
  expect(readonlyHarness.nativeOrigin$.value).toBeNull();

  // Writable Page-only handoff must succeed even when `virgultumDoc.readonly`
  // is still `true` from an earlier readonly/trash session before parent layout
  // effects run, and must not retain a detached Page origin or callback.
  let handoffHasSurface = false;
  const handoffAddBlock = vi.fn(() => {
    handoffHasSurface = true;
  });
  const handoffDoc = {
    readonly: true,
    root: { id: "root-2" },
    getBlocksByFlavour: () => (handoffHasSurface ? [{ id: "surface-2" }] : []),
    addBlock: handoffAddBlock,
  };
  const handoffHarness = {
    workbenchView: {
      updateQueryString: vi.fn(),
      setScrollPosition: vi.fn(),
    },
    pendingWorkbenchMode: "edgeless" as DocMode | null,
    nativeOrigin$: new LiveData<HTMLElement | null>(null),
    pageBlockSelection: undefined as (() => string[]) | undefined,
    scrollPosition: { page: null, edgeless: null },
    mode$: new LiveData<DocMode>("page"),
    doc: {
      virgultumDoc: handoffDoc,
    },
    framework: { getOptional: () => undefined },
    setMode: Editor.prototype.setMode,
  };
  const unbindHandoff = Editor.prototype.bindPageOrigin.call(
    handoffHarness as never,
    origin,
    null,
    () => ["block-1"],
    { readonly: false },
  );
  expect(handoffDoc.readonly).toBe(false);
  expect(handoffAddBlock).toHaveBeenCalledWith("myoxus:surface", {}, "root-2");
  expect(handoffHarness.mode$.value).toBe("edgeless");
  expect(handoffHarness.pendingWorkbenchMode).toBeNull();
  expect(handoffHarness.nativeOrigin$.value).toBeNull();
  expect(handoffHarness.pageBlockSelection).toBeUndefined();
  unbindHandoff();
});
