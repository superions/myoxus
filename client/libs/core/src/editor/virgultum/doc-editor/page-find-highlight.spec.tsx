// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import {
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import { afterEach, beforeEach, describe, expect, it, vi } from "vitest";

import type { FindMatch } from "../../../modules/find-replace";
import {
  clearPageFindHighlights,
  createPageMatchRange,
  locatePageMatchContainer,
  measureOffsetInElement,
  PageFindHighlightRegistry,
  paintPageFindHighlights,
  readPageSelectionScope,
  unfoldAncestorsForBlock,
} from "./page-find-highlight";
import { readPageContent } from "./plain-page-model";

class FakeHighlight {
  readonly ranges: Range[];
  constructor(...ranges: Range[]) {
    this.ranges = ranges;
  }
}

describe("page-find-highlight", () => {
  const highlightStore = new Map<string, FakeHighlight>();
  let originalHighlight: unknown;
  let originalCssDescriptor: PropertyDescriptor | undefined;

  beforeEach(() => {
    highlightStore.clear();
    originalHighlight = (globalThis as Record<string, unknown>).Highlight;
    originalCssDescriptor = Object.getOwnPropertyDescriptor(globalThis, "CSS");
    const escapeFn = CSS.escape.bind(CSS);

    (globalThis as Record<string, unknown>).Highlight = FakeHighlight;
    Object.defineProperty(globalThis, "CSS", {
      configurable: true,
      value: {
        escape: escapeFn,
        highlights: {
          set: (name: string, hl: FakeHighlight) =>
            highlightStore.set(name, hl),
          delete: (name: string) => highlightStore.delete(name),
        },
      },
    });
  });

  afterEach(() => {
    (globalThis as Record<string, unknown>).Highlight = originalHighlight;
    if (originalCssDescriptor) {
      Object.defineProperty(globalThis, "CSS", originalCssDescriptor);
    }
    document.body.innerHTML = "";
  });

  it("maps ranges accurately across paragraph (with inline object), table cell, and tokenized code paint without mutating DOM", () => {
    const root = document.createElement("div");
    root.innerHTML = `
      <div data-page-body="" contenteditable="true">
        <span data-page-text="p1">foo<span data-page-inline-length="1">Ref Title</span>bar target</span>
      </div>
      <div data-block-id="t1">
        <div data-cell-editor="" data-row="r1" data-column="c1">cell target text</div>
      </div>
      <div data-page-code="code1" data-block-id="code1">
        <pre data-code-paint=""><span><span>const </span><span>target</span><span> = 1;</span></span></pre>
      </div>
    `;
    document.body.append(root);
    const bodyHtmlBefore = root.querySelector("[data-page-body]")!.innerHTML;

    const pMatch: FindMatch = {
      id: "text:p1@8:14",
      segment: {
        id: "text:p1",
        storage: "ytext",
        targetKind: "page-text",
        blockId: "p1",
        getText: () => "foo bar target",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 8,
      end: 14,
      text: "target",
      protected: false,
      isTitle: false,
    };

    const cellMatch: FindMatch = {
      id: "cell:t1:r1:c1@5:11",
      segment: {
        id: "cell:t1:r1:c1",
        storage: "ytext",
        targetKind: "page-table-cell",
        blockId: "t1",
        cellKey: { rowId: "r1", columnId: "c1" },
        getText: () => "cell target text",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 5,
      end: 11,
      text: "target",
      protected: false,
      isTitle: false,
    };

    const codeMatch: FindMatch = {
      id: "code:code1@6:12",
      segment: {
        id: "code:code1",
        storage: "ytext",
        targetKind: "page-code",
        blockId: "code1",
        getText: () => "const target = 1;",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 6,
      end: 12,
      text: "target",
      protected: false,
      isTitle: false,
    };

    const r1 = createPageMatchRange(root, pMatch);
    const r2 = createPageMatchRange(root, cellMatch);
    const r3 = createPageMatchRange(root, codeMatch);

    expect(r1?.toString()).toBe("target");
    expect(r2?.toString()).toBe("target");
    expect(r3?.toString()).toBe("target");

    // Highlight painting must not mutate contenteditable DOM
    const registry = new PageFindHighlightRegistry();
    const marked = new Set<HTMLElement>();
    const pane = Symbol("pane");
    paintPageFindHighlights(
      root,
      pane,
      [pMatch, cellMatch, codeMatch],
      1,
      marked,
      registry,
    );

    expect(root.querySelector("[data-page-body]")!.innerHTML).toBe(
      bodyHtmlBefore,
    );
    expect(highlightStore.get("myoxus-find-match")?.ranges).toHaveLength(2);
    expect(highlightStore.get("myoxus-find-active")?.ranges).toHaveLength(1);
    expect(
      highlightStore.get("myoxus-find-active")?.ranges[0]?.toString(),
    ).toBe("target");

    clearPageFindHighlights(pane, marked, registry);
    expect(highlightStore.has("myoxus-find-match")).toBe(false);
    expect(highlightStore.has("myoxus-find-active")).toBe(false);
  });

  it("marks caption textarea attributes and isolates two split-view panes cleanly", () => {
    const rootA = document.createElement("div");
    rootA.innerHTML = `
      <span data-page-text="pA">alpha</span>
      <div data-block-id="imgA"><textarea>alpha caption</textarea></div>
    `;
    const rootB = document.createElement("div");
    rootB.innerHTML = `<span data-page-text="pB">alpha</span>`;
    document.body.append(rootA, rootB);

    const registry = new PageFindHighlightRegistry();
    const paneA = Symbol("paneA");
    const paneB = Symbol("paneB");
    const markedA = new Set<HTMLElement>();
    const markedB = new Set<HTMLElement>();

    const captionMatch: FindMatch = {
      id: "caption:imgA@0:5",
      segment: {
        id: "caption:imgA",
        storage: "string-prop",
        targetKind: "page-caption",
        blockId: "imgA",
        propName: "caption",
        getText: () => "alpha caption",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 5,
      text: "alpha",
      protected: false,
      isTitle: false,
    };

    const pAMatch: FindMatch = {
      id: "text:pA@0:5",
      segment: {
        id: "text:pA",
        storage: "ytext",
        targetKind: "page-text",
        blockId: "pA",
        getText: () => "alpha",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 0,
      end: 5,
      text: "alpha",
      protected: false,
      isTitle: false,
    };

    const pBMatch: FindMatch = {
      ...pAMatch,
      id: "text:pB@0:5",
      segment: { ...pAMatch.segment, id: "text:pB", blockId: "pB" },
    };

    paintPageFindHighlights(
      rootA,
      paneA,
      [pAMatch, captionMatch],
      1,
      markedA,
      registry,
    );
    paintPageFindHighlights(rootB, paneB, [pBMatch], 0, markedB, registry);

    const textarea = rootA.querySelector("textarea")!;
    expect(textarea.getAttribute("data-find-caption-match")).toBe("true");
    expect(textarea.getAttribute("data-find-active-block")).toBe("true");

    // Both panes coexist in CSS.highlights
    expect(highlightStore.get("myoxus-find-match")?.ranges).toHaveLength(1);
    expect(highlightStore.get("myoxus-find-active")?.ranges).toHaveLength(1);

    // Clearing pane A removes its attributes and ranges while keeping pane B's active range intact
    clearPageFindHighlights(paneA, markedA, registry);
    expect(textarea.hasAttribute("data-find-caption-match")).toBe(false);
    expect(textarea.hasAttribute("data-find-active-block")).toBe(false);
    expect(highlightStore.has("myoxus-find-match")).toBe(false);
    expect(highlightStore.get("myoxus-find-active")?.ranges).toHaveLength(1);

    clearPageFindHighlights(paneB, markedB, registry);
    expect(highlightStore.has("myoxus-find-active")).toBe(false);
  });

  it("auto-unfolds collapsed headings in both writable and read-only modes", () => {
    const workspace = new TestWorkspace({ id: "fold-test-ws" });
    workspace.meta.initialize();
    const doc = workspace.createDoc("doc-fold");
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
      title: new Text("Fold Doc"),
    });
    const noteId = store.addBlock("myoxus:note", {}, rootId);
    const h1Id = store.addBlock(
      "myoxus:paragraph",
      { type: "h1", text: new Text("Section"), collapsed: true },
      noteId,
    );
    const hiddenParaId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Hidden needle") },
      noteId,
    );

    const content = readPageContent(store)!;
    const onLocalUnfold = vi.fn();

    // Read-only mode: does NOT mutate store, delegates to onLocalUnfold
    const txSpy = vi.spyOn(store, "updateBlock");
    const unfoldedReadonly = unfoldAncestorsForBlock(
      store,
      content.lines,
      hiddenParaId,
      {
        readonly: true,
        root: null,
        onLocalUnfold,
      },
    );
    expect(unfoldedReadonly).toBe(true);
    expect(onLocalUnfold).toHaveBeenCalledWith(h1Id);
    expect(txSpy).not.toHaveBeenCalled();

    // Writable mode: unfolds heading via store.updateBlock
    const unfoldedWritable = unfoldAncestorsForBlock(
      store,
      content.lines,
      hiddenParaId,
      {
        readonly: false,
        root: null,
        onLocalUnfold,
      },
    );
    expect(unfoldedWritable).toBe(true);
    expect(
      (
        store.getBlock(h1Id)!.model as unknown as {
          props: { collapsed?: boolean };
        }
      ).props.collapsed,
    ).toBe(false);
  });

  it("falls back to block highlight for hidden preview-mode code blocks and measures inline-object cell offsets accurately", () => {
    const root = document.createElement("div");
    root.innerHTML = `
      <div data-page-code="c1" data-block-id="c1">
        <div data-code-source="" hidden><pre data-code-paint="">const target = 1;</pre></div>
        <div data-code-preview="">Rendered preview</div>
      </div>
      <div data-block-id="t1">
        <div data-cell-editor="" data-row="r1" data-column="c1">Hi <span data-page-inline-length="1">@Alice</span> target</div>
      </div>
    `;
    document.body.append(root);

    const codeMatch: FindMatch = {
      id: "code:c1@6:12",
      segment: {
        id: "code:c1",
        storage: "ytext",
        targetKind: "page-code",
        blockId: "c1",
        getText: () => "const target = 1;",
        modeScope: "both",
        isTitle: false,
        protected: false,
      },
      start: 6,
      end: 12,
      text: "target",
      protected: false,
      isTitle: false,
    };

    const codeWrapper = root.querySelector<HTMLElement>(
      '[data-page-code="c1"]',
    )!;
    expect(locatePageMatchContainer(root, codeMatch)).toBe(codeWrapper);

    const registry = new PageFindHighlightRegistry();
    const marked = new Set<HTMLElement>();
    const pane = Symbol("preview-code-pane");
    const painted = paintPageFindHighlights(
      root,
      pane,
      [codeMatch],
      0,
      marked,
      registry,
    );
    expect(painted.activeElement).toBe(codeWrapper);
    expect(codeWrapper.getAttribute("data-find-active-block")).toBe("true");
    clearPageFindHighlights(pane, marked, registry);

    // Measure table-cell selection offset across a 1-char sentinel chip ("@Alice" renders 6 chars, model length 1)
    const cellEl = root.querySelector<HTMLElement>("[data-cell-editor]")!;
    const trailingText = cellEl.lastChild!;
    // "Hi " (3) + sentinel (1) + " " (1) = offset 5 for start of "target"
    expect(measureOffsetInElement(cellEl, trailingText, 1)).toBe(5);
    expect(measureOffsetInElement(cellEl, trailingText, 7)).toBe(11);

    // Single-block text selection must keep exact character offsets instead of coarsening to editor.selectedPageBlocks()
    const paraRoot = document.createElement("div");
    paraRoot.innerHTML = `<div data-page-body=""><div class="plain-page-line"><span data-page-text="p1">foo alpha foo beta</span></div></div>`;
    document.body.append(paraRoot);
    const paraTextNode = paraRoot.querySelector(
      '[data-page-text="p1"]',
    )!.firstChild!;
    const domRange = document.createRange();
    domRange.setStart(paraTextNode, 0);
    domRange.setEnd(paraTextNode, 9);
    const sel = document.getSelection()!;
    sel.removeAllRanges();
    sel.addRange(domRange);

    const fakeEditor = {
      selectedPageBlocks: () => ["p1"],
    } as Parameters<typeof readPageSelectionScope>[2];
    expect(readPageSelectionScope(paraRoot, [], fakeEditor)).toEqual({
      pageTextRange: { blockId: "p1", start: 0, end: 9 },
    });
  });
});
