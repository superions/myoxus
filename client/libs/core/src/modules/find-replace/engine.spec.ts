// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  AttachmentBlockSchemaExtension,
  BookmarkBlockSchemaExtension,
  CalloutBlockSchemaExtension,
  CodeBlockSchemaExtension,
  DatabaseBlockSchemaExtension,
  EdgelessTextBlockSchemaExtension,
  FootnoteDefinitionBlockSchemaExtension,
  FrameBlockSchemaExtension,
  ImageBlockSchemaExtension,
  LatexBlockSchemaExtension,
  ListBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  TableBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text, type Store } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import { extractSearchableRuns, findMatchesInStore } from "./engine";
import { DEFAULT_FIND_OPTIONS } from "./types";

const ALL_TEST_EXTENSIONS = [
  RootBlockSchemaExtension,
  NoteBlockSchemaExtension,
  SurfaceBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  ListBlockSchemaExtension,
  CalloutBlockSchemaExtension,
  TableBlockSchemaExtension,
  CodeBlockSchemaExtension,
  ImageBlockSchemaExtension,
  AttachmentBlockSchemaExtension,
  BookmarkBlockSchemaExtension,
  FootnoteDefinitionBlockSchemaExtension,
  FrameBlockSchemaExtension,
  EdgelessTextBlockSchemaExtension,
  DatabaseBlockSchemaExtension,
  LatexBlockSchemaExtension,
];

function createTestStore(title = "Doc Title"): {
  store: Store;
  rootId: string;
  noteId: string;
  surfaceId: string;
} {
  const workspace = new TestWorkspace({ id: "find-replace-test" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({ extensions: ALL_TEST_EXTENSIONS });
  const rootId = store.addBlock("myoxus:page", { title: new Text(title) });
  const surfaceId = store.addBlock("myoxus:surface", {}, rootId);
  const noteId = store.addBlock(
    "myoxus:note",
    { displayMode: "both", xywh: "[0,0,600,400]" },
    rootId,
  );
  return { store, rootId, noteId, surfaceId };
}

function addSurfaceElement(
  store: Store,
  surfaceId: string,
  id: string,
  props: Record<string, unknown>,
) {
  const surface = store.getBlock(surfaceId)?.model as unknown as {
    props: { elements: { getValue: () => Y.Map<Y.Map<unknown>> } };
  };
  store.transact(() => {
    const map = new Y.Map<unknown>();
    map.set("id", id);
    for (const [k, v] of Object.entries(props)) {
      map.set(k, v);
    }
    surface.props.elements.getValue().set(id, map);
  });
}

describe("find-replace pure engine (FR-03)", () => {
  test("collects Page title, paragraphs, lists, callouts, tables, code, captions, footnotes, and skips excluded blocks", () => {
    const { store, noteId } = createTestStore("Alpha Title");
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha heading"), type: "h2" },
      noteId,
    );
    const pFixed = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha fixed"), textProtection: "fixed" },
      noteId,
    );
    const listId = store.addBlock(
      "myoxus:list",
      { text: new Text("Alpha todo"), type: "todo" },
      noteId,
    );
    const calloutId = store.addBlock(
      "myoxus:callout",
      { text: new Text("Alpha callout") },
      noteId,
    );
    const calloutChild = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha nested") },
      calloutId,
    );
    const tableId = store.addBlock(
      "myoxus:table",
      {
        rows: {
          r2: { rowId: "r2", order: "b" },
          r1: { rowId: "r1", order: "a" },
        },
        columns: {
          c2: { columnId: "c2", order: "b" },
          c1: { columnId: "c1", order: "a" },
        },
        cells: {
          "r1:c1": { text: new Text("Alpha R1C1") },
          "r2:c2": { text: new Text("Alpha R2C2") },
        },
      },
      noteId,
    );
    const codeId = store.addBlock(
      "myoxus:code",
      { text: new Text("const alpha = 1;"), caption: "Alpha code caption" },
      noteId,
    );
    const imgId = store.addBlock(
      "myoxus:image",
      { caption: "Alpha image caption" },
      noteId,
    );
    const fnId = store.addBlock("myoxus:footnote-definition", {}, noteId);
    const fnChild = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Alpha footnote") },
      fnId,
    );
    // Excluded V1 blocks must never match:
    store.addBlock("myoxus:latex", { latex: "Alpha" }, noteId);
    store.addBlock("myoxus:database", { title: new Text("Alpha DB") }, noteId);

    const pageResult = findMatchesInStore(
      store,
      "Alpha",
      DEFAULT_FIND_OPTIONS,
      {
        mode: "page",
      },
    );
    expect(pageResult.regexError).toBeNull();
    expect(pageResult.capped).toBe(false);
    expect(
      pageResult.matches.map((m) => ({
        blockId: m.segment.blockId,
        targetKind: m.segment.targetKind,
        cellKey: m.segment.cellKey,
        isTitle: m.isTitle,
        protected: m.protected,
      })),
    ).toEqual([
      {
        blockId: store.root!.id,
        targetKind: "page-title",
        cellKey: undefined,
        isTitle: true,
        protected: false,
      },
      {
        blockId: p1,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: pFixed,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: true,
      },
      {
        blockId: listId,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: calloutId,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: calloutChild,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: tableId,
        targetKind: "page-table-cell",
        cellKey: { rowId: "r1", columnId: "c1" },
        isTitle: false,
        protected: false,
      },
      {
        blockId: tableId,
        targetKind: "page-table-cell",
        cellKey: { rowId: "r2", columnId: "c2" },
        isTitle: false,
        protected: false,
      },
      {
        blockId: codeId,
        targetKind: "page-code",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: codeId,
        targetKind: "page-caption",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: imgId,
        targetKind: "page-caption",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
      {
        blockId: fnChild,
        targetKind: "page-text",
        cellKey: undefined,
        isTitle: false,
        protected: false,
      },
    ]);

    // Journal omits the non-editable date title from searchable segments.
    const journalResult = findMatchesInStore(
      store,
      "Alpha",
      DEFAULT_FIND_OPTIONS,
      { mode: "page", isJournal: true },
    );
    expect(journalResult.matches.some((m) => m.isTitle)).toBe(false);
    expect(journalResult.matches).toHaveLength(pageResult.matches.length - 1);
  });

  test("isolates inline-object sentinels while preserving exact Y.Text offsets", () => {
    const doc = new Y.Doc();
    const yText = doc.getText("content");
    yText.applyDelta([
      { insert: "foo" },
      {
        insert: " ",
        attributes: { reference: { type: "LinkedPage", pageId: "p-1" } },
      },
      { insert: "bar" },
      { insert: " ", attributes: { mention: { member: "u-1" } } },
      { insert: "foo" },
    ]);

    const runs = extractSearchableRuns(yText);
    expect(runs).toEqual([
      { start: 0, text: "foo" },
      { start: 4, text: "bar" },
      { start: 8, text: "foo" },
    ]);

    const { store, noteId } = createTestStore("Sentinels");
    const blockId = store.addBlock("myoxus:paragraph", {}, noteId);
    const model = store.getBlock(blockId)!.model as { text: { yText: Y.Text } };
    store.transact(() => {
      model.text.yText.applyDelta([
        { insert: "foo" },
        {
          insert: " ",
          attributes: { reference: { type: "LinkedPage", pageId: "p-1" } },
        },
        { insert: "bar" },
      ]);
    });

    // Must not match across the sentinel space between "foo" and "bar".
    const spanned = findMatchesInStore(store, "foo bar", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });
    expect(spanned.matches).toHaveLength(0);

    // Must match "bar" at its true Y.Text offset 4..7.
    const bar = findMatchesInStore(store, "bar", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });
    expect(bar.matches).toHaveLength(1);
    expect(bar.matches[0]?.start).toBe(4);
    expect(bar.matches[0]?.end).toBe(7);
  });

  test("collects Edgeless elements, frames, edgeless-text, and edgeless-only notes in spatial order and counts cross-mode hits", () => {
    const { store, rootId, surfaceId } = createTestStore("Beta Page Title");
    const docOnlyNote = store.addBlock(
      "myoxus:note",
      { displayMode: "doc", xywh: "[0,0,400,200]" },
      rootId,
    );
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Beta doc only") },
      docOnlyNote,
    );

    const frameA = store.addBlock(
      "myoxus:frame",
      { title: new Text("Beta Frame A"), xywh: "[0,0,300,300]" },
      surfaceId,
    );
    const edgelessNote = store.addBlock(
      "myoxus:note",
      { displayMode: "edgeless", xywh: "[400,10,200,200]" },
      rootId,
    );
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Beta edgeless note") },
      edgelessNote,
    );
    const edgelessText = store.addBlock(
      "myoxus:edgeless-text",
      { xywh: "[20,120,100,40]" },
      surfaceId,
    );
    store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Beta edgeless text") },
      edgelessText,
    );

    const textInsideFrame = new Y.Text();
    textInsideFrame.insert(0, "Beta shape inside frame");
    addSurfaceElement(store, surfaceId, "shape-1", {
      type: "shape",
      text: textInsideFrame,
      xywh: "[20,40,120,40]",
    });

    const connectorText = new Y.Text();
    connectorText.insert(0, "Beta connector");
    addSurfaceElement(store, surfaceId, "conn-1", {
      type: "connector",
      text: connectorText,
      xywh: "[400,300,100,20]",
    });

    const groupTitle = new Y.Text();
    groupTitle.insert(0, "Beta group");
    addSurfaceElement(store, surfaceId, "group-1", {
      type: "group",
      title: groupTitle,
      children: new Y.Map(),
      xywh: "[0,400,200,100]",
    });

    const edgelessRes = findMatchesInStore(
      store,
      "Beta",
      DEFAULT_FIND_OPTIONS,
      { mode: "edgeless" },
    );
    // Frame title, then items inside Frame A (y=40 shape, y=120 edgeless-text),
    // then unframed items top-to-bottom (y=10 edgeless-note, y=300 connector, y=400 group).
    expect(edgelessRes.matches.map((m) => m.segment.getText())).toEqual([
      "Beta Frame A",
      "Beta shape inside frame",
      "Beta edgeless text",
      "Beta edgeless note",
      "Beta connector",
      "Beta group",
    ]);
    // Page-only matches: Page title + doc-only note body.
    expect(edgelessRes.otherModeMatchCount).toBe(2);
    expect(edgelessRes.otherModeHasBodyMatch).toBe(true);

    // From Page mode, all 6 Edgeless-only hits are reported in otherModeMatchCount.
    const pageRes = findMatchesInStore(store, "Beta", DEFAULT_FIND_OPTIONS, {
      mode: "page",
    });
    expect(pageRes.matches).toHaveLength(2);
    expect(pageRes.otherModeMatchCount).toBe(6);
    expect(pageRes.otherModeHasBodyMatch).toBe(true);

    // Selection scope on Frame A includes frame title + elements/edgeless-text inside Frame A.
    const scoped = findMatchesInStore(
      store,
      "Beta",
      { ...DEFAULT_FIND_OPTIONS, inSelection: true },
      { mode: "edgeless", selectionScope: { edgelessIds: new Set([frameA]) } },
    );
    expect(scoped.matches.map((m) => m.segment.getText())).toEqual([
      "Beta Frame A",
      "Beta shape inside frame",
      "Beta edgeless text",
    ]);
  });

  test("handles matchCase, Unicode wholeWord, regex syntax errors, zero-length guards, cap, and Page selection scope", () => {
    const { store, noteId } = createTestStore("Options");
    const p1 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Übung Übungen übung test_1 test") },
      noteId,
    );
    const p2 = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("aaaaaaa") },
      noteId,
    );

    const caseWhole = findMatchesInStore(
      store,
      "Übung",
      { ...DEFAULT_FIND_OPTIONS, matchCase: true, wholeWord: true },
      { mode: "page" },
    );
    expect(caseWhole.matches).toHaveLength(1);
    expect(caseWhole.matches[0]?.start).toBe(0);
    expect(caseWhole.matches[0]?.end).toBe(5);

    const invalidRegex = findMatchesInStore(
      store,
      "([unclosed",
      { ...DEFAULT_FIND_OPTIONS, useRegex: true },
      { mode: "page" },
    );
    expect(invalidRegex.regexError).toBeTruthy();
    expect(invalidRegex.matches).toHaveLength(0);

    const zeroLen = findMatchesInStore(
      store,
      "a*",
      { ...DEFAULT_FIND_OPTIONS, useRegex: true },
      { mode: "page" },
    );
    expect(zeroLen.regexError).toBeNull();
    expect(zeroLen.matches.length).toBeGreaterThan(0);

    const capped = findMatchesInStore(store, "a", DEFAULT_FIND_OPTIONS, {
      mode: "page",
      maxMatches: 3,
    });
    expect(capped.capped).toBe(true);
    expect(capped.matches).toHaveLength(3);

    const scopedRange = findMatchesInStore(
      store,
      "a",
      { ...DEFAULT_FIND_OPTIONS, inSelection: true },
      {
        mode: "page",
        selectionScope: { pageTextRange: { blockId: p2, start: 1, end: 4 } },
      },
    );
    expect(scopedRange.matches.map((m) => m.start)).toEqual([1, 2, 3]);

    const scopedBlocks = findMatchesInStore(
      store,
      "test",
      { ...DEFAULT_FIND_OPTIONS, wholeWord: true, inSelection: true },
      {
        mode: "page",
        selectionScope: { pageBlockIds: new Set([p1]) },
      },
    );
    expect(scopedBlocks.matches).toHaveLength(1);
    expect(scopedBlocks.matches[0]?.text).toBe("test");
  });
});
