// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Framework, LiveData } from "@myoxus/infra";
import {
  AttachmentBlockSchemaExtension,
  BookmarkBlockSchemaExtension,
  CalloutBlockSchemaExtension,
  CodeBlockSchemaExtension,
  ImageBlockSchemaExtension,
  ListBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  TableBlockSchemaExtension,
} from "@virgultum/core/models";
import { type Store, Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import { afterEach, describe, expect, it, vi } from "vitest";
import * as Y from "yjs";

import type { Editor } from "../editor/entities/editor";
import { EditorScope } from "../editor/scopes/editor";
import { EditorService } from "../editor/services/editor";
import { findMatchesInStore } from "./engine";
import { applyPreserveCase, replaceAllMatches, replaceMatch } from "./replace";
import { FindReplaceService } from "./session";
import { DEFAULT_FIND_OPTIONS } from "./types";

const TEST_EXTENSIONS = [
  RootBlockSchemaExtension,
  SurfaceBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  ListBlockSchemaExtension,
  CalloutBlockSchemaExtension,
  TableBlockSchemaExtension,
  CodeBlockSchemaExtension,
  ImageBlockSchemaExtension,
  AttachmentBlockSchemaExtension,
  BookmarkBlockSchemaExtension,
];

function createTestStore(): { store: Store; rootId: string; noteId: string } {
  const workspace = new TestWorkspace({ id: "find-replace-test-ws" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({ extensions: TEST_EXTENSIONS });

  const rootId = store.addBlock("myoxus:page", {
    title: new Text("Plan Document"),
  });
  store.addBlock("myoxus:surface", {}, rootId);
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  store.captureSync();

  return { store, rootId, noteId };
}

function createTestFindReplaceService(
  store: Store,
  opts?: {
    mode?: "page" | "edgeless";
    trashed?: boolean;
    journalDate?: string | null;
  },
) {
  const mode$ = new LiveData<"page" | "edgeless">(opts?.mode ?? "page");
  const trash$ = new LiveData<boolean>(Boolean(opts?.trashed));
  const journalDate$ = new LiveData<string | null>(opts?.journalDate ?? null);
  const editor = {
    mode$,
    doc: {
      virgultumDoc: store,
      trash$,
      journalDate$,
    },
  } as unknown as Editor;

  const framework = new Framework();
  framework
    .scope(EditorScope)
    .service(EditorService, [EditorScope])
    .service(FindReplaceService, [EditorService]);

  const scope = framework.provider().createScope(EditorScope, { editor });
  const service = scope.get(FindReplaceService);
  return { service, scope, mode$, trash$, journalDate$ };
}

describe("find-replace replace engine", () => {
  it("applies Preserve Case cleanly for ASCII and German/Unicode casing", () => {
    expect(applyPreserveCase("ALPHA", "beta")).toBe("BETA");
    expect(applyPreserveCase("alpha", "BETA")).toBe("beta");
    expect(applyPreserveCase("Alpha", "beta")).toBe("Beta");
    expect(applyPreserveCase("Hallo Welt", "guten tag")).toBe("Guten Tag");
    expect(applyPreserveCase("Äpfel", "birnen")).toBe("Birnen");
    expect(applyPreserveCase("ÜBER", "straße")).toBe("STRASSE");
    expect(applyPreserveCase("straße", "WEG")).toBe("weg");
    // Mixed/camelCase keeps replacement verbatim
    expect(applyPreserveCase("camelCase", "MyValue")).toBe("MyValue");
  });

  it("preserves rich-text formatting, links, comments, and never inherits adjacent inline-object sentinels", () => {
    const { store, noteId } = createTestStore();

    const yText = new Y.Text();
    yText.applyDelta([
      {
        insert: " ",
        attributes: {
          reference: { type: "LinkedPage", pageId: "linked-1" },
        },
      },
      {
        insert: "target",
        attributes: {
          bold: true,
          link: "https://example.com",
          "comment-thread-1": true,
        },
      },
      { insert: " plain" },
    ]);

    const pId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text(yText) },
      noteId,
    );

    const found = findMatchesInStore(store, "target", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });
    expect(found.matches).toHaveLength(1);

    const summary = replaceMatch(
      store,
      found.matches[0]!,
      "updated",
      DEFAULT_FIND_OPTIONS,
    );
    expect(summary).toEqual({
      replacedCount: 1,
      skippedProtectedCount: 0,
      skippedReadonlyCount: 0,
    });

    const delta = (
      store.getBlock(pId)!.model as unknown as { text: Text }
    ).text.yText.toDelta() as Array<{
      insert: string;
      attributes?: Record<string, unknown>;
    }>;

    // Sentinel stays intact and separate
    expect(delta[0]).toEqual({
      insert: " ",
      attributes: {
        reference: { type: "LinkedPage", pageId: "linked-1" },
      },
    });
    // Replacement kept bold, link, comment-thread-1 and did NOT inherit `reference`
    expect(delta[1]).toEqual({
      insert: "updated",
      attributes: {
        bold: true,
        link: "https://example.com",
        "comment-thread-1": true,
      },
    });
    expect(delta[2]).toEqual({ insert: " plain" });
  });

  it("supports Regex capture groups ($1, $&, $$) and bypasses Preserve Case under useRegex", () => {
    const { store, noteId } = createTestStore();
    const pId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("ITEM-42 and ITEM-99") },
      noteId,
    );

    const opts = {
      ...DEFAULT_FIND_OPTIONS,
      useRegex: true,
      preserveCase: true,
    };
    const found = findMatchesInStore(store, "ITEM-(\\d+)", opts, {
      mode: "page",
    });
    expect(found.matches).toHaveLength(2);

    const summary = replaceAllMatches(store, found.matches, "$$#$1 ($&)", opts);
    expect(summary.replacedCount).toBe(2);

    const text = (
      store.getBlock(pId)!.model as unknown as { text: Text }
    ).text.toString();
    expect(text).toBe("$#42 (ITEM-42) and $#99 (ITEM-99)");

    // Non-existent capture group `$9` stays literal (matches JS String.prototype.replace)
    const p2 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("price here") },
      noteId,
    );
    const literalDollar = findMatchesInStore(store, "price", opts, {
      mode: "page",
    });
    replaceAllMatches(store, literalDollar.matches, "$9", opts);
    expect(
      (store.getBlock(p2)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("$9 here");
  });

  it("skips textProtection: 'fixed' blocks, updates string-prop captions, and reverts Replace All in one Undo step", () => {
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha and alpha") },
      noteId,
    );
    const pFixed = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha fixed"), textProtection: "fixed" },
      noteId,
    );
    const imgId = store.addBlock(
      "myoxus:image",
      { caption: "ALPHA caption" },
      noteId,
    );
    store.captureSync();

    const opts = { ...DEFAULT_FIND_OPTIONS, preserveCase: true };
    const found = findMatchesInStore(store, "alpha", opts, { mode: "page" });
    expect(found.matches).toHaveLength(4);

    const summary = replaceAllMatches(store, found.matches, "beta", opts);
    expect(summary).toEqual({
      replacedCount: 3,
      skippedProtectedCount: 1,
      skippedReadonlyCount: 0,
    });

    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("Beta and beta");
    expect(
      (
        store.getBlock(pFixed)!.model as unknown as { text: Text }
      ).text.toString(),
    ).toBe("Alpha fixed");
    expect(
      (
        store.getBlock(imgId)!.model as unknown as {
          props: { caption: string };
        }
      ).props.caption,
    ).toBe("BETA caption");

    // Single Undo reverts the entire Replace All batch atomically
    store.undo();
    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("Alpha and alpha");
    expect(
      (
        store.getBlock(imgId)!.model as unknown as {
          props: { caption: string };
        }
      ).props.caption,
    ).toBe("ALPHA caption");
  });

  it("refuses mutations when store is readonly, trashed, or matches are capped", () => {
    const { store, noteId } = createTestStore();
    const pId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("foo bar foo") },
      noteId,
    );
    const found = findMatchesInStore(store, "foo", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });

    const cappedSummary = replaceAllMatches(
      store,
      found.matches,
      "baz",
      DEFAULT_FIND_OPTIONS,
      { capped: true },
    );
    expect(cappedSummary.replacedCount).toBe(0);

    const trashedSummary = replaceAllMatches(
      store,
      found.matches,
      "baz",
      DEFAULT_FIND_OPTIONS,
      { trashed: true },
    );
    expect(trashedSummary).toEqual({
      replacedCount: 0,
      skippedProtectedCount: 0,
      skippedReadonlyCount: 2,
    });

    store.readonly = true;
    const roSummary = replaceAllMatches(
      store,
      found.matches,
      "baz",
      DEFAULT_FIND_OPTIONS,
    );
    expect(roSummary.skippedReadonlyCount).toBe(2);
    expect(
      (store.getBlock(pId)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("foo bar foo");
  });
});

describe("FindReplaceService session", () => {
  afterEach(() => {
    vi.useRealTimers();
  });

  it("keeps Yjs listeners detached when inactive and preserves activeIndex across edits above the match", () => {
    vi.useFakeTimers();
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("one token two token three token") },
      noteId,
    );
    const { service, scope } = createTestFindReplaceService(store);

    const onSpy = vi.spyOn(store.spaceDoc, "on");
    const offSpy = vi.spyOn(store.spaceDoc, "off");

    // Inactive service attaches zero listeners
    expect(onSpy).not.toHaveBeenCalled();

    service.activate({ query: "token" });
    expect(onSpy).toHaveBeenCalledWith(
      "afterTransaction",
      expect.any(Function),
    );
    expect(service.matches$.value).toHaveLength(3);
    expect(service.activeIndex$.value).toBe(0);

    // Move to 3rd occurrence ("three token")
    service.next();
    service.next();
    expect(service.activeIndex$.value).toBe(2);
    const thirdStartBefore = service.activeMatch!.start;

    // Simulate a remote edit inserting another "token" BEFORE the active occurrence
    const yText = (store.getBlock(p1)!.model as unknown as { text: Text }).text
      .yText;
    store.transact(() => {
      yText.insert(0, "token prefix ");
    });

    vi.advanceTimersByTime(150);

    // Total matches grew from 3 → 4, and activeIndex stayed pinned to the original 3rd occurrence (now index 3)
    expect(service.matches$.value).toHaveLength(4);
    expect(service.activeIndex$.value).toBe(3);
    expect(service.activeMatch!.start).toBe(
      thirdStartBefore + "token prefix ".length,
    );

    // Navigation wraps around cleanly
    service.next();
    expect(service.activeIndex$.value).toBe(0);
    service.previous();
    expect(service.activeIndex$.value).toBe(3);

    // Deactivate detaches listener and clears state
    service.deactivate();
    expect(offSpy).toHaveBeenCalledWith(
      "afterTransaction",
      expect.any(Function),
    );
    expect(service.active$.value).toBe(false);
    expect(service.query$.value).toBe("");
    expect(service.matches$.value).toHaveLength(0);
    expect(service.activeIndex$.value).toBe(-1);

    scope.dispose();
  });

  it("advances cleanly on replaceActive and clears matches on replaceAll", () => {
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("cat dog cat") },
      noteId,
    );
    const { service, scope } = createTestFindReplaceService(store);

    service.activate({ query: "cat" });
    service.setReplacement("fox");
    expect(service.matches$.value).toHaveLength(2);
    expect(service.activeIndex$.value).toBe(0);

    const first = service.replaceActive();
    expect(first.replacedCount).toBe(1);
    expect(service.matches$.value).toHaveLength(1);
    expect(service.activeIndex$.value).toBe(0);

    const all = service.replaceAll();
    expect(all.replacedCount).toBe(1);
    expect(service.matches$.value).toHaveLength(0);
    expect(service.activeIndex$.value).toBe(-1);
    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("fox dog fox");

    scope.dispose();
  });

  it("advances past self-containing replacements instead of looping on index 0", () => {
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("foo and foo") },
      noteId,
    );
    const { service, scope } = createTestFindReplaceService(store);

    service.activate({ query: "foo" });
    service.setReplacement("foobar");
    expect(service.matches$.value).toHaveLength(2);
    expect(service.activeIndex$.value).toBe(0);

    // First replace turns "foo and foo" → "foobar and foo" and must advance to the second "foo" (start 11)
    service.replaceActive();
    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("foobar and foo");
    expect(service.activeIndex$.value).toBe(1);
    expect(service.activeMatch!.start).toBe(11);

    // Second replace turns it into "foobar and foobar" and wraps cleanly to index 0
    service.replaceActive();
    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("foobar and foobar");
    expect(service.activeIndex$.value).toBe(0);

    scope.dispose();
  });

  it("refuses to corrupt text when match offsets became stale before replace", () => {
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("alpha beta") },
      noteId,
    );
    const found = findMatchesInStore(store, "beta", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });
    expect(found.matches).toHaveLength(1);

    // Simulate a remote insert shifting offsets before replace runs
    const yText = (store.getBlock(p1)!.model as unknown as { text: Text }).text
      .yText;
    store.transact(() => {
      yText.insert(0, "PREFIX ");
    });

    const summary = replaceMatch(
      store,
      found.matches[0]!,
      "GAMMA",
      DEFAULT_FIND_OPTIONS,
    );
    expect(summary.replacedCount).toBe(0);
    expect(yText.toString()).toBe("PREFIX alpha beta");
  });

  it("preserves cached selection scope across editor blur and updates range length during in-selection replace", () => {
    const { store, noteId } = createTestStore();
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("foo [foo foo] foo") },
      noteId,
    );
    const { service, scope } = createTestFindReplaceService(store);

    let liveScope: {
      pageTextRange: { blockId: string; start: number; end: number };
    } | null = {
      pageTextRange: { blockId: p1, start: 5, end: 12 },
    };
    service.registerSelectionScopeProvider("page", () => liveScope);
    service.refreshSelectionAvailability();
    expect(service.hasSelection$.value).toBe(true);

    // Simulate focus moving to the Find input (live DOM selection cleared)
    liveScope = null;
    service.activate({ query: "foo" });
    expect(service.hasSelection$.value).toBe(true);

    // Enabling inSelection uses the cached scope and restricts matches to [5, 12]
    service.setOption("inSelection", true);
    expect(service.matches$.value).toHaveLength(2);

    // Replacing "foo" with longer "foobar" inside selection grows end bound so the 2nd match stays in scope
    service.setReplacement("foobar");
    service.replaceActive();
    expect(
      (store.getBlock(p1)!.model as unknown as { text: Text }).text.toString(),
    ).toBe("foo [foobar foo] foo");
    expect(service.matches$.value).toHaveLength(2);
    expect(service.activeMatch!.start).toBe(12);

    scope.dispose();
  });

  it("resets replaceExpanded on deactivate, resets activeIndex on new query, jumps on pending open and mode switch", () => {
    const { store, noteId } = createTestStore();
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("one one one two two") },
      noteId,
    );
    const { service, scope, mode$ } = createTestFindReplaceService(store);

    // Pre-open setQuery with jump: true triggers jump on subsequent activate()
    service.setQuery("one", { jump: true });
    expect(service.jumpSequence$.value).toBe(0);
    service.activate({ expandReplace: true });
    expect(service.jumpSequence$.value).toBe(1);
    expect(service.replaceExpanded$.value).toBe(true);

    // Move to index 2, then change query → activeIndex resets to 0
    service.selectIndex(2, { jump: false });
    expect(service.activeIndex$.value).toBe(2);
    service.setQuery("two");
    expect(service.activeIndex$.value).toBe(0);

    // Mode switch recomputes and jumps to match 0 in new mode
    const jumpsBeforeModeSwitch = service.jumpSequence$.value;
    mode$.next("edgeless");
    expect(service.matches$.value).toHaveLength(2);
    expect(service.activeIndex$.value).toBe(0);
    expect(service.jumpSequence$.value).toBe(jumpsBeforeModeSwitch + 1);

    // Deactivate resets replaceExpanded$ so next Ctrl+F starts collapsed
    service.deactivate();
    expect(service.replaceExpanded$.value).toBe(false);

    scope.dispose();
  });

  it("allows single replaceActive while blocking replaceAll when capped, and preserves per-run attributes across multi-match Replace All", () => {
    const { store, noteId } = createTestStore();
    const multiRun = new Text();
    multiRun.yText.insert(0, "foo", { bold: true });
    multiRun.yText.insert(3, " ", {});
    multiRun.yText.insert(4, "foo", { italic: true });
    multiRun.yText.insert(7, " ", {});
    multiRun.yText.insert(8, "foo", { underline: true });
    const pId = store.addBlock("myoxus:paragraph", { text: multiRun }, noteId);
    store.captureSync();

    const { service, scope } = createTestFindReplaceService(store);
    service.activate({ query: "foo" });
    service.setReplacement("bar");
    service.capped$.next(true);

    // Replace All is blocked while capped
    expect(service.replaceAll().replacedCount).toBe(0);
    // Single Replace still replaces the active occurrence safely
    expect(service.replaceActive().replacedCount).toBe(1);
    expect(multiRun.yText.toDelta()).toEqual([
      { insert: "bar", attributes: { bold: true } },
      { insert: " " },
      { insert: "foo", attributes: { italic: true } },
      { insert: " " },
      { insert: "foo", attributes: { underline: true } },
    ]);

    // Uncapped Replace All replaces remaining occurrences preserving distinct span formatting
    service.capped$.next(false);
    expect(service.replaceAll().replacedCount).toBe(2);
    expect(multiRun.yText.toDelta()).toEqual([
      { insert: "bar", attributes: { bold: true } },
      { insert: " " },
      { insert: "bar", attributes: { italic: true } },
      { insert: " " },
      { insert: "bar", attributes: { underline: true } },
    ]);

    // Ensure target block stayed intact
    expect(store.getBlock(pId)?.model.id).toBe(pId);
    scope.dispose();
  });
});
