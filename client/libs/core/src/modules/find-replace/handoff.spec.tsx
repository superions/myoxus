// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
/**
 * @vitest-environment happy-dom
 */

import { FindReplaceSidecard } from "@myoxus/core/desktop/pages/workspace/detail-page/sidecards/find-replace/sidecard";
import {
  EditorScope,
  EditorService,
  type Editor,
} from "@myoxus/core/modules/editor";
import { parseDocSearchParams } from "@myoxus/core/modules/navigation/utils";
import { ViewService } from "@myoxus/core/modules/workbench";
import { Framework, FrameworkScope, LiveData } from "@myoxus/infra";
import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import { cleanup, render } from "@testing-library/react";
import { afterEach, describe, expect, test, vi } from "vitest";

import {
  normalizeSearchHandoffQuery,
  stripFindParamFromSearch,
} from "./handoff";
import { FindReplaceService } from "./session";

vi.mock("@myoxus/i18n", () => ({
  useI18n: () =>
    new Proxy(
      { language: "en" },
      {
        get(target, prop) {
          if (prop === "language") return target.language;
          return () => String(prop);
        },
      },
    ),
}));

vi.mock("@myoxus/core/modules/workbench", async (importOriginal) => {
  const actual =
    await importOriginal<typeof import("@myoxus/core/modules/workbench")>();
  return {
    ...actual,
    ViewContextSurface: () => null,
  };
});

function createArrivalHarness(initialSearch: string) {
  const workspace = new TestWorkspace({ id: "handoff-ws" });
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
  const rootId = store.addBlock("myoxus:page", {
    title: new Text("TitleOnlyTerm Roadmap"),
  });
  store.addBlock("myoxus:surface", {}, rootId);
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  const p1 = store.addBlock(
    "myoxus:paragraph",
    { text: new Text("First paragraph") },
    noteId,
  );
  const p2 = store.addBlock(
    "myoxus:paragraph",
    { text: new Text("Body hit contains needle here") },
    noteId,
  );

  const editor = {
    mode$: new LiveData<"page" | "edgeless">("page"),
    selector$: new LiveData<{ blockIds?: string[] } | undefined>(undefined),
    doc: {
      virgultumDoc: store,
      trash$: new LiveData<boolean>(false),
      journalDate$: new LiveData<string | null>(null),
    },
  } as unknown as Editor;

  const initialLocation = {
    pathname: "/doc-1",
    search: initialSearch,
    hash: "#sec",
  };
  const location$ = new LiveData(initialLocation);
  const showTransientTool = vi.fn();
  const replace = vi.fn(
    (next: { pathname: string; search: string; hash: string }) => {
      history.location = next;
      location$.next(next);
    },
  );
  const history = { location: initialLocation };
  const view = {
    location$,
    history,
    showTransientTool,
    replace,
  };

  const framework = new Framework();
  framework.service(ViewService, () => ({ view }) as unknown as ViewService);
  framework
    .scope(EditorScope)
    .service(EditorService, [EditorScope])
    .service(FindReplaceService, [EditorService]);

  const scope = framework.provider().createScope(EditorScope, { editor });
  const service = scope.get(FindReplaceService);

  return {
    scope,
    service,
    showTransientTool,
    replace,
    history,
    location$,
    p1,
    p2,
  };
}

describe("find-replace search handoff", () => {
  afterEach(() => {
    cleanup();
    vi.restoreAllMocks();
  });

  test("normalizes search-operator queries and strips only the `find` query parameter", () => {
    expect(normalizeSearchHandoffQuery('  "quarterly plan" -draft OR  ')).toBe(
      "quarterly plan",
    );
    expect(normalizeSearchHandoffQuery('alpha AND beta -"ignore me"')).toBe(
      "alpha beta",
    );
    expect(normalizeSearchHandoffQuery("   ")).toBe("");

    const cleaned = stripFindParamFromSearch(
      "?mode=page&blockIds=blk-1&find=needle",
    );
    expect(cleaned).toBe("?mode=page&blockIds=blk-1");
    expect(stripFindParamFromSearch("?find=needle")).toBe("");

    // `find` never leaks into ReferenceParams / EditorSelector parsing
    const parsed = parseDocSearchParams(
      "?mode=page&blockIds=blk-1&find=needle",
    );
    expect(parsed).toEqual({ mode: "page", blockIds: ["blk-1"] });
    expect("find" in parsed).toBe(false);
  });

  test("auto-opens transiently on body-content hit, jumps to target block, and cleans `?find=`", () => {
    const rafQueue: FrameRequestCallback[] = [];
    vi.spyOn(window, "requestAnimationFrame").mockImplementation((cb) => {
      rafQueue.push(cb);
      return rafQueue.length;
    });

    const {
      scope,
      service,
      showTransientTool,
      replace,
      history,
      location$,
      p2,
    } = createArrivalHarness("");
    const targetSearch = `?mode=page&blockIds=${p2}&find=needle`;
    const nextLoc = { pathname: "/doc-1", search: targetSearch, hash: "#sec" };
    history.location = nextLoc;
    location$.next(nextLoc);

    render(
      <FrameworkScope scope={scope}>
        <FindReplaceSidecard readonly={false} isJournal={false} />
      </FrameworkScope>,
    );

    // Strip only `find`, preserving mode, blockIds, and hash
    expect(replace).toHaveBeenCalledWith({
      pathname: "/doc-1",
      search: `?mode=page&blockIds=${p2}`,
      hash: "#sec",
    });

    // Opened transiently with Replace collapsed and query prefilled
    expect(showTransientTool).toHaveBeenCalledWith("find-replace");
    expect(service.query$.value).toBe("needle");
    expect(service.replaceExpanded$.value).toBe(false);

    // Flush the two layout-settlement frames to verify target block jump
    while (rafQueue.length > 0) {
      rafQueue.shift()?.(0);
    }
    expect(service.activeMatch?.segment.blockId).toBe(p2);
    expect(service.jumpSequence$.value).toBeGreaterThan(0);

    scope.dispose();
  });

  test("does NOT auto-open on title-only hit and still strips `?find=`", () => {
    const { scope, service, showTransientTool, replace } = createArrivalHarness(
      "?mode=page&find=TitleOnlyTerm",
    );

    render(
      <FrameworkScope scope={scope}>
        <FindReplaceSidecard readonly={false} isJournal={false} />
      </FrameworkScope>,
    );

    expect(replace).toHaveBeenCalledWith({
      pathname: "/doc-1",
      search: "?mode=page",
      hash: "#sec",
    });
    expect(showTransientTool).not.toHaveBeenCalled();
    expect(service.active$.value).toBe(false);

    scope.dispose();
  });

  test("resets stale Regex/MatchCase/Selection options when consuming an in-app search handoff", () => {
    const { scope, service, showTransientTool } = createArrivalHarness(
      "?mode=page&find=needle",
    );
    service.setOption("useRegex", true);
    service.setOption("matchCase", true);
    service.setOption("wholeWord", true);

    render(
      <FrameworkScope scope={scope}>
        <FindReplaceSidecard readonly={false} isJournal={false} />
      </FrameworkScope>,
    );

    expect(showTransientTool).toHaveBeenCalledWith("find-replace");
    expect(service.options$.value.useRegex).toBe(false);
    expect(service.options$.value.matchCase).toBe(false);
    expect(service.options$.value.wholeWord).toBe(false);
    expect(service.matches$.value).toHaveLength(1);

    scope.dispose();
  });
});
