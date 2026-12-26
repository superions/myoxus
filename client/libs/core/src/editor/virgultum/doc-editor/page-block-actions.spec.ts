// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later
// @vitest-environment happy-dom

import { replaceIdMiddleware } from "@virgultum/core/adapters";
import {
  AttachmentBlockSchemaExtension,
  BookmarkBlockSchemaExtension,
  EmbedYoutubeBlockSchemaExtension,
  MermaidBlockSchemaExtension,
  NoteBlockSchemaExtension,
  ParagraphBlockSchemaExtension,
  RootBlockSchemaExtension,
  type AttachmentBlockModel,
  type BookmarkBlockModel,
  type MermaidBlockModel,
  type ParagraphBlockModel,
} from "@virgultum/core/models";
import { Slice, Text } from "@virgultum/core/store";
import { TestWorkspace } from "@virgultum/core/store/test";
import { describe, expect, test, vi } from "vitest";

import {
  convertCardBlockToInlineLink,
  convertLinkToEmbedCard,
  deletePageBlock,
  duplicatePageBlock,
  embedFlavourForUrl,
  getImagePlaceholderStyle,
  insertFilesAfterPageBlock,
  pasteAfterPageBlock,
} from "./page-block-actions";

function createStore() {
  const workspace = new TestWorkspace({ id: "page-block-actions-spec" });
  workspace.meta.initialize();
  const doc = workspace.createDoc("doc-1");
  doc.load();
  const store = doc.getStore({
    extensions: [
      RootBlockSchemaExtension,
      NoteBlockSchemaExtension,
      ParagraphBlockSchemaExtension,
      AttachmentBlockSchemaExtension,
      BookmarkBlockSchemaExtension,
      EmbedYoutubeBlockSchemaExtension,
      MermaidBlockSchemaExtension,
    ],
  });
  const rootId = store.addBlock("myoxus:page", {});
  const noteId = store.addBlock("myoxus:note", {}, rootId);
  const paraId = store.addBlock(
    "myoxus:paragraph",
    {
      text: new Text([
        {
          insert: "Example",
          attributes: { link: "https://example.com" },
        },
      ]),
    },
    noteId,
  );
  store.resetHistory();
  return {
    store,
    note: store.getModelById(noteId)!,
    para: store.getModelById(paraId) as ParagraphBlockModel,
  };
}

describe("page-block-actions (SPE-02)", () => {
  test("resolves embed flavours from URLs", () => {
    expect(
      embedFlavourForUrl("https://www.youtube.com/watch?v=dQw4w9WgXcQ"),
    ).toBe("myoxus:embed-youtube");
    expect(embedFlavourForUrl("https://example.com/article")).toBe(
      "myoxus:bookmark",
    );
  });

  test("converts inline link to bookmark card and back with single-step undo", () => {
    const { store, note, para } = createStore();
    const cardId = convertLinkToEmbedCard(
      store,
      para,
      0,
      7,
      "https://example.com",
    );
    expect(cardId).toEqual(expect.any(String));
    expect(cardId).not.toBe(para.id);
    const card = store.getModelById(cardId!) as BookmarkBlockModel;
    expect(card.flavour).toBe("myoxus:bookmark");
    expect(card.props.url).toBe("https://example.com");
    expect(note.children).toHaveLength(1);

    const dupId = duplicatePageBlock(card);
    expect(dupId).toEqual(expect.any(String));
    expect(dupId).not.toBe(cardId);
    expect(note.children).toHaveLength(2);
    expect(deletePageBlock(store.getModelById(dupId!)!)).toBe(true);
    expect(note.children).toHaveLength(1);

    const paraId = convertCardBlockToInlineLink(
      card,
      card.props.url,
      "Myoxus Link",
    );
    expect(paraId).toEqual(expect.any(String));
    expect(paraId).not.toBe(cardId);
    const restored = store.getModelById(paraId!) as ParagraphBlockModel;
    expect(restored.text?.toString()).toBe("Myoxus Link");

    store.undo();
    expect(note.children[0]?.flavour).toBe("myoxus:bookmark");
  });

  test("pastes plain URL and text lines after an atomic block directly on Store", async () => {
    const { store, note, para } = createStore();
    const cardId = convertLinkToEmbedCard(
      store,
      para,
      0,
      7,
      "https://example.com",
    )!;
    const card = store.getModelById(cardId)!;
    const dt = {
      files: [],
      getData: (type: string) =>
        type === "text/plain" ? "First line\nSecond line" : "",
    } as unknown as DataTransfer;

    expect(await pasteAfterPageBlock(card, dt)).toBe(true);
    expect(note.children).toHaveLength(3);
    expect(note.children[1]?.text?.toString()).toBe("First line");
    expect(note.children[2]?.text?.toString()).toBe("Second line");
  });

  test("duplicates a Mermaid block without aliasing its Surface childElementIds", () => {
    const { store, note } = createStore();
    const originalId = store.addBlock(
      "myoxus:mermaid",
      {
        childElementIds: { "shape-1": true, "edge-1": true },
        source: new Text("flowchart TD\n  A --> B"),
      },
      note,
    );
    const original = store.getModelById(originalId) as MermaidBlockModel;

    const dupId = duplicatePageBlock(original);
    expect(dupId).toEqual(expect.any(String));
    expect(dupId).not.toBe(originalId);

    const duplicate = store.getModelById(dupId!) as MermaidBlockModel;
    expect(duplicate.props.source.toString()).toBe("flowchart TD\n  A --> B");
    expect(original.childIds).toEqual(["shape-1", "edge-1"]);
    expect(duplicate.childIds).toEqual([]);
  });

  test("slice paste via replaceIdMiddleware clears Mermaid childElementIds and legacy reference", async () => {
    const { store, note } = createStore();
    const originalId = store.addBlock(
      "myoxus:mermaid",
      {
        childElementIds: { "shape-1": true, "edge-1": true },
        source: new Text("flowchart TD\n  A --> B"),
      },
      note,
    );
    const original = store.getModelById(originalId) as MermaidBlockModel;
    const transformer = store.getTransformer([
      replaceIdMiddleware(store.workspace.idGenerator),
    ]);
    const snapshot = transformer.sliceToSnapshot(
      Slice.fromModels(store, [original]),
    );
    expect(snapshot).toBeDefined();
    snapshot!.content[0]!.props.reference = "legacy-frame-1";

    const pasted = await transformer.snapshotToSlice(
      snapshot!,
      store,
      note.id,
      note.children.length,
    );
    expect(pasted?.content).toHaveLength(1);
    const pastedModel = store.getModelById(
      pasted!.content[0]!.id,
    ) as MermaidBlockModel;
    expect(pastedModel.id).not.toBe(originalId);
    expect(pastedModel.props.source.toString()).toBe("flowchart TD\n  A --> B");
    expect(pastedModel.childIds).toEqual([]);
    expect(
      (pastedModel.props as Record<string, unknown>).reference,
    ).toBeUndefined();
    expect(original.childIds).toEqual(["shape-1", "edge-1"]);
  });

  test("appends dropped file attachments into the page note when anchored on page root or note", async () => {
    const { store, note } = createStore();
    const pageRoot = store.root!;
    vi.spyOn(store.blobSync, "set").mockResolvedValue("blob-office-1");
    const docxFile = new File(
      [new Uint8Array([0x50, 0x4b, 0x03, 0x04])],
      "brief.docx",
      {
        type: "application/vnd.openxmlformats-officedocument.wordprocessingml.document",
      },
    );

    expect(await insertFilesAfterPageBlock(pageRoot, [docxFile])).toBe(true);
    expect(await insertFilesAfterPageBlock(note, [docxFile])).toBe(true);

    const attachments = note.children.filter(
      (child): child is AttachmentBlockModel =>
        child.flavour === "myoxus:attachment",
    );
    expect(attachments).toHaveLength(2);
    expect(attachments[0]?.props.name).toBe("brief.docx");
    expect(attachments[0]?.props.sourceId).toBe("blob-office-1");
  });

  test("reserves explicit aspect-ratio frames for stored image dimensions and 16:9 fallback for legacy blocks", () => {
    expect(getImagePlaceholderStyle(640, 480)).toEqual({
      width: "min(100%, 640px)",
      aspectRatio: "640 / 480",
    });
    expect(getImagePlaceholderStyle(undefined, undefined)).toEqual({
      width: "100%",
      minHeight: "12rem",
      aspectRatio: "16 / 9",
    });
    expect(getImagePlaceholderStyle(0, 480)).toEqual({
      width: "100%",
      minHeight: "12rem",
      aspectRatio: "16 / 9",
    });
    expect(getImagePlaceholderStyle(Number.NaN, 200)).toEqual({
      width: "100%",
      minHeight: "12rem",
      aspectRatio: "16 / 9",
    });
  });
});
