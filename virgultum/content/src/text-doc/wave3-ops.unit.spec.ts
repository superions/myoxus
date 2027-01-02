// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import {
  applyRefreshedFields,
  buildFieldInstruction,
  deleteWordBookmark,
  findWordBookmark,
  getWordEquation,
  insertWordBookmark,
  insertWordEquation,
  insertWordField,
  insertWordRangeField,
  insertWordSymbol,
  listWordBookmarks,
  listWordFields,
  normalizeBookmarkName,
  sanitizeFieldInstruction,
  setFieldLocked,
  toggleFieldCodeView,
  updateWordEquation,
  WORD_KATEX_RENDER_OPTIONS,
} from "./fields-ops";
import {
  deleteWordImage,
  getWordImage,
  insertWordCaption,
  insertWordImage,
  listPreservedGraphics,
  listWordImages,
  normalizeImageCrop,
  sanitizeWordMediaKey,
  setWordDrawingLink,
  updateWordImage,
} from "./image-ops";
import {
  deleteWordNote,
  findNoteAnchorByStoryId,
  formatNoteOrdinal,
  getHeaderFooterConfig,
  insertPageNumberPreset,
  insertWordNote,
  listWordNotes,
  setHeaderFooterLinkToPrevious,
  updateNoteNumberingProps,
} from "./notes-ops";
import {
  CHECKBOX_CHECKED_CHAR,
  createDefaultCheckBoxKind,
  deleteContentControl,
  deleteWordShape,
  getContentControl,
  getTextBoxPlainText,
  getWordShape,
  insertContentControl,
  insertWordShape,
  listContentControls,
  listWordShapes,
  setContentControlValue,
  toggleCheckBoxControl,
  updateContentControlProps,
  updateTextBoxBody,
  updateWordShape,
} from "./objects-ops";
import {
  insertSectionBreak,
  linkSectionHeaderFooterStory,
} from "./section-ops";
import {
  BODY_STORY_ID,
  ensureTextDocRoot,
  extractParagraphText,
  getStoryMap,
  getTextDocMeta,
  getTextDocObjects,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
} from "./story-ops";
import { insertTable, readTableSnapshot } from "./table-ops";

const GOLDEN_DIR = resolve(process.cwd(), "build/fixtures/contracts/text-doc");

function loadRichFeaturesDoc(): Y.Doc {
  const bytes = readFileSync(resolve(GOLDEN_DIR, "rich-features.yjs"));
  const ydoc = new Y.Doc();
  Y.applyUpdate(ydoc, new Uint8Array(bytes));
  return ydoc;
}

function createFreshDoc(): { ydoc: Y.Doc; bodyBlockId: string } {
  const ydoc = new Y.Doc();
  ensureTextDocRoot(ydoc);
  const blocks = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
  return { ydoc, bodyBlockId: blocks[0].blockId };
}

function syncPeers(a: Y.Doc, b: Y.Doc): void {
  const updA = Y.encodeStateAsUpdate(a, Y.encodeStateVector(b));
  const updB = Y.encodeStateAsUpdate(b, Y.encodeStateVector(a));
  Y.applyUpdate(b, updA);
  Y.applyUpdate(a, updB);
}

describe("text-doc Wave 3 CRDT ops — golden Rust fixture interoperability", () => {
  test("reads images, preserved graphics, headers/footers, notes, fields, bookmarks, equations, textboxes, and controls from rich-features.yjs", () => {
    const ydoc = loadRichFeaturesDoc();

    const images = listWordImages(ydoc);
    expect(images.length).toBeGreaterThan(0);
    expect(images.some((img) => img.image.oleRef !== null)).toBe(true);

    const graphics = listPreservedGraphics(ydoc);
    expect(graphics.length).toBeGreaterThan(0);
    expect(graphics[0].graphic.opaqueRef).toMatch(/^sha256:/);

    const hf0 = getHeaderFooterConfig(ydoc, 0);
    expect(hf0).not.toBeNull();
    expect(hf0?.evenOddHeaders).toBe(true);
    expect(hf0?.headers.default.ownStoryId).toBe("header:1");
    expect(hf0?.footers.default.ownStoryId).toBe("footer:2");

    const notes = listWordNotes(ydoc);
    expect(notes.some((n) => n.noteKind === "footnote")).toBe(true);
    expect(notes.some((n) => n.noteKind === "endnote")).toBe(true);
    const fn = notes.find((n) => n.noteKind === "footnote")!;
    expect(findNoteAnchorByStoryId(ydoc, fn.storyId)?.objId).toBe(fn.objId);

    const bookmarks = listWordBookmarks(ydoc);
    expect(bookmarks.length).toBeGreaterThan(0);
    expect(findWordBookmark(ydoc, bookmarks[0].name)?.pairId).toBe(
      bookmarks[0].pairId,
    );

    const fields = listWordFields(ydoc);
    expect(fields.simple.length + fields.range.length).toBeGreaterThan(0);

    const shapes = listWordShapes(ydoc);
    const textboxShape = shapes.find((s) => s.shape.storyId === "textbox:5");
    expect(textboxShape).toBeDefined();
    expect(textboxShape?.shape.textBody?.nextStoryId).toBe("textbox:6");
    expect(textboxShape?.shape.textBody?.autoFit).toBe(true);

    const controls = listContentControls(ydoc);
    expect(controls.length).toBeGreaterThan(0);
  });
});

describe("image-ops", () => {
  test("sanitizes media keys and drawing links, handles aspect-locked resize, crop, SVG pointers, captions, and cleanup", () => {
    expect(() => sanitizeWordMediaKey("<svg><script/></svg>")).toThrow();
    expect(() => sanitizeWordMediaKey("javascript:alert(1)")).toThrow();
    expect(() => sanitizeWordMediaKey("../escape.png")).toThrow();
    expect(() => sanitizeWordMediaKey("\\\\server\\share\\a.png")).toThrow();
    expect(() => sanitizeWordMediaKey("\\/server/share/a.png")).toThrow();
    expect(() => sanitizeWordMediaKey("/ /server/share/a.png")).toThrow();
    expect(() => sanitizeWordMediaKey("blob\u0085key")).toThrow();
    expect(() => sanitizeWordMediaKey("blob\uFFFEkey")).toThrow();
    expect(sanitizeWordMediaKey("blob-1234-abcd")).toBe("blob-1234-abcd");

    const { ydoc, bodyBlockId } = createFreshDoc();
    insertTextInParagraph(ydoc, BODY_STORY_ID, bodyBlockId, 0, "Figure:");

    expect(() =>
      insertWordImage(ydoc, BODY_STORY_ID, bodyBlockId, 7, {
        blobKey: "blob-raster-1",
        widthPt: 200,
        heightPt: 100,
        link: "javascript:alert(1)",
      }),
    ).toThrow();

    const { objId } = insertWordImage(ydoc, BODY_STORY_ID, bodyBlockId, 7, {
      blobKey: "blob-raster-1",
      svgBlobKey: "blob-svg-1",
      widthPt: 200,
      heightPt: 100,
      alt: "Architecture diagram",
      title: "Diagram 1",
      float: { wrap: "square", hRel: "margin", x: 12, y: 8 },
      link: "https://example.org/spec",
    });

    const loaded = getWordImage(ydoc, objId)!;
    expect(loaded.blobKey).toBe("blob-raster-1");
    expect(loaded.svgBlobKey).toBe("blob-svg-1");
    expect(loaded.float.wrap).toBe("square");
    expect(loaded.float.alt?.title).toBe("Diagram 1");

    const resized = updateWordImage(ydoc, objId, {
      widthPt: 100,
      lockAspectRatio: true,
      crop: [0.1, 0.2, 0.1, 0.1],
    })!;
    expect(resized.w).toBe(100);
    expect(resized.h).toBe(50);
    expect(resized.crop).toEqual([0.1, 0.2, 0.1, 0.1]);
    expect(normalizeImageCrop([0.8, 0.8, 0.8, 0.8])[0]).toBeLessThanOrEqual(
      0.5,
    );

    expect(() =>
      setWordDrawingLink(
        ydoc,
        BODY_STORY_ID,
        bodyBlockId,
        objId,
        "data:text/html,x",
      ),
    ).toThrow();
    expect(
      setWordDrawingLink(ydoc, BODY_STORY_ID, bodyBlockId, objId, "#sec_one"),
    ).toBe(true);
    expect(listWordImages(ydoc, BODY_STORY_ID)[0].link).toBe("#sec_one");

    const cap1 = insertWordCaption(ydoc, BODY_STORY_ID, bodyBlockId, {
      label: "Figure",
      captionText: "System Overview",
    });
    const cap2 = insertWordCaption(ydoc, BODY_STORY_ID, cap1.blockId, {
      label: "Figure",
      captionText: "Follow-up",
    });
    expect(cap1.number).toBe(1);
    expect(cap2.number).toBe(2);

    expect(deleteWordImage(ydoc, BODY_STORY_ID, bodyBlockId, objId)).toBe(true);
    const svgMap = getTextDocMeta(ydoc)?.get("svgImages") as Y.Map<unknown>;
    expect(svgMap.has("blob-raster-1")).toBe(false);
  });
});

describe("notes-ops", () => {
  test("manages header/footer Link-to-Previous cloning/pruning, PAGE/NUMPAGES presets, and collaborative footnotes/endnotes", () => {
    const { ydoc, bodyBlockId } = createFreshDoc();
    insertTextInParagraph(ydoc, BODY_STORY_ID, bodyBlockId, 0, "Section 1");
    const h1 = linkSectionHeaderFooterStory(ydoc, 0, "header", "default", {
      initialText: "Global Header ",
    });
    const h1Blocks = listOrderedStoryBlocks(ydoc, h1);
    insertPageNumberPreset(ydoc, h1, h1Blocks[0].blockId, 14, "pageOfTotal");

    const brk = insertSectionBreak(ydoc, bodyBlockId, {
      start: "nextPage",
      splitAtOffset: 9,
    });
    const sec2BlockId = brk.newRightBlockId!;
    insertTextInParagraph(ydoc, BODY_STORY_ID, sec2BlockId, 0, "Section 2");

    // Section 2 inherits Section 1 header initially.
    const cfgBefore = getHeaderFooterConfig(ydoc, 1)!;
    expect(cfgBefore.headers.default.linkedToPrevious).toBe(true);
    expect(cfgBefore.headers.default.effectiveStoryId).toBe(h1);

    // Unlink clones inherited header content into an independent story.
    const h2 = setHeaderFooterLinkToPrevious(
      ydoc,
      1,
      "header",
      "default",
      false,
    )!;
    expect(h2).not.toBe(h1);
    expect(
      getHeaderFooterConfig(ydoc, 1)?.headers.default.linkedToPrevious,
    ).toBe(false);
    expect(listWordFields(ydoc, h2).simple.map((f) => f.instr)).toEqual([
      "PAGE",
      "NUMPAGES",
    ]);

    // Relink prunes the unreferenced cloned story.
    setHeaderFooterLinkToPrevious(ydoc, 1, "header", "default", true);
    expect(getStoryMap(ydoc, h2)).toBeUndefined();

    // Footnotes with per-section restart + lowerRoman endnotes.
    updateNoteNumberingProps(ydoc, 1, "footnote", {
      numRestart: "eachSect",
      numStart: 1,
    });
    const fn1 = insertWordNote(
      ydoc,
      BODY_STORY_ID,
      bodyBlockId,
      9,
      "footnote",
      {
        initialText: "First note",
      },
    );
    const fn2 = insertWordNote(
      ydoc,
      BODY_STORY_ID,
      sec2BlockId,
      9,
      "footnote",
      {
        initialText: "Restarted note",
      },
    );
    const en1 = insertWordNote(ydoc, BODY_STORY_ID, sec2BlockId, 9, "endnote", {
      initialText: "Endnote",
    });
    expect(() =>
      insertWordNote(ydoc, fn1.storyId, fn1.noteBlockId, 0, "footnote"),
    ).toThrow();

    // Footnote inside a table cell nested inside a header is also disallowed.
    const hdrTable = insertTable(ydoc, h1, { rows: 1, cols: 1 });
    const hdrSnap = readTableSnapshot(ydoc, h1, hdrTable.blockId)!;
    const hdrCellStory = hdrSnap.cellsByRow.get(hdrSnap.rows[0].rowId)![0]
      .storyId;
    const hdrCellPara = listOrderedStoryBlocks(ydoc, hdrCellStory)[0].blockId;
    expect(() =>
      insertWordNote(ydoc, hdrCellStory, hdrCellPara, 0, "footnote"),
    ).toThrow();

    // Footnote inside a body textbox IS allowed and discovered in reading order.
    const tb = insertWordShape(ydoc, BODY_STORY_ID, sec2BlockId, 0, {
      kind: "textBox",
      initialText: "Box",
    });
    const fnInBox = insertWordNote(
      ydoc,
      tb.storyId!,
      tb.textBlockId!,
      3,
      "footnote",
      { initialText: "Box note" },
    );

    const footnotes = listWordNotes(ydoc, "footnote");
    expect(footnotes.map((n) => n.displayNumber)).toEqual(["1", "1", "2"]);
    expect(footnotes.some((n) => n.objId === fnInBox.objId)).toBe(true);
    expect(deleteWordNote(ydoc, fnInBox.objId)).toBe(true);
    expect(getStoryMap(ydoc, fnInBox.storyId)).toBeUndefined();

    const endnotes = listWordNotes(ydoc, "endnote");
    expect(endnotes[0].displayNumber).toBe("i");
    expect(formatNoteOrdinal(4, "chicago")).toBe("\u00A7");
    expect(formatNoteOrdinal(5, "chicago")).toBe("**");
    expect(formatNoteOrdinal(1000, "chicago").length).toBeLessThanOrEqual(10);

    expect(deleteWordNote(ydoc, fn1.objId)).toBe(true);
    expect(getStoryMap(ydoc, fn1.storyId)).toBeUndefined();
    expect(getStoryMap(ydoc, en1.storyId)).toBeDefined();
    expect(listWordNotes(ydoc, "footnote").map((n) => n.objId)).toEqual([
      fn2.objId,
    ]);
  });
});

describe("fields-ops", () => {
  test("sanitizes HYPERLINK fields, manages bookmarks, respects locked fields on refresh, preserves TOC SDTs, symbols, and equations", () => {
    expect(WORD_KATEX_RENDER_OPTIONS).toEqual({
      trust: false,
      maxExpand: 200,
      maxSize: 100,
    });
    expect(sanitizeFieldInstruction('HYPERLINK "javascript:alert(1)"').ok).toBe(
      false,
    );
    expect(sanitizeFieldInstruction('HYPERLINK "\\\\unc\\share"').ok).toBe(
      false,
    );
    // Reject switch-first smuggling attempts while allowing legitimate leading switches.
    expect(
      sanitizeFieldInstruction('HYPERLINK \\l "Intro_1" "javascript:alert(1)"')
        .ok,
    ).toBe(false);
    expect(
      sanitizeFieldInstruction('HYPERLINK \\l "Intro_1" "file:///etc/passwd"')
        .ok,
    ).toBe(false);
    expect(
      sanitizeFieldInstruction('HYPERLINK \\l "Intro_1" "\\\\unc\\share"').ok,
    ).toBe(false);
    expect(
      sanitizeFieldInstruction('HYPERLINK \\n "https://example.org"').ok,
    ).toBe(true);
    expect(
      sanitizeFieldInstruction('HYPERLINK \\o "Tip" "https://example.org"').ok,
    ).toBe(true);
    expect(sanitizeFieldInstruction('HYPERLINK "https://example.org"').ok).toBe(
      true,
    );
    expect(sanitizeFieldInstruction('HYPERLINK \\l "Intro_1"').ok).toBe(true);
    expect(normalizeBookmarkName("123bad")).toBeNull();
    expect(normalizeBookmarkName("Valid_BM_1")).toBe("Valid_BM_1");

    const { ydoc, bodyBlockId } = createFreshDoc();
    insertTextInParagraph(ydoc, BODY_STORY_ID, bodyBlockId, 0, "Introduction");

    const bm = insertWordBookmark(
      ydoc,
      BODY_STORY_ID,
      bodyBlockId,
      0,
      bodyBlockId,
      12,
      "Intro_1",
    );
    expect(findWordBookmark(ydoc, "intro_1")?.pairId).toBe(bm.pairId);
    expect(() =>
      insertWordBookmark(
        ydoc,
        BODY_STORY_ID,
        bodyBlockId,
        0,
        bodyBlockId,
        5,
        "Intro_1",
      ),
    ).toThrow();

    const p2 = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: bodyBlockId,
    });
    const f1 = insertWordField(ydoc, BODY_STORY_ID, p2.blockId, 0, {
      instr: buildFieldInstruction({ kind: "pageref", bookmark: "Intro_1" }),
      result: "?",
    });
    const fLocked = insertWordField(ydoc, BODY_STORY_ID, p2.blockId, 1, {
      instr: "PAGE",
      result: "7",
      locked: true,
    });
    expect(toggleFieldCodeView(ydoc, f1.objId)).toBe(true);
    setFieldLocked(ydoc, fLocked.objId, true);

    // Wrap a TOC range field inside a ContentControl SDT to prove TOC refresh
    // keeps outer SDT cleanly enclosing FieldStart..FieldEnd across repeated
    // multi-paragraph and single-paragraph refreshes with zero stray paragraphs.
    const pToc = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: p2.blockId,
    });
    const sdt = insertContentControl(
      ydoc,
      BODY_STORY_ID,
      pToc.blockId,
      0,
      pToc.blockId,
      0,
      {
        kind: { type: "gallery", gallery: "Table of Contents" },
        initialText: "",
      },
    );
    // Explicit initialText: "" must not inject placeholder text ("Type here.").
    expect(
      extractParagraphText(ydoc, BODY_STORY_ID, pToc.blockId, "final"),
    ).toBe("");
    const tocRange = insertWordRangeField(
      ydoc,
      BODY_STORY_ID,
      pToc.blockId,
      1,
      pToc.blockId,
      1,
      {
        instr: buildFieldInstruction({ kind: "toc", minLevel: 1, maxLevel: 3 }),
        initialResultText: "Old TOC",
      },
    );

    const blocksBeforeToc = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).length;
    const refreshRes = applyRefreshedFields(ydoc, [
      { objId: f1.objId, result: "3" },
      { objId: fLocked.objId, result: "99" },
      {
        pairId: tocRange.pairId,
        tocEntries: [
          { text: "Chapter 1", level: 1, pageNumber: "1", bookmark: "Intro_1" },
          { text: "Section 1.1", level: 2, pageNumber: "2" },
        ],
      },
    ]);
    expect(refreshRes).toEqual({ updated: 2, skippedLocked: 1 });
    const fieldsAfter = listWordFields(ydoc, BODY_STORY_ID);
    expect(fieldsAfter.simple.find((f) => f.objId === f1.objId)?.result).toBe(
      "3",
    );
    expect(
      fieldsAfter.simple.find((f) => f.objId === fLocked.objId)?.result,
    ).toBe("7");

    // 2 TOC entries -> exactly +1 paragraph (zero empty trailing paragraph).
    const blocksAfterR1 = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
    expect(blocksAfterR1.length).toBe(blocksBeforeToc + 1);
    const tocAfterR1 = fieldsAfter.range.find(
      (r) => r.pairId === tocRange.pairId,
    )!;
    const sdtAfterR1 = listContentControls(ydoc, BODY_STORY_ID).find(
      (c) => c.pairId === sdt.pairId,
    )!;
    expect(sdtAfterR1.startBlockId).toBe(tocAfterR1.startBlockId);
    expect(sdtAfterR1.startOffset).toBeLessThan(tocAfterR1.startOffset);
    expect(sdtAfterR1.endBlockId).toBe(tocAfterR1.endBlockId);
    expect(sdtAfterR1.endOffset).toBeGreaterThan(tocAfterR1.endOffset);
    expect(sdtAfterR1.text).toBe("Chapter 1\t1\nSection 1.1\t2");
    const tocStartPara = blocksAfterR1.find(
      (b) => b.blockId === tocAfterR1.startBlockId,
    );
    expect(
      tocStartPara?.kind === "para" ? tocStartPara.props?.style : undefined,
    ).toBe("TOC1");

    // Second multi-paragraph refresh (3 entries -> +2 total paragraphs from baseline).
    applyRefreshedFields(ydoc, [
      {
        pairId: tocRange.pairId,
        tocEntries: [
          { text: "One", level: 1, pageNumber: "1", bookmark: "Intro_1" },
          { text: "Two", level: 2, pageNumber: "2" },
          { text: "Three", level: 3, pageNumber: "4" },
        ],
      },
    ]);
    expect(listOrderedStoryBlocks(ydoc, BODY_STORY_ID).length).toBe(
      blocksBeforeToc + 2,
    );
    const sdtAfterR2 = listContentControls(ydoc, BODY_STORY_ID).find(
      (c) => c.pairId === sdt.pairId,
    )!;
    const tocAfterR2 = listWordFields(ydoc, BODY_STORY_ID).range.find(
      (r) => r.pairId === tocRange.pairId,
    )!;
    expect(sdtAfterR2.endBlockId).toBe(tocAfterR2.endBlockId);
    expect(sdtAfterR2.endOffset).toBeGreaterThan(tocAfterR2.endOffset);
    expect(sdtAfterR2.text).toBe("One\t1\nTwo\t2\nThree\t4");

    // Collapse back to 1 entry -> back to baseline paragraph count, SDT still intact.
    applyRefreshedFields(ydoc, [
      {
        pairId: tocRange.pairId,
        tocEntries: [{ text: "Solo", level: 1, pageNumber: "1" }],
      },
    ]);
    expect(listOrderedStoryBlocks(ydoc, BODY_STORY_ID).length).toBe(
      blocksBeforeToc,
    );
    const sdtAfterR3 = listContentControls(ydoc, BODY_STORY_ID).find(
      (c) => c.pairId === sdt.pairId,
    )!;
    expect(sdtAfterR3.text).toBe("Solo\t1");

    // Symbol + Equation
    expect(() =>
      insertWordSymbol(ydoc, BODY_STORY_ID, p2.blockId, 0, {
        char: "\u03B1",
        symFont: "Symbol; url(evil)",
      }),
    ).toThrow();
    insertWordSymbol(ydoc, BODY_STORY_ID, p2.blockId, 0, {
      char: "\u03B1",
      symFont: "Symbol",
    });

    const eq = insertWordEquation(ydoc, BODY_STORY_ID, p2.blockId, 0, {
      linear: "E = mc^2",
      display: true,
      math: { cached: true },
    });
    const updatedEq = updateWordEquation(ydoc, eq.objId, {
      linear: "a^2 + b^2 = c^2",
    })!;
    expect(updatedEq.linear).toBe("a^2 + b^2 = c^2");
    expect(updatedEq.math).toBeUndefined();
    expect(getWordEquation(ydoc, eq.objId)?.display).toBe(true);

    expect(deleteWordBookmark(ydoc, "Intro_1")).toBe(true);
    expect(listWordBookmarks(ydoc)).toHaveLength(0);
  });
});

describe("objects-ops", () => {
  test("manages live nested textbox stories, overflow cycle guard, interactive Content Controls, ControlLock, extra preservation, and two-peer convergence", () => {
    const peerA = createFreshDoc();
    const peerB = new Y.Doc();
    syncPeers(peerA.ydoc, peerB);

    const tb1 = insertWordShape(
      peerA.ydoc,
      BODY_STORY_ID,
      peerA.bodyBlockId,
      0,
      {
        kind: "textBox",
        widthPt: 200,
        heightPt: 80,
        fill: [240, 245, 255],
        stroke: [46, 111, 216],
        initialText: "Callout ",
        textBody: { autoFit: true, anchor: "center" },
      },
    );
    const tb2 = insertWordShape(
      peerA.ydoc,
      BODY_STORY_ID,
      peerA.bodyBlockId,
      1,
      {
        kind: "textBox",
        initialText: "Overflow",
      },
    );

    updateTextBoxBody(peerA.ydoc, tb1.storyId!, { nextStoryId: tb2.storyId! });
    expect(() =>
      updateTextBoxBody(peerA.ydoc, tb2.storyId!, {
        nextStoryId: tb1.storyId!,
      }),
    ).toThrow();
    expect(getWordShape(peerA.ydoc, tb1.objId)?.textBody?.nextStoryId).toBe(
      tb2.storyId,
    );

    updateWordShape(peerA.ydoc, tb1.objId, { widthPt: 240, strokeWidth: 2 });
    syncPeers(peerA.ydoc, peerB);
    expect(getWordShape(peerB, tb1.objId)?.w).toBe(240);

    // Concurrent nested textbox editing converges across peers with both edits preserved.
    insertTextInParagraph(peerA.ydoc, tb1.storyId!, tb1.textBlockId!, 8, "A");
    insertTextInParagraph(peerB, tb1.storyId!, tb1.textBlockId!, 8, "B");
    syncPeers(peerA.ydoc, peerB);
    const convergedA = getTextBoxPlainText(peerA.ydoc, tb1.storyId!);
    const convergedB = getTextBoxPlainText(peerB, tb1.storyId!);
    expect(convergedA).toBe(convergedB);
    expect(convergedA).toContain("A");
    expect(convergedA).toContain("B");

    // Deleting tb2 clears inbound nextStoryId on tb1.
    expect(
      deleteWordShape(peerA.ydoc, BODY_STORY_ID, peerA.bodyBlockId, tb2.objId),
    ).toBe(true);
    expect(
      getWordShape(peerA.ydoc, tb1.objId)?.textBody?.nextStoryId,
    ).toBeUndefined();

    // Interactive Content Controls: CheckBox, DropDown, temporary PlainText, locks & extra preservation.
    const pCtrl = insertParagraph(peerA.ydoc, BODY_STORY_ID, {
      afterBlockId: peerA.bodyBlockId,
    });
    const cb = insertContentControl(
      peerA.ydoc,
      BODY_STORY_ID,
      pCtrl.blockId,
      0,
      pCtrl.blockId,
      0,
      {
        kind: createDefaultCheckBoxKind(false),
        title: "Approved",
        lock: "sdtLocked",
      },
    );
    // Attach opaque OOXML extra to verify preservation across edits.
    const startObj = getTextDocObjects(peerA.ydoc)?.get(
      cb.startObjId,
    ) as Y.Map<unknown>;
    const rawCtrl = getContentControl(peerA.ydoc, cb.startObjId)!;
    startObj.set("control", {
      ...rawCtrl,
      extra: ['<w15:appearance w15:val="boundingBox"/>'],
    });

    expect(toggleCheckBoxControl(peerA.ydoc, BODY_STORY_ID, cb.pairId)).toEqual(
      {
        ok: true,
        checked: true,
      },
    );
    const cbRange = listContentControls(peerA.ydoc, BODY_STORY_ID).find(
      (c) => c.pairId === cb.pairId,
    )!;
    expect(cbRange.text).toBe(CHECKBOX_CHECKED_CHAR);
    expect(cbRange.control.extra).toEqual([
      '<w15:appearance w15:val="boundingBox"/>',
    ]);
    // sdtLocked blocks deletion but allows content edit.
    expect(deleteContentControl(peerA.ydoc, BODY_STORY_ID, cb.pairId)).toEqual({
      ok: false,
      reason: "sdt_locked",
    });

    // contentLocked blocks editing AND blocks content-erasing deletion, while
    // allowing keepContent: true unwrapping with content preserved.
    updateContentControlProps(peerA.ydoc, cb.startObjId, {
      lock: "contentLocked",
    });
    expect(toggleCheckBoxControl(peerA.ydoc, BODY_STORY_ID, cb.pairId)).toEqual(
      {
        ok: false,
        reason: "content_locked",
      },
    );
    expect(getContentControl(peerA.ydoc, cb.startObjId)?.extra).toEqual([
      '<w15:appearance w15:val="boundingBox"/>',
    ]);
    expect(deleteContentControl(peerA.ydoc, BODY_STORY_ID, cb.pairId)).toEqual({
      ok: false,
      reason: "content_locked",
    });
    expect(
      deleteContentControl(peerA.ydoc, BODY_STORY_ID, cb.pairId, {
        keepContent: true,
      }),
    ).toEqual({ ok: true });
    expect(
      extractParagraphText(peerA.ydoc, BODY_STORY_ID, pCtrl.blockId, "final"),
    ).toContain(CHECKBOX_CHECKED_CHAR);

    // sdtLocked + temporary must NOT unwrap on edit.
    const lockedTmp = insertContentControl(
      peerA.ydoc,
      BODY_STORY_ID,
      pCtrl.blockId,
      0,
      pCtrl.blockId,
      0,
      {
        kind: { type: "text", multiLine: false },
        temporary: true,
        lock: "sdtLocked",
      },
    );
    expect(
      setContentControlValue(
        peerA.ydoc,
        BODY_STORY_ID,
        lockedTmp.pairId,
        "Kept Wrapper",
      ),
    ).toEqual({ ok: true, value: "Kept Wrapper", unwrapped: false });
    expect(
      listContentControls(peerA.ydoc, BODY_STORY_ID).some(
        (c) => c.pairId === lockedTmp.pairId,
      ),
    ).toBe(true);

    // DropDown validation + temporary PlainText auto-unwrap.
    const dd = insertContentControl(
      peerA.ydoc,
      BODY_STORY_ID,
      pCtrl.blockId,
      0,
      pCtrl.blockId,
      0,
      {
        kind: {
          type: "dropDown",
          items: [
            { display: "Draft", value: "draft" },
            { display: "Final", value: "final" },
          ],
        },
      },
    );
    expect(
      setContentControlValue(peerA.ydoc, BODY_STORY_ID, dd.pairId, "bogus"),
    ).toEqual({ ok: false, reason: "invalid_option" });
    expect(
      setContentControlValue(peerA.ydoc, BODY_STORY_ID, dd.pairId, "final"),
    ).toEqual({ ok: true, value: "Final", unwrapped: false });

    const tmp = insertContentControl(
      peerA.ydoc,
      BODY_STORY_ID,
      pCtrl.blockId,
      0,
      pCtrl.blockId,
      0,
      {
        kind: { type: "text", multiLine: false },
        temporary: true,
      },
    );
    expect(
      setContentControlValue(
        peerA.ydoc,
        BODY_STORY_ID,
        tmp.pairId,
        "Line 1\nLine 2",
      ),
    ).toEqual({ ok: true, value: "Line 1 Line 2", unwrapped: true });
    expect(
      listContentControls(peerA.ydoc, BODY_STORY_ID).some(
        (c) => c.pairId === tmp.pairId,
      ),
    ).toBe(false);
  });
});
