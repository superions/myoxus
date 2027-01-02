// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

/**
 * myoxus-new-test admission:
 * - Value: protects style inheritance resolution, Format Painter commit hooks,
 *   multi-section break split/absorb, page setup/watermark/URL sanitization,
 *   and header/footer story linking against golden `.yjs` fixtures.
 * - Protection need: `text-doc.unit.spec.ts` covers only base session/story/
 *   sanitization contracts and has zero coverage for `styles-ops.ts` / `section-ops.ts`.
 * - Recurring need: Wave 3 UI (`WD-07b`, `WD-07c`, `WD-09a`) and server
 *   `materialize.rs` (`WD-03b`) depend on these Yjs CRDT invariants.
 * - Owning suite: `virgultum.vitest` (`virgultum/content/src/text-doc/*.unit.spec.ts`).
 */

import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import {
  absorbSectionProps,
  clearWatermark,
  deleteSectionBreak,
  getPageBackground,
  getSectionByIndex,
  getWatermark,
  insertSectionBreak,
  linkSectionHeaderFooterStory,
  listDocumentSections,
  resolveEffectiveHeaderFooterStoryId,
  unlinkSectionHeaderFooterStory,
  updatePageBackground,
  updateSectionPageSetup,
  updateWatermark,
  TEXT_DOC_PAPER_SIZES,
} from "./section-ops";
import { TextDocSession } from "./session";
import {
  BODY_STORY_ID,
  FOOTER_STORY_PREFIX,
  getTextDocStories,
  HEADER_STORY_PREFIX,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  setParagraphMark,
  toPlainObject,
} from "./story-ops";
import {
  applyFormatPainterSnapshot,
  applyStyleToParagraph,
  attachFormatPainterOneShot,
  captureFormatPainterSnapshot,
  createCustomStyle,
  deleteCustomStyle,
  resolveEffectiveCharProps,
  resolveEffectiveParaProps,
  resolveEffectiveTableStyle,
  resolveStyleChain,
  updateDocumentStyleDefaults,
  updateStyle,
  type TextDocStyleSheet,
  type TextDocTableStyleParts,
} from "./styles-ops";
import { insertTable } from "./table-ops";

function loadGoldenFixtureBytes(name: string): Uint8Array {
  const path = resolve(
    process.cwd(),
    "build/fixtures/contracts/text-doc",
    `${name}.yjs`,
  );
  return new Uint8Array(readFileSync(path));
}

function syncPeers(docA: Y.Doc, docB: Y.Doc): void {
  const svA = Y.encodeStateVector(docA);
  const svB = Y.encodeStateVector(docB);
  Y.applyUpdate(docA, Y.encodeStateAsUpdate(docB, svA), "sync");
  Y.applyUpdate(docB, Y.encodeStateAsUpdate(docA, svB), "sync");
}

function makeSampleStyleSheet(): TextDocStyleSheet {
  return {
    defaultChr: {
      font: "Aptos",
      fontAsciiTheme: "minorHAnsi",
      fontHansiTheme: "minorHAnsi",
      size: 12,
      lang: "en-US",
    },
    defaultPara: {
      spaceAfter: 8,
      lineSpacing: { rule: "multiple", value: 1.15 },
      widowControl: true,
    },
    defaultParaPresent: true,
    styles: [
      {
        id: "Normal",
        name: "Normal",
        kind: "paragraph",
        para: { spaceAfter: 4 },
        chr: {},
        quick: true,
        builtin: true,
      },
      {
        id: "Heading1",
        name: "Heading 1",
        kind: "paragraph",
        basedOn: "Normal",
        para: {
          spaceBefore: 18,
          keepNext: true,
          outlineLevel: 0,
          tabs: [
            { pos: 72, align: "left", leader: "none" },
            { pos: 144, align: "right", leader: "dot" },
          ],
        },
        chr: {
          font: "Aptos Display",
          size: 20,
          bold: true,
          color: { Rgb: [15, 71, 97] },
        },
        quick: true,
        builtin: true,
      },
      {
        id: "SubHeading",
        name: "Sub Heading",
        kind: "paragraph",
        basedOn: "Heading1",
        para: {
          tabs: [{ pos: 72, align: "clear" }],
        },
        chr: { italic: true },
      },
      {
        id: "Strong",
        name: "Strong",
        kind: "character",
        chr: { bold: true, color: { Rgb: [200, 0, 0] } },
        quick: true,
        builtin: true,
      },
      {
        id: "TableGrid",
        name: "Table Grid",
        kind: "table",
        para: { spaceAfter: 0, lineSpacing: { rule: "multiple", value: 1 } },
        table: {
          borders: {
            top: { style: "single", width: 0.5, space: 0 },
            left: { style: "single", width: 0.5, space: 0 },
            bottom: { style: "single", width: 0.5, space: 0 },
            right: { style: "single", width: 0.5, space: 0 },
          },
        },
      },
      {
        id: "RedGrid",
        name: "Red Grid",
        kind: "table",
        basedOn: "TableGrid",
        chr: { bold: true },
        table: {
          borders: {
            top: { style: "single", width: 2, color: [192, 0, 0], space: 0 },
          },
          headerFill: [192, 0, 0],
        },
      },
    ],
  };
}

describe("styles-ops", () => {
  test("resolves inheritance chain with cycle guard, Normal fallback, theme clearing, and symFont isolation", () => {
    const sheet = makeSampleStyleSheet();

    const paraRes = resolveEffectiveParaProps(sheet, {
      style: "SubHeading",
      spaceBefore: 24,
    });
    expect(paraRes.resolved.style).toBe("SubHeading");
    expect(paraRes.resolved.spaceBefore).toBe(24);
    expect(paraRes.resolved.spaceAfter).toBe(4);
    expect(paraRes.resolved.keepNext).toBe(true);
    expect(paraRes.resolved.outlineLevel).toBe(0);
    // Tab at 72pt cleared by SubHeading; 144pt retained.
    expect(paraRes.resolved.tabs).toEqual([
      { pos: 144, align: "right", leader: "dot" },
    ]);

    // Undefined paragraph style falls back to Normal (not raw defaults).
    const unknownPara = resolveEffectiveParaProps(sheet, {
      style: "DoesNotExist",
    });
    expect(unknownPara.resolved.style).toBe("DoesNotExist");
    expect(unknownPara.resolved.spaceAfter).toBe(4);

    // Character resolution: defaults -> table -> para chain -> char style -> direct.
    const charRes = resolveEffectiveCharProps(
      sheet,
      "Heading1",
      { style: "Strong", font: "Georgia" },
      { italic: true },
    );
    expect(charRes.resolved.font).toBe("Georgia");
    expect(charRes.props.fontAsciiTheme).toBeUndefined();
    expect(charRes.props.fontHansiTheme).toBeUndefined();
    expect(charRes.resolved.size).toBe(20);
    expect(charRes.resolved.bold).toBe(true);
    expect(charRes.resolved.italic).toBe(true);
    expect(charRes.resolved.color).toEqual({ Rgb: [200, 0, 0] });

    // Style-level symFont must never leak onto runs; direct symFont wins.
    const normal = sheet.styles.find((s) => s.id === "Normal")!;
    normal.chr = { symFont: "Wingdings" };
    expect(resolveEffectiveCharProps(sheet, "Normal", {}).resolved.font).toBe(
      "Aptos",
    );
    const symOnlyRes = resolveEffectiveCharProps(sheet, "Normal", {
      symFont: "Wingdings",
    });
    expect(symOnlyRes.resolved.font).toBe("Wingdings");
    expect(symOnlyRes.resolved.fontCs).toBe("Aptos");
    const symWithFontRes = resolveEffectiveCharProps(sheet, "Normal", {
      font: "Georgia",
      symFont: "Wingdings",
    });
    expect(symWithFontRes.resolved.font).toBe("Wingdings");
    expect(symWithFontRes.resolved.fontCs).toBe("Georgia");

    // Cycle-safe basedOn chain terminates cleanly.
    normal.basedOn = "SubHeading";
    const cyclicChain = resolveStyleChain(sheet, "SubHeading");
    expect(cyclicChain.map((s) => s.id)).toEqual([
      "Normal",
      "Heading1",
      "SubHeading",
    ]);

    // Table style inheritance merges borders edge-by-edge.
    const tableStyle = resolveEffectiveTableStyle(sheet, "RedGrid");
    expect(tableStyle).not.toBeNull();
    expect(tableStyle!.chr.bold).toBe(true);
    expect(tableStyle!.para.spaceAfter).toBe(0);
    expect(tableStyle!.parts.headerFill).toEqual([192, 0, 0]);
    expect(tableStyle!.parts.borders?.top?.width).toBe(2);
    expect(tableStyle!.parts.borders?.left?.width).toBe(0.5);

    // Rust-seeded Option::None fields serialize as explicit null and must not
    // overwrite non-null parent TableStyleParts / TextDocTablePartFormat values.
    sheet.styles.push(
      {
        id: "RustParentTable",
        name: "Rust Parent Table",
        kind: "table",
        table: {
          bandSize: 1,
          colBandSize: 2,
          fill: [240, 240, 240],
          cellMargins: [4, 6, 4, 6],
          indent: 12,
          headerFill: [10, 20, 30],
          bandFill: [230, 230, 230],
          totalBorderTop: { style: "double", width: 1.5, space: 0 },
          firstColFill: [220, 220, 220],
          lastColFill: [210, 210, 210],
          totalFill: [200, 200, 200],
          colBandFill: [245, 245, 245],
          borders: {
            top: { style: "single", width: 1, space: 0 },
          },
          regions: {
            firstRow: {
              chr: { bold: true },
              fill: [10, 20, 30],
              borders: {
                bottom: { style: "single", width: 1.5, space: 0 },
              },
              align: "center",
              vAlign: "center",
            },
          },
        },
      },
      {
        id: "RustDerivedTable",
        name: "Rust Derived Table",
        kind: "table",
        basedOn: "RustParentTable",
        table: {
          bandSize: null,
          colBandSize: null,
          fill: null,
          cellMargins: null,
          indent: null,
          headerFill: null,
          bandFill: null,
          totalBorderTop: null,
          firstColFill: null,
          lastColFill: null,
          totalFill: null,
          colBandFill: null,
          borders: null,
          regions: {
            firstRow: {
              chr: { italic: true },
              fill: null,
              borders: null,
              align: null,
              vAlign: null,
            },
          },
        } as unknown as TextDocTableStyleParts,
      },
    );
    const rustDerived = resolveEffectiveTableStyle(sheet, "RustDerivedTable");
    expect(rustDerived).not.toBeNull();
    expect(rustDerived!.parts.bandSize).toBe(1);
    expect(rustDerived!.parts.colBandSize).toBe(2);
    expect(rustDerived!.parts.fill).toEqual([240, 240, 240]);
    expect(rustDerived!.parts.cellMargins).toEqual([4, 6, 4, 6]);
    expect(rustDerived!.parts.indent).toBe(12);
    expect(rustDerived!.parts.headerFill).toEqual([10, 20, 30]);
    expect(rustDerived!.parts.bandFill).toEqual([230, 230, 230]);
    expect(rustDerived!.parts.totalBorderTop?.style).toBe("double");
    expect(rustDerived!.parts.firstColFill).toEqual([220, 220, 220]);
    expect(rustDerived!.parts.lastColFill).toEqual([210, 210, 210]);
    expect(rustDerived!.parts.totalFill).toEqual([200, 200, 200]);
    expect(rustDerived!.parts.colBandFill).toEqual([245, 245, 245]);
    expect(rustDerived!.parts.borders?.top?.width).toBe(1);
    expect(rustDerived!.parts.regions?.firstRow?.fill).toEqual([10, 20, 30]);
    expect(rustDerived!.parts.regions?.firstRow?.align).toBe("center");
    expect(rustDerived!.parts.regions?.firstRow?.vAlign).toBe("center");
    expect(rustDerived!.parts.regions?.firstRow?.borders?.bottom?.width).toBe(
      1.5,
    );
    expect(rustDerived!.parts.regions?.firstRow?.chr?.bold).toBe(true);
    expect(rustDerived!.parts.regions?.firstRow?.chr?.italic).toBe(true);
  });

  test("creates, updates, deletes custom styles and enforces font sanitization and cycle guards", () => {
    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);
    updateDocumentStyleDefaults(
      ydoc,
      {
        defaultChr: { font: "Calibri", size: 11 },
        defaultPara: { spaceAfter: 6 },
      },
      session.localOrigin,
    );

    const created = createCustomStyle(
      ydoc,
      {
        name: "Callout Note",
        basedOn: "Normal",
        para: { indentLeft: 18, spaceAfter: 10 },
        chr: { font: "'Times New Roman'", italic: true, size: 10.5 },
        quick: true,
      },
      session.localOrigin,
    );
    expect(created.id).toBe("CalloutNote");
    expect(created.chr?.font).toBe("Times New Roman");
    expect(created.builtin).toBe(false);

    // Reject CSS injection in font names.
    expect(() =>
      createCustomStyle(ydoc, {
        name: "Bad Font",
        chr: { font: "Arial; background: url(https://evil.test)" },
      }),
    ).toThrow(/Unsafe or invalid font name/);

    expect(() =>
      updateStyle(ydoc, "CalloutNote", {
        chr: { font: "Foo{color:red}" },
      }),
    ).toThrow(/Unsafe or invalid font name/);

    // Reject basedOn cycles.
    const child = createCustomStyle(
      ydoc,
      {
        name: "Callout Child",
        basedOn: "CalloutNote",
      },
      session.localOrigin,
    );
    expect(() =>
      updateStyle(ydoc, "CalloutNote", { basedOn: child.id }),
    ).toThrow(/cycle/i);

    const updated = updateStyle(
      ydoc,
      created.id,
      { chr: { font: "Georgia", bold: true } },
      session.localOrigin,
    );
    expect(updated.chr?.bold).toBe(true);
    expect(updated.chr?.font).toBe("Georgia");

    const blockId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    applyStyleToParagraph(
      ydoc,
      BODY_STORY_ID,
      blockId,
      child.id,
      session.localOrigin,
    );
    const resolved = resolveEffectiveCharProps(ydoc, child.id);
    expect(resolved.resolved.font).toBe("Georgia");
    expect(resolved.resolved.bold).toBe(true);

    // Deleting CalloutNote rebases CalloutChild without throwing.
    const removed = deleteCustomStyle(ydoc, created.id, session.localOrigin);
    expect(removed?.id).toBe("CalloutNote");
    expect(resolveStyleChain(ydoc, child.id).map((s) => s.id)).toEqual([
      child.id,
    ]);

    session.dispose();
  });

  test("Format Painter snapshots and applies across paragraphs and TextDocSession selection-commit hook", () => {
    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);
    const firstId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    insertTextInParagraph(
      ydoc,
      BODY_STORY_ID,
      firstId,
      0,
      "Source text",
      {
        bold: true,
        color: { Rgb: [20, 90, 160] },
        link: "https://example.com",
        symFont: "Wingdings",
        ins: "rev-1",
      },
      session.localOrigin,
    );
    session.setParagraphProps(BODY_STORY_ID, firstId, {
      align: "center",
      indentLeft: 24,
      style: "Heading1",
      numChange: { rev: "rev-num-src", original: "1." },
    });

    const second = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: firstId,
      text: "Target one",
      props: {
        align: "right",
        spaceAfter: 12,
        numChange: { rev: "rev-num-dst", original: "A." },
      },
      origin: session.localOrigin,
    });
    const third = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: second.blockId,
      text: "Target two",
      origin: session.localOrigin,
    });
    // Add a link + symbol on target to verify Format Painter clears formatting
    // without stripping links/revisions/symFont.
    session.formatRange(BODY_STORY_ID, second.blockId, 0, 6, {
      italic: true,
      link: "https://keep-me.example",
      del: "rev-2",
    });

    const snapshot = captureFormatPainterSnapshot(ydoc, {
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: firstId, offset: 2 },
      focus: { blockId: firstId, offset: 6 },
    });
    expect(snapshot).not.toBeNull();
    expect(snapshot!.charProps.bold).toBe(true);
    expect(snapshot!.charProps.link).toBeUndefined();
    expect(snapshot!.charProps.symFont).toBeUndefined();
    expect(snapshot!.charProps.ins).toBeUndefined();
    expect(snapshot!.paraProps?.align).toBe("center");
    expect(snapshot!.paraProps?.indentLeft).toBe(24);
    expect(snapshot!.paraProps?.numChange).toBeUndefined();
    const inheritedSnap = captureFormatPainterSnapshot(
      ydoc,
      {
        kind: "text",
        storyId: BODY_STORY_ID,
        anchor: { blockId: firstId, offset: 2 },
        focus: { blockId: firstId, offset: 6 },
      },
      { resolveInherited: true },
    );
    expect(inheritedSnap?.paraProps?.numChange).toBeUndefined();

    // One-shot selection commit binding via TextDocSession.
    const binding = attachFormatPainterOneShot(session, snapshot!);
    expect(binding.isActive()).toBe(true);

    session.commitSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: second.blockId, offset: 0 },
      focus: { blockId: third.blockId, offset: 6 },
    });

    expect(binding.isActive()).toBe(false);

    const secondBlock = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).find(
      (b) => b.blockId === second.blockId,
    );
    expect(secondBlock?.kind).toBe("para");
    if (secondBlock?.kind === "para") {
      expect(secondBlock.props?.align).toBe("center");
      expect(secondBlock.props?.indentLeft).toBe(24);
      expect(secondBlock.props?.spaceAfter).toBeUndefined();
      expect(secondBlock.props?.numChange).toEqual({
        rev: "rev-num-dst",
        original: "A.",
      });
      const ops = secondBlock.text.toDelta();
      expect(ops[0].attributes?.bold).toBe(true);
      expect(ops[0].attributes?.italic).toBeUndefined();
      expect(ops[0].attributes?.link).toBe("https://keep-me.example");
      expect(ops[0].attributes?.del).toBe("rev-2");
    }

    // Applying again after one-shot disarmed does nothing.
    const fourth = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: third.blockId,
      text: "Untouched",
      origin: session.localOrigin,
    });
    session.commitSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: fourth.blockId, offset: 0 },
      focus: { blockId: fourth.blockId, offset: 5 },
    });
    const fourthBlock = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).find(
      (b) => b.blockId === fourth.blockId,
    );
    if (fourthBlock?.kind === "para") {
      expect(fourthBlock.props?.align).toBeUndefined();
    }

    // Locked mode stays active across commits until explicitly disposed.
    const lockedBinding = attachFormatPainterOneShot(
      session,
      {
        ...snapshot!,
        includePara: false,
      },
      { locked: true },
    );
    expect(
      applyFormatPainterSnapshot(
        ydoc,
        {
          kind: "text",
          storyId: BODY_STORY_ID,
          anchor: { blockId: fourth.blockId, offset: 0 },
          focus: { blockId: fourth.blockId, offset: 4 },
        },
        { ...snapshot!, includePara: false },
      ),
    ).toBe(true);
    expect(lockedBinding.isActive()).toBe(true);
    lockedBinding.dispose();
    expect(lockedBinding.isActive()).toBe(false);

    // Collapsed selection on an empty paragraph replaces prior block.mark
    // formatting while preserving non-formatting keys (ins/del/fmtChange/symFont/link*).
    const emptyPara = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: fourth.blockId,
      mark: {
        italic: true,
        color: { Rgb: [220, 20, 60] },
        size: 16,
        ins: "rev-mark-ins",
        del: "rev-mark-del",
        fmtChange: { rev: "rev-mark-fmt", old: { bold: false } },
        symFont: "Symbol",
        link: "https://keep-mark.example",
        linkTooltip: "Keep",
        linkHistory: "off",
      },
      origin: session.localOrigin,
    });
    expect(
      applyFormatPainterSnapshot(
        ydoc,
        {
          kind: "text",
          storyId: BODY_STORY_ID,
          anchor: { blockId: emptyPara.blockId, offset: 0 },
          focus: { blockId: emptyPara.blockId, offset: 0 },
        },
        snapshot!,
        session.localOrigin,
      ),
    ).toBe(true);
    const updatedEmpty = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).find(
      (b) => b.blockId === emptyPara.blockId,
    );
    expect(updatedEmpty?.kind).toBe("para");
    if (updatedEmpty?.kind === "para") {
      expect(updatedEmpty.mark?.bold).toBe(true);
      expect(updatedEmpty.mark?.color).toEqual({ Rgb: [20, 90, 160] });
      expect(updatedEmpty.mark?.italic).toBeUndefined();
      expect(updatedEmpty.mark?.size).toBeUndefined();
      expect(updatedEmpty.mark?.ins).toBe("rev-mark-ins");
      expect(updatedEmpty.mark?.del).toBe("rev-mark-del");
      expect(updatedEmpty.mark?.fmtChange).toEqual({
        rev: "rev-mark-fmt",
        old: { bold: false },
      });
      expect(updatedEmpty.mark?.symFont).toBe("Symbol");
      expect(updatedEmpty.mark?.link).toBe("https://keep-mark.example");
      expect(updatedEmpty.mark?.linkTooltip).toBe("Keep");
      expect(updatedEmpty.mark?.linkHistory).toBe("off");
    }

    // Empty table cell paragraph also replaces prior block.mark formatting.
    const tableRes = insertTable(session, BODY_STORY_ID, {
      afterBlockId: emptyPara.blockId,
      rows: 1,
      cols: 1,
    });
    const cellStoryId = tableRes.cellStoryIds[0];
    const cellParaId = listOrderedStoryBlocks(ydoc, cellStoryId)[0].blockId;
    setParagraphMark(
      ydoc,
      cellStoryId,
      cellParaId,
      {
        italic: true,
        size: 18,
        color: { Rgb: [1, 2, 3] },
        del: "rev-cell-del",
      },
      session.localOrigin,
    );
    expect(
      applyFormatPainterSnapshot(
        ydoc,
        {
          kind: "tableCells",
          storyId: BODY_STORY_ID,
          tableBlockId: tableRes.blockId,
          startRowId: tableRes.rowIds[0],
          startColId: tableRes.colIds[0],
          endRowId: tableRes.rowIds[0],
          endColId: tableRes.colIds[0],
        },
        snapshot!,
        session.localOrigin,
      ),
    ).toBe(true);
    const updatedCellPara = listOrderedStoryBlocks(ydoc, cellStoryId)[0];
    expect(updatedCellPara?.kind).toBe("para");
    if (updatedCellPara?.kind === "para") {
      expect(updatedCellPara.mark?.bold).toBe(true);
      expect(updatedCellPara.mark?.color).toEqual({ Rgb: [20, 90, 160] });
      expect(updatedCellPara.mark?.italic).toBeUndefined();
      expect(updatedCellPara.mark?.size).toBeUndefined();
      expect(updatedCellPara.mark?.del).toBe("rev-cell-del");
    }

    // session.readonly guard prevents attachFormatPainterOneShot from applying or disarming.
    const fifth = insertParagraph(ydoc, BODY_STORY_ID, {
      afterBlockId: tableRes.blockId,
      text: "Readonly target",
      origin: session.localOrigin,
    });
    let appliedCount = 0;
    const roBinding = attachFormatPainterOneShot(session, snapshot!, {
      onApplied: () => {
        appliedCount += 1;
      },
    });
    session.setReadonly(true);
    session.commitSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: fifth.blockId, offset: 0 },
      focus: { blockId: fifth.blockId, offset: 8 },
    });
    expect(appliedCount).toBe(0);
    expect(roBinding.isActive()).toBe(true);
    const fifthReadonly = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).find(
      (b) => b.blockId === fifth.blockId,
    );
    if (fifthReadonly?.kind === "para") {
      expect(fifthReadonly.text.toDelta()[0]?.attributes?.bold).toBeUndefined();
    }

    session.setReadonly(false);
    session.commitSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: fifth.blockId, offset: 0 },
      focus: { blockId: fifth.blockId, offset: 8 },
    });
    expect(appliedCount).toBe(1);
    expect(roBinding.isActive()).toBe(false);
    const fifthApplied = listOrderedStoryBlocks(ydoc, BODY_STORY_ID).find(
      (b) => b.blockId === fifth.blockId,
    );
    if (fifthApplied?.kind === "para") {
      expect(fifthApplied.text.toDelta()[0]?.attributes?.bold).toBe(true);
    }

    session.dispose();
  });
});

describe("section-ops", () => {
  test("inserts/splits section breaks, deletes/absorbs linked headers/footers, and converges across two peers", () => {
    const docA = new Y.Doc();
    const docB = new Y.Doc();
    const sessionA = new TextDocSession(docA);
    const p1 = sessionA.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    insertTextInParagraph(
      docA,
      BODY_STORY_ID,
      p1,
      0,
      "AlphaBeta",
      undefined,
      sessionA.localOrigin,
    );

    const header0 = linkSectionHeaderFooterStory(
      docA,
      0,
      "header",
      "default",
      { initialText: "Document Header" },
      sessionA.localOrigin,
    );
    const footer0 = linkSectionHeaderFooterStory(
      docA,
      0,
      "footer",
      "default",
      { initialText: "Page Footer" },
      sessionA.localOrigin,
    );
    expect(header0.startsWith(HEADER_STORY_PREFIX)).toBe(true);
    expect(footer0.startsWith(FOOTER_STORY_PREFIX)).toBe(true);

    // Split paragraph into two sections.
    const splitRes = insertSectionBreak(
      docA,
      p1,
      { splitAtOffset: 5, start: "continuous" },
      sessionA.localOrigin,
    );
    expect(splitRes.terminatorBlockId).toBe(p1);
    expect(splitRes.followingSectionIndex).toBe(1);

    const sections = listDocumentSections(docA);
    expect(sections).toHaveLength(2);
    expect(sections[0].props.headers.default).toBe(header0);
    expect(sections[0].props.footers.default).toBe(footer0);
    // Following section links headers/footers to previous and starts continuously.
    expect(sections[1].props.start).toBe("continuous");
    expect(sections[1].props.headers.default).toBeUndefined();
    expect(
      resolveEffectiveHeaderFooterStoryId(docA, 1, "header", "default"),
    ).toBe(header0);

    // Give section 1 its own custom footer while leaving header linked.
    const footer1 = linkSectionHeaderFooterStory(
      docA,
      1,
      "footer",
      "default",
      { initialText: "Section 2 Footer" },
      sessionA.localOrigin,
    );

    syncPeers(docA, docB);
    expect(listDocumentSections(docB)).toHaveLength(2);

    // Delete section break on peer B: absorbs missing header from section 0,
    // keeps section 1's own footer, and prunes orphaned footer0.
    const deleted = deleteSectionBreak(
      docB,
      splitRes.terminatorBlockId,
      { pruneOrphanHeaderFooterStories: true },
      "peerB",
    );
    expect(deleted).toBe(true);

    syncPeers(docA, docB);
    const mergedSections = listDocumentSections(docA);
    expect(mergedSections).toHaveLength(1);
    expect(mergedSections[0].props.headers.default).toBe(header0);
    expect(mergedSections[0].props.footers.default).toBe(footer1);
    const storiesA = getTextDocStories(docA)!;
    expect(storiesA.has(header0)).toBe(true);
    expect(storiesA.has(footer1)).toBe(true);
    expect(storiesA.has(footer0)).toBe(false);

    // Also verify direct absorb helper matches SectionProps::absorb semantics.
    const absorbed = absorbSectionProps(
      {
        ...mergedSections[0].props,
        headers: {},
        footers: { default: footer1 },
      },
      {
        ...mergedSections[0].props,
        headers: { default: header0, first: "header:first" },
        footers: { default: footer0 },
      },
    );
    expect(absorbed.headers).toEqual({
      default: header0,
      first: "header:first",
    });
    expect(absorbed.footers).toEqual({ default: footer1 });

    sessionA.dispose();
  });

  test("configures page setup, orientation rotation, columns, borders, background, watermarks, and header/footer unlinking", () => {
    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);

    // A4 portrait -> landscape orientation swap rotates margins cleanly.
    const a4 = updateSectionPageSetup(
      ydoc,
      0,
      {
        paperSize: "A4",
        margins: { top: 40, bottom: 50, left: 60, right: 70 },
        gutter: 12,
        gutterAtTop: true,
        mirrorMargins: true,
        columns: { count: 2, space: 24, separator: true },
        valign: "center",
        lineNumbers: { countBy: 5, start: 1, distance: 12, restart: "section" },
        pageBorders: {
          top: { style: "single", width: 1.5, color: [15, 71, 97], space: 24 },
          bottom: {
            style: "single",
            width: 1.5,
            color: [15, 71, 97],
            space: 24,
          },
        },
      },
      session.localOrigin,
    );
    expect(a4.pageW).toBeCloseTo(TEXT_DOC_PAPER_SIZES.A4[0], 2);
    expect(a4.pageH).toBeCloseTo(TEXT_DOC_PAPER_SIZES.A4[1], 2);
    expect(a4.columns).toEqual({
      count: 2,
      space: 24,
      separator: true,
      widths: [],
    });
    expect(a4.valign).toBe("center");
    expect(a4.lineNumbers).toEqual({
      countBy: 5,
      start: 1,
      distance: 12,
      restart: "section",
    });
    expect(a4.pageBorders?.top?.width).toBe(1.5);

    const rotated = updateSectionPageSetup(
      ydoc,
      0,
      { landscape: true },
      session.localOrigin,
    );
    expect(rotated.landscape).toBe(true);
    expect(rotated.pageW).toBeCloseTo(TEXT_DOC_PAPER_SIZES.A4[1], 2);
    expect(rotated.pageH).toBeCloseTo(TEXT_DOC_PAPER_SIZES.A4[0], 2);
    expect(rotated.marginTop).toBe(60);
    expect(rotated.marginBottom).toBe(70);
    expect(rotated.marginLeft).toBe(50);
    expect(rotated.marginRight).toBe(40);

    const settings = toPlainObject(session.meta?.get("settings"));
    expect(settings?.mirrorMargins).toBe(true);
    expect(settings?.gutterAtTop).toBe(true);

    // Page background & No-External-Fetch internal media key enforcement.
    for (const badMedia of [
      "javascript:alert(1)",
      "https://assets.example.com/paper.png",
      "http://assets.example.com/paper.png",
      "mailto:bg@example.com",
    ]) {
      expect(() =>
        updatePageBackground(ydoc, {
          pagePicture: {
            media: badMedia,
            fillType: "stretch",
            title: "bad",
          },
        }),
      ).toThrow(/Disallowed URL scheme/);
    }

    const bg = updatePageBackground(
      ydoc,
      {
        pageColor: [245, 248, 250],
        pagePicture: {
          media: "word/media/paper.png",
          fillType: "tile",
          title: "Paper",
        },
      },
      session.localOrigin,
    );
    expect(bg.pageColor).toEqual([245, 248, 250]);
    expect(bg.pagePicture?.media).toBe("word/media/paper.png");
    expect(getPageBackground(ydoc)).toEqual(bg);

    // Watermark font sanitization.
    expect(() =>
      updateWatermark(ydoc, {
        text: "SECRET",
        font: "Arial; color:red",
      }),
    ).toThrow(/Unsafe or invalid watermark font/);

    const wm = updateWatermark(
      ydoc,
      {
        text: "CONFIDENTIAL",
        font: "'Georgia'",
        color: [180, 180, 180],
        diagonal: true,
        semitransparent: true,
      },
      session.localOrigin,
    );
    expect(wm.font).toBe("Georgia");
    expect(getWatermark(ydoc)?.text).toBe("CONFIDENTIAL");
    clearWatermark(ydoc, session.localOrigin);
    expect(getWatermark(ydoc)).toBeNull();

    // Header/footer first/even slots & unlinking.
    const firstHeader = linkSectionHeaderFooterStory(
      ydoc,
      0,
      "header",
      "first",
      { initialText: "Cover Header" },
      session.localOrigin,
    );
    const evenFooter = linkSectionHeaderFooterStory(
      ydoc,
      0,
      "footer",
      "even",
      { initialText: "Even Footer" },
      session.localOrigin,
    );
    expect(getSectionByIndex(ydoc, 0)?.props.titlePage).toBe(true);
    expect(toPlainObject(session.meta?.get("settings"))?.evenOddHeaders).toBe(
      true,
    );

    // Verify created header story conforms to yjs_seed.rs schema.
    const stories = getTextDocStories(ydoc)!;
    const headerStory = stories.get(firstHeader) as Y.Map<unknown>;
    expect(headerStory.get("kind")).toBe("header");
    const headerBlocks = headerStory.get("blocks") as Y.Map<unknown>;
    expect(headerBlocks.size).toBe(1);

    expect(unlinkSectionHeaderFooterStory(ydoc, 0, "header", "first")).toBe(
      firstHeader,
    );
    expect(stories.has(firstHeader)).toBe(false);
    expect(stories.has(evenFooter)).toBe(true);

    session.dispose();
  });

  test("interoperates with golden rich-features.yjs and complex-fidelity.yjs fixtures", () => {
    const richDoc = new Y.Doc();
    Y.applyUpdate(richDoc, loadGoldenFixtureBytes("rich-features"), "seed");

    const heading1Char = resolveEffectiveCharProps(richDoc, "Heading1");
    expect(heading1Char.resolved.font).toBe("Aptos Display");
    expect(heading1Char.resolved.size).toBe(20);
    expect(heading1Char.resolved.color).toEqual({ Rgb: [15, 71, 97] });

    const tableGrid = resolveEffectiveTableStyle(richDoc, "TableGrid");
    expect(tableGrid).not.toBeNull();
    expect(tableGrid!.parts.borders?.inside_v?.style).toBe("single");

    const richSections = listDocumentSections(richDoc);
    expect(richSections).toHaveLength(2);
    expect(richSections[0].props.headers.default).toBe("header:1");
    expect(richSections[0].props.footers.default).toBe("footer:2");
    expect(richSections[1].props.landscape).toBe(true);

    const complexDoc = new Y.Doc();
    Y.applyUpdate(
      complexDoc,
      loadGoldenFixtureBytes("complex-fidelity"),
      "seed",
    );
    const complexSections = listDocumentSections(complexDoc);
    expect(complexSections.length).toBeGreaterThanOrEqual(4);
    expect(complexSections[1].props.columns.count).toBe(2);
    expect(complexSections[1].props.columns.separator).toBe(true);
    expect(complexSections[2].props.columns.count).toBe(3);

    // Delete section break between section 0 and section 1 on complex-fidelity:
    // section 0's header:4 / footer:5 are absorbed cleanly into section 1!
    const term0 = complexSections[0].terminatorBlockId!;
    expect(deleteSectionBreak(complexDoc, term0)).toBe(true);
    const updatedComplex = listDocumentSections(complexDoc);
    expect(updatedComplex).toHaveLength(complexSections.length - 1);
    expect(updatedComplex[0].props.headers.default).toBe("header:4");
    expect(updatedComplex[0].props.footers.default).toBe("footer:5");
    expect(updatedComplex[0].props.columns.count).toBe(2);
  });
});
