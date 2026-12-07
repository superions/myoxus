// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import type { FrameworkProvider } from "@myoxus/infra";
import { SurfaceBlockSchemaExtension } from "@virgultum/editor/blocks/surface";
import {
  BpmnBlockSchemaExtension,
  CalloutBlockSchemaExtension,
  CodeBlockSchemaExtension,
  DividerBlockSchemaExtension,
  EmbedSyncedDocBlockSchemaExtension,
  FrameBlockSchemaExtension,
  LatexBlockSchemaExtension,
  ListBlockSchemaExtension,
  MermaidBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  type CalloutBlockModel,
  type CodeBlockModel,
  type EmbedSyncedDocModel,
  type ListBlockModel,
  type ParagraphBlockModel,
} from "@virgultum/core/models";
import { Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { describe, expect, test } from "vitest";

import { fuzzyMatchText } from "../../../utils/fuzzy-match";
import { PageInteraction, type PickerStart } from "./page-interaction";
import { OBSIDIAN_HIGHLIGHT_BACKGROUND } from "./page-markdown-input";
import { readPageContent } from "./plain-page-model";
import { parseWikilinkQuery } from "./wikilink-query";

function createHarness(initialParagraphs: string[]) {
  const workspace = new TestWorkspace({ id: "page-interaction-spec" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      NoteBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
      ListBlockSchemaExtension,
      CodeBlockSchemaExtension,
      CalloutBlockSchemaExtension,
      DividerBlockSchemaExtension,
      LatexBlockSchemaExtension,
      EmbedSyncedDocBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", { title: new Text("Title") });
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  const paraIds = initialParagraphs.map((content) =>
    store.addBlock("myoxus:paragraph", { text: new Text(content) }, noteId),
  );
  store.resetHistory();

  const root = document.createElement("div");
  const body = document.createElement("div");
  body.setAttribute("data-page-body", "");
  body.contentEditable = "true";
  root.append(body);
  document.body.append(root);

  const renderDom = () => {
    body.replaceChildren();
    const content = readPageContent(store)!;
    for (const line of content.lines.slice(1)) {
      const row = document.createElement("div");
      row.className = "plain-page-line";
      const span = document.createElement("span");
      span.dataset.pageText = line.model.id;
      span.dataset.blockId = line.model.id;
      span.textContent = line.text.toString();
      row.append(span);
      body.append(row);
    }
  };
  renderDom();

  const pickerEvents: PickerStart[] = [];
  const owner = new PageInteraction(
    store,
    root,
    () => readPageContent(store)?.lines ?? [],
    () => true,
    renderDom,
    (start) => {
      pickerEvents.push(start);
    },
    {} as FrameworkProvider,
  );

  const setCaret = (blockId: string, start: number, end = start) => {
    const span = root.querySelector<HTMLElement>(
      `[data-page-text="${CSS.escape(blockId)}"]`,
    )!;
    const node = span.firstChild ?? span;
    const sel = document.getSelection()!;
    sel.removeAllRanges();
    const r = document.createRange();
    if (node.nodeType === Node.TEXT_NODE) {
      r.setStart(node, start);
      r.setEnd(node, end);
    } else {
      r.setStart(node, 0);
      r.setEnd(node, 0);
    }
    sel.addRange(r);
    document.dispatchEvent(new Event("selectionchange"));
  };

  const cleanup = () => {
    owner.dispose();
    root.remove();
  };

  return {
    store,
    note: store.getModelById(noteId)!,
    paraIds,
    root,
    body,
    owner,
    setCaret,
    renderDom,
    pickerEvents,
    cleanup,
  };
}

describe("PageInteraction native commands (SPE-06)", () => {
  test("converts Markdown shortcuts on Space directly on Store (#, -, 1., [x], ```)", () => {
    const h = createHarness(["##", "-", "3.", "[x]", "```ts"]);
    try {
      const fireSpace = (blockId: string, offset: number) => {
        h.setCaret(blockId, offset);
        const span = h.root.querySelector<HTMLElement>(
          `[data-page-text="${CSS.escape(blockId)}"]`,
        )!;
        span.dispatchEvent(
          new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType: "insertText",
            data: " ",
          }),
        );
      };

      fireSpace(h.paraIds[0], 2);
      expect(
        (h.store.getModelById(h.paraIds[0]) as ParagraphBlockModel).props.type,
      ).toBe("h2");
      expect(h.store.getModelById(h.paraIds[0])?.text?.toString()).toBe("");

      fireSpace(h.paraIds[1], 1);
      const bullet = h.note.children[1] as ListBlockModel;
      expect(bullet.flavour).toBe("myoxus:list");
      expect(bullet.props.type).toBe("bulleted");

      fireSpace(h.paraIds[2], 2);
      const numbered = h.note.children[2] as ListBlockModel;
      expect(numbered.flavour).toBe("myoxus:list");
      expect(numbered.props.type).toBe("numbered");
      expect(numbered.props.order).toBe(3);

      fireSpace(h.paraIds[3], 3);
      const todo = h.note.children[3] as ListBlockModel;
      expect(todo.flavour).toBe("myoxus:list");
      expect(todo.props.type).toBe("todo");
      expect(todo.props.checked).toBe(true);

      fireSpace(h.paraIds[4], 5);
      const code = h.note.children[4] as CodeBlockModel;
      expect(code.flavour).toBe("myoxus:code");
      expect(code.props.language).toBe("ts");
    } finally {
      h.cleanup();
    }
  });

  test("indents and outdents blocks with Tab / Shift+Tab in single-step transactions", () => {
    const h = createHarness(["Parent", "Child"]);
    try {
      h.setCaret(h.paraIds[1], 0);
      const span = h.root.querySelector<HTMLElement>(
        `[data-page-text="${CSS.escape(h.paraIds[1])}"]`,
      )!;
      span.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Tab",
          bubbles: true,
          cancelable: true,
        }),
      );
      expect(h.store.getParent(h.paraIds[1])?.id).toBe(h.paraIds[0]);

      h.renderDom();
      h.setCaret(h.paraIds[1], 0);
      const nestedSpan = h.root.querySelector<HTMLElement>(
        `[data-page-text="${CSS.escape(h.paraIds[1])}"]`,
      )!;
      nestedSpan.dispatchEvent(
        new KeyboardEvent("keydown", {
          key: "Tab",
          shiftKey: true,
          bubbles: true,
          cancelable: true,
        }),
      );
      expect(h.store.getParent(h.paraIds[1])?.id).toBe(h.note.id);
    } finally {
      h.cleanup();
    }
  });

  test("applies inline link, converts block types, and creates inline linked-doc reference", () => {
    const h = createHarness(["Visit Myoxus docs"]);
    try {
      h.setCaret(h.paraIds[0], 6, 12);
      expect(h.owner.selectedText()).toBe("Myoxus");
      expect(h.owner.applyLink("https://myoxus.example")).toBe(true);
      const linkedDelta = h.store.getModelById(h.paraIds[0])!.text!.toDelta();
      expect(
        linkedDelta.some(
          (op) =>
            op.insert === "Myoxus" &&
            op.attributes?.link === "https://myoxus.example",
        ),
      ).toBe(true);

      expect(h.owner.convertSelectedBlocks("h3")).toBe(true);
      expect(
        (h.store.getModelById(h.paraIds[0]) as ParagraphBlockModel).props.type,
      ).toBe("h3");

      expect(h.owner.convertSelectedBlocks("bulleted")).toBe(true);
      const list = h.note.children[0] as ListBlockModel;
      expect(list.flavour).toBe("myoxus:list");
      expect(list.props.type).toBe("bulleted");

      h.renderDom();
      h.owner.afterRender();
      h.setCaret(list.id, 6, 12);
      expect(h.owner.replaceSelectionWithLinkedDoc("doc-target-42")).toBe(true);
      expect(
        list
          .text!.toDelta()
          .some(
            (op) =>
              op.attributes?.reference &&
              (op.attributes.reference as { pageId?: string }).pageId ===
                "doc-target-42",
          ),
      ).toBe(true);
    } finally {
      h.cleanup();
    }
  });

  test("projects surface-owned Mermaid diagrams into Page without leaking frames or mutating parent", () => {
    const workspace = new TestWorkspace({ id: "surface-diagram-page-spec" });
    workspace.meta.initialize();
    const doc = workspace.createDoc("surface-doc");
    doc.load();
    const store = doc.getStore({
      extensions: [
        RootBlockSchemaExtension,
        SurfaceBlockSchemaExtension,
        FrameBlockSchemaExtension,
        MermaidBlockSchemaExtension,
        BpmnBlockSchemaExtension,
        NoteBlockSchemaExtension,
        ParagraphBlockSchemaExtension,
      ],
    });
    const rootId = store.addBlock("myoxus:page", {
      title: new Text("Flowchart"),
    });
    const surfaceId = store.addBlock("myoxus:surface", {}, rootId);
    const mermaidId = store.addBlock(
      "myoxus:mermaid",
      { source: "flowchart TD\n  A[Start] --> B[End]" },
      surfaceId,
    );
    store.addBlock("myoxus:frame", {}, surfaceId);

    const surfaceOnlyContent = readPageContent(store);
    expect(surfaceOnlyContent).not.toBeNull();
    expect(
      surfaceOnlyContent!.body.map((item) => [item.kind, item.model.id]),
    ).toEqual([["mermaid", mermaidId]]);
    // Native Store ownership remains directly on myoxus:surface for Edgeless.
    expect(store.getParent(mermaidId)?.flavour).toBe("myoxus:surface");

    // Mixed document: Note content + surface-owned Mermaid project deterministically without duplicates.
    const noteId = store.addBlock("myoxus:note", {}, rootId);
    const paraId = store.addBlock(
      "myoxus:paragraph",
      { text: new Text("Notes") },
      noteId,
    );
    const bpmnId = store.addBlock("myoxus:bpmn", {}, noteId);
    const mixedContent = readPageContent(store);
    expect(
      mixedContent!.body.map((item) => [item.kind, item.model.id]),
    ).toEqual([
      ["text", paraId],
      ["bpmn", bpmnId],
      ["mermaid", mermaidId],
    ]);
    expect(store.getParent(mermaidId)?.flavour).toBe("myoxus:surface");
  });

  test("context-menu helpers select all, duplicate, paste and delete collapsed blocks", () => {
    const { store, paraIds, owner, setCaret, cleanup } = createHarness([
      "First block",
      "Second block",
    ]);
    try {
      expect(owner.selectAllBody()).toBe(true);
      expect(owner.selectedText()).toBe("First block\nSecond block");

      // Collapsed block duplication operates on the right-clicked block.
      setCaret(paraIds[0], 0);
      expect(owner.duplicateBlockOrSelection(paraIds[0])).toBe(true);
      const afterDuplicate = readPageContent(store)!
        .lines.slice(1)
        .map((l) => l.text.toString());
      expect(afterDuplicate).toEqual([
        "First block",
        "First block",
        "Second block",
      ]);

      // Plain-text paste inserts into the right-clicked block.
      setCaret(paraIds[1], 12);
      expect(owner.pastePlainText(" updated", paraIds[1])).toBe(true);
      expect(store.getModelById(paraIds[1])?.text?.toString()).toBe(
        "Second block updated",
      );

      // Deleting a collapsed block removes that block cleanly.
      setCaret(paraIds[1], 0);
      expect(owner.deleteBlockOrSelection(paraIds[1])).toBe(true);
      expect(store.getModelById(paraIds[1])).toBeNull();
    } finally {
      cleanup();
    }
  });

  test("supports Obsidian live Markdown typing (- [ ], inline marks, callouts, display math, ![[ embed)", () => {
    const h = createHarness([
      "-",
      "**bold**",
      "==marked==",
      "$E=mc^2$",
      "Price $5 and $10",
      "snake_case_name",
      "> [!warning]- Read carefully",
      "$$",
      "![",
    ]);
    try {
      const dispatchInput = (
        blockId: string,
        offset: number,
        inputType: string,
        data: string | null,
      ) => {
        h.setCaret(blockId, offset);
        const span = h.root.querySelector<HTMLElement>(
          `[data-page-text="${CSS.escape(blockId)}"]`,
        )!;
        span.dispatchEvent(
          new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType,
            data,
          }),
        );
      };

      // 1. `- ` then `[ ] ` converts bulleted list into todo item.
      dispatchInput(h.paraIds[0], 1, "insertText", " ");
      const bullet = h.note.children[0] as ListBlockModel;
      expect(bullet.props.type).toBe("bulleted");
      h.store.transact(() => bullet.text?.yText.insert(0, "[x]"));
      h.renderDom();
      dispatchInput(bullet.id, 3, "insertText", " ");
      const todo = h.note.children[0] as ListBlockModel;
      expect(todo.flavour).toBe("myoxus:list");
      expect(todo.props.type).toBe("todo");
      expect(todo.props.checked).toBe(true);

      // 2. Inline **bold** + Space
      dispatchInput(h.paraIds[1], 8, "insertText", " ");
      expect(h.store.getModelById(h.paraIds[1])?.text?.toDelta()).toEqual([
        { insert: "bold", attributes: { bold: true } },
        { insert: " " },
      ]);

      // 3. Inline ==marked== + Space
      dispatchInput(h.paraIds[2], 10, "insertText", " ");
      expect(h.store.getModelById(h.paraIds[2])?.text?.toDelta()).toEqual([
        {
          insert: "marked",
          attributes: { background: OBSIDIAN_HIGHLIGHT_BACKGROUND },
        },
        { insert: " " },
      ]);

      // 4. Inline $E=mc^2$ + Space
      dispatchInput(h.paraIds[3], 8, "insertText", " ");
      expect(h.store.getModelById(h.paraIds[3])?.text?.toDelta()).toEqual([
        { insert: " ", attributes: { latex: "E=mc^2" } },
        { insert: " " },
      ]);

      // 5. Currency `$5 and $10` and `snake_case_name` must stay literal on Space
      dispatchInput(h.paraIds[4], 16, "insertText", " ");
      expect(h.store.getModelById(h.paraIds[4])?.text?.toString()).toBe(
        "Price $5 and $10 ",
      );
      dispatchInput(h.paraIds[5], 15, "insertText", " ");
      expect(h.store.getModelById(h.paraIds[5])?.text?.toString()).toBe(
        "snake_case_name ",
      );

      // 6. Obsidian callout `> [!warning]- Read carefully` on Enter
      dispatchInput(h.paraIds[6], 28, "insertParagraph", null);
      const callout = h.note.children[6] as CalloutBlockModel;
      expect(callout.flavour).toBe("myoxus:callout");
      expect(callout.props.type).toBe("warning");
      expect(callout.props.foldable).toBe(true);
      expect(callout.props.defaultOpen).toBe(false);
      expect(callout.props.title?.toString()).toBe("Read carefully");
      expect(callout.children).toHaveLength(1);

      // 7. Display math `$$` + Space -> myoxus:latex block
      dispatchInput(h.paraIds[7], 2, "insertText", " ");
      expect(h.note.children[7]?.flavour).toBe("myoxus:latex");

      // 8. `![[` triggers embed picker and inserts synced doc block
      dispatchInput(h.paraIds[8], 2, "insertText", "[");
      expect(h.pickerEvents.at(-1)?.trigger).toBe("![[");
      const embedStart = h.pickerEvents.at(-1)!;
      expect(
        h.owner.consumeEmbedPicker(embedStart, "", "target-doc-9", {
          mode: "page",
          blockIds: ["h-1"],
          blockSelection: "section",
        }),
      ).toBe(true);
      const embed = h.note.children[8] as EmbedSyncedDocModel;
      expect(embed.flavour).toBe("myoxus:embed-synced-doc");
      expect(embed.props.pageId).toBe("target-doc-9");
      expect(embed.props.params?.blockSelection).toBe("section");
    } finally {
      h.cleanup();
    }
  });

  test("parses wikilink qualifiers (#, ^, |) and fuzzy-matches titles", () => {
    expect(parseWikilinkQuery("Architecture#Overview|Arch")).toEqual({
      docQuery: "Architecture",
      targetKind: "section",
      targetQuery: "Overview",
      alias: "Arch",
      hasTargetQualifier: true,
    });
    expect(parseWikilinkQuery("Notes#^block12|Ref")).toEqual({
      docQuery: "Notes",
      targetKind: "subtree",
      targetQuery: "block12",
      alias: "Ref",
      hasTargetQualifier: true,
    });
    expect(parseWikilinkQuery("#Local Heading")).toEqual({
      docQuery: "",
      targetKind: "section",
      targetQuery: "Local Heading",
      alias: undefined,
      hasTargetQualifier: true,
    });

    const fuzzy = fuzzyMatchText("Myoxus UX Architecture", "mxsux");
    expect(fuzzy.matched).toBe(true);
    expect(fuzzy.score).toBeGreaterThan(0);
    expect(fuzzyMatchText("Myoxus UX", "zzz").matched).toBe(false);
  });

  test("triggers inline #tag picker without breaking Markdown headings or wikilink qualifiers", () => {
    const h = createHarness(["#", "##", "Hello ", "#", "[[Note "]);
    try {
      const dispatchInput = (
        blockId: string,
        offset: number,
        inputType: string,
        data: string | null,
      ) => {
        h.setCaret(blockId, offset);
        const span = h.root.querySelector<HTMLElement>(
          `[data-page-text="${CSS.escape(blockId)}"]`,
        )!;
        span.dispatchEvent(
          new InputEvent("beforeinput", {
            bubbles: true,
            cancelable: true,
            inputType,
            data,
          }),
        );
      };
      // `# ` at col 0 converts to H1 and does NOT fire the #tag picker
      dispatchInput(h.paraIds[0], 1, "insertText", " ");
      expect(
        (h.note.children[0] as unknown as { props: { type: string } }).props
          .type,
      ).toBe("h1");
      expect(h.pickerEvents).toHaveLength(0);

      // `## ` at col 0 converts to H2 and does NOT fire the #tag picker
      dispatchInput(h.paraIds[1], 2, "insertText", " ");
      expect(
        (h.note.children[1] as unknown as { props: { type: string } }).props
          .type,
      ).toBe("h2");
      expect(h.pickerEvents).toHaveLength(0);

      // Mid-line `#` after whitespace fires `#` picker immediately
      dispatchInput(h.paraIds[2], 6, "insertText", "#");
      expect(h.pickerEvents.at(-1)?.trigger).toBe("#");
      const midStart = h.pickerEvents.at(-1)!;
      expect(h.owner.pickerRange(midStart)?.query).toBe("");
      expect(h.owner.consumeTagPicker(midStart, "")).toBe(true);
      expect(h.note.children[2]?.text?.toString()).toBe("Hello ");

      // Line-start `#` followed by tag char fires `#` picker anchored at offset 0
      dispatchInput(h.paraIds[3], 1, "insertText", "p");
      expect(h.pickerEvents.at(-1)?.trigger).toBe("#");
      const startTag = h.pickerEvents.at(-1)!;
      expect(h.owner.pickerRange(startTag)?.query).toBe("p");
      expect(h.owner.consumeTagPicker(startTag, "p")).toBe(true);
      expect(h.note.children[3]?.text?.toString()).toBe("");

      // Unclosed wikilink `[[Note #` must NOT hijack into `#` tag picker
      const countBefore = h.pickerEvents.length;
      dispatchInput(h.paraIds[4], 7, "insertText", "#");
      expect(h.pickerEvents).toHaveLength(countBefore);
    } finally {
      h.cleanup();
    }
  });
});
