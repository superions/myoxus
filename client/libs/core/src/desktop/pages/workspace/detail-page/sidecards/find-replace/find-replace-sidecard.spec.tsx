// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import {
  EditorScope,
  EditorService,
  type Editor,
} from "@myoxus/core/modules/editor";
import { FindReplaceService } from "@myoxus/core/modules/find-replace";
import { ViewService } from "@myoxus/core/modules/workbench";
import { Framework, FrameworkScope, LiveData } from "@myoxus/infra";
import { MyoxusUIProvider } from "@myoxus/ui-facade/provider";
import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import {
  act,
  cleanup,
  fireEvent,
  render,
  screen,
} from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import { FindReplacePanel } from "./panel";

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get(target, prop) {
          if (prop === "language") return target.language;
          return (params?: Record<string, unknown>) =>
            params ? `${String(prop)}:${JSON.stringify(params)}` : String(prop);
        },
      },
    ),
}));

function createHarness(opts?: {
  mode?: "page" | "edgeless";
  transient?: boolean;
  transientOverride?: boolean;
}) {
  const workspace = new TestWorkspace({ id: "fr-panel-ws" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      SurfaceBlockSchemaExtension,
      NoteBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", { title: new Text("Title") });
  store.addBlock("myoxus:surface", {}, rootId);
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  store.addBlock(
    "myoxus:paragraph",
    { text: new Text("hello world hello") },
    noteId,
  );
  store.captureSync();

  const mode$ = new LiveData<"page" | "edgeless">(opts?.mode ?? "page");
  const trash$ = new LiveData<boolean>(false);
  const journalDate$ = new LiveData<string | null>(null);
  const setMode = vi.fn((next: "page" | "edgeless") => mode$.next(next));

  const editor = {
    mode$,
    setMode,
    nativeOrigin$: new LiveData<HTMLElement | null>(null),
    editorContainer$: new LiveData<null>(null),
    doc: {
      virgultumDoc: store,
      trash$,
      journalDate$,
    },
  } as unknown as Editor;

  const dismissTransientTool = vi.fn();
  const view = {
    isTransientTool: vi.fn(() => Boolean(opts?.transient)),
    hasTransientToolOverride: vi.fn(() =>
      Boolean(opts?.transient || opts?.transientOverride),
    ),
    dismissTransientTool,
  };

  const framework = new Framework();
  framework.service(ViewService, () => ({ view }) as unknown as ViewService);
  framework
    .scope(EditorScope)
    .service(EditorService, [EditorScope])
    .service(FindReplaceService, [EditorService]);

  const scope = framework.provider().createScope(EditorScope, { editor });
  const service = scope.get(FindReplaceService);

  return { scope, service, store, setMode, dismissTransientTool };
}

describe("FindReplacePanel", () => {
  afterEach(() => {
    cleanup();
  });

  test("hides Replace controls in read-only mode and cleans up on unmount", () => {
    const { scope, service } = createHarness();
    const deactivateSpy = vi.spyOn(service, "deactivate");

    const { unmount } = render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    expect(service.active$.value).toBe(true);
    expect(screen.queryByTestId("find-replace-toggle-replace")).toBeNull();
    expect(screen.queryByTestId("find-replace-replace-section")).toBeNull();

    unmount();
    expect(deactivateSpy).toHaveBeenCalledTimes(1);
    expect(service.active$.value).toBe(false);
    scope.dispose();
  });

  test("renders Regex error, disables Preserve Case under Regex, guards capped matches, and triggers cross-mode switch", () => {
    const { scope, service, setMode } = createHarness();

    render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    // Open Replace section
    fireEvent.click(screen.getByTestId("find-replace-toggle-replace"));
    const preserveBtn = screen.getByTestId(
      "find-replace-opt-preserve-case",
    ) as HTMLButtonElement;
    expect(preserveBtn.disabled).toBe(false);

    // Toggle Regex on → Preserve Case becomes disabled
    fireEvent.click(screen.getByTestId("find-replace-opt-regex"));
    expect(preserveBtn.disabled).toBe(true);

    // Type invalid regex → error alert appears
    const findInput = screen.getByTestId(
      "find-replace-find-input",
    ) as HTMLInputElement;
    fireEvent.change(findInput, { target: { value: "[unclosed" } });
    expect(screen.getByTestId("find-replace-regex-error")).toBeTruthy();

    // Valid regex clears error
    fireEvent.change(findInput, { target: { value: "hello" } });
    expect(screen.queryByTestId("find-replace-regex-error")).toBeNull();
    expect(screen.getByTestId("find-replace-count").textContent).toBe("1 / 2");

    // Simulate capped matches → warning alert disables Replace all while keeping single Replace available
    act(() => {
      service.capped$.next(true);
    });
    expect(screen.getByTestId("find-replace-capped-warning")).toBeTruthy();
    expect(
      (screen.getByTestId("find-replace-replace-btn") as HTMLButtonElement)
        .disabled,
    ).toBe(false);
    expect(
      (screen.getByTestId("find-replace-replace-all-btn") as HTMLButtonElement)
        .disabled,
    ).toBe(true);

    // Simulate cross-mode matches → hint strip + 1-click mode switch
    act(() => {
      service.capped$.next(false);
      service.otherModeMatchCount$.next(3);
    });
    expect(screen.getByTestId("find-replace-other-mode-hint")).toBeTruthy();
    fireEvent.click(screen.getByTestId("find-replace-switch-mode"));
    expect(setMode).toHaveBeenCalledWith("edgeless");

    scope.dispose();
  });

  test("Escape dismisses a transient dashlet from any focused control and isJournal update preserves active query", () => {
    const { scope, service, dismissTransientTool } = createHarness({
      transient: true,
    });

    const { rerender } = render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    const findInput = screen.getByTestId("find-replace-find-input");
    fireEvent.change(findInput, { target: { value: "hello" } });
    expect(service.query$.value).toBe("hello");

    // Dynamic isJournal update must sync without deactivating or wiping query
    rerender(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );
    expect(service.active$.value).toBe(true);
    expect(service.query$.value).toBe("hello");

    // Pressing Escape on a button inside the panel also dismisses once
    const nextButton = screen.getByTestId("find-replace-next");
    fireEvent.keyDown(nextButton, { key: "Escape" });
    expect(dismissTransientTool).toHaveBeenCalledTimes(1);
    expect(dismissTransientTool).toHaveBeenCalledWith("find-replace");

    scope.dispose();
  });

  test("selects newly prefilled query immediately when Ctrl+F fires while panel is already open with empty query", () => {
    const { scope, service } = createHarness();

    render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    const findInput = screen.getByTestId(
      "find-replace-find-input",
    ) as HTMLInputElement;
    expect(findInput.value).toBe("");

    act(() => {
      service.setQuery("hello", { jump: true });
      service.requestFocus("find");
    });

    expect(findInput.value).toBe("hello");
    expect(findInput.selectionStart).toBe(0);
    expect(findInput.selectionEnd).toBe(5);

    scope.dispose();
  });

  test("Escape dismisses a transiently expanded pinned-collapsed dashlet via hasTransientToolOverride", () => {
    const { scope, dismissTransientTool } = createHarness({
      transient: false,
      transientOverride: true,
    });

    render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    fireEvent.keyDown(screen.getByTestId("find-replace-find-input"), {
      key: "Escape",
    });
    expect(dismissTransientTool).toHaveBeenCalledTimes(1);
    expect(dismissTransientTool).toHaveBeenCalledWith("find-replace");

    scope.dispose();
  });

  test("renders grouped clickable match snippets with highlights, protected badge, no-matches state, and >100 pagination (FR-12)", () => {
    const { scope, service, store } = createHarness();
    const noteId = store.getBlocksByFlavour("myoxus:note")[0]!.id;
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Release Notes"), type: "h2" },
      noteId,
    );
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Protected hello item"), textProtection: "fixed" },
      noteId,
    );

    render(
      <MyoxusUIProvider>
        <FrameworkScope scope={scope}>
          <FindReplacePanel readonly={false} isJournal={false} />
        </FrameworkScope>
      </MyoxusUIProvider>,
    );

    const findInput = screen.getByTestId("find-replace-find-input");
    fireEvent.change(findInput, { target: { value: "no-such-term" } });
    expect(screen.getByTestId("find-replace-no-matches")).toBeTruthy();
    expect(screen.queryByTestId("find-replace-match-list")).toBeNull();

    fireEvent.change(findInput, { target: { value: "hello" } });
    expect(screen.queryByTestId("find-replace-no-matches")).toBeNull();
    expect(screen.getByTestId("find-replace-match-list")).toBeTruthy();

    const groups = screen.getAllByTestId("find-replace-match-group");
    expect(groups).toHaveLength(2);
    const groupLabels = screen
      .getAllByTestId("find-replace-match-group-label")
      .map((el) => el.textContent);
    expect(groupLabels).toEqual([
      "com.myoxus.find-replace.matches.group.body",
      "Release Notes",
    ]);

    const items = screen.getAllByTestId("find-replace-match-item");
    expect(items).toHaveLength(3);
    expect(items[0]?.getAttribute("aria-current")).toBe("true");
    expect(screen.getAllByTestId("find-replace-match-protected")).toHaveLength(
      1,
    );

    // Click the third match (inside Release Notes) and verify exact jump selection
    const selectSpy = vi.spyOn(service, "selectIndex");
    fireEvent.click(items[2]!);
    expect(selectSpy).toHaveBeenCalledWith(2, { jump: true });
    expect(service.activeIndex$.value).toBe(2);
    expect(items[2]?.getAttribute("aria-current")).toBe("true");

    // Add 130 occurrences of "bulk" and verify pagination renders 100 then expands on Show more
    for (let i = 0; i < 13; i += 1) {
      store.addBlock(
        "myoxus:paragraph",
        {
          text: new Text(
            Array.from({ length: 10 }, (_, j) => `bulk-${i}-${j}`).join(" "),
          ),
        },
        noteId,
      );
    }
    fireEvent.change(findInput, { target: { value: "bulk" } });
    expect(screen.getAllByTestId("find-replace-match-item")).toHaveLength(100);
    expect(screen.getByTestId("find-replace-match-pagination")).toBeTruthy();

    fireEvent.click(screen.getByTestId("find-replace-show-more"));
    expect(screen.getAllByTestId("find-replace-match-item")).toHaveLength(130);
    expect(screen.queryByTestId("find-replace-match-pagination")).toBeNull();

    scope.dispose();
  });
});
