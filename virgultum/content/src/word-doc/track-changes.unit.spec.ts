// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import {
  BODY_STORY_ID,
  getWordDocMeta,
  getWordDocRevisions,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  WORD_DOC_REVISION_RECONCILE_ORIGIN,
  WordDocSession,
} from "./index";
import {
  acceptAllRevisions,
  acceptRevision,
  attachRevisionUndoReconciler,
  createRevision,
  getRevisionMeta,
  isTrackChangesEnabled,
  isTrackChangesLocked,
  listRevisionOccurrences,
  listRevisions,
  projectLastSection,
  projectStoryText,
  projectStoryView,
  projectStyles,
  rejectAllRevisions,
  rejectRevision,
  setTrackChangesEnabled,
  trackedDeleteParagraphMark,
  trackedDeleteRange,
  trackedDeleteTableRow,
  trackedFormatCellProps,
  trackedFormatParagraphMark,
  trackedFormatParagraphProps,
  trackedFormatRange,
  trackedFormatRowProps,
  trackedFormatSectionProps,
  trackedFormatTableProps,
  trackedInsertInlineObject,
  trackedInsertParagraph,
  trackedInsertText,
  trackedSplitParagraph,
  type WordDocProjectedPara,
  type WordDocProjectedTable,
} from "./track-changes";

interface GoldenFixtureExpectation {
  revisionCount: number;
  revisionIds: string[];
  bodyPlainTextSha256: string;
  bodyFinalTextSha256: string;
}

const ALICE = { author: "Alice", date: "2026-12-30T10:00:00Z" };
const BOB = { author: "Bob", date: "2026-12-30T10:05:00Z" };

function sha256Hex(text: string): string {
  return createHash("sha256").update(text, "utf8").digest("hex");
}

function syncPeers(docA: Y.Doc, docB: Y.Doc): void {
  const svA = Y.encodeStateVector(docA);
  const svB = Y.encodeStateVector(docB);
  Y.applyUpdate(docA, Y.encodeStateAsUpdate(docB, svA), "sync");
  Y.applyUpdate(docB, Y.encodeStateAsUpdate(docA, svB), "sync");
}

function loadGoldenFixture(name: string): {
  bytes: Uint8Array;
  expected: GoldenFixtureExpectation;
} {
  const dir = resolve(process.cwd(), "build/fixtures/contracts/word-doc");
  const bytes = readFileSync(resolve(dir, `${name}.yjs`));
  const expected = JSON.parse(
    readFileSync(resolve(dir, `${name}.json`), "utf8"),
  ) as GoldenFixtureExpectation;
  return { bytes: new Uint8Array(bytes), expected };
}

function createSampleTable(
  ydoc: Y.Doc,
  storyId: string = BODY_STORY_ID,
): {
  tableBlockId: string;
  rowIds: [string, string];
  colIds: [string, string];
  cellStories: string[];
} {
  const stories = ydoc
    .getMap("myoxus:word-doc")
    .get("stories") as Y.Map<unknown>;
  const body = stories.get(storyId) as Y.Map<unknown>;
  const blocks = body.get("blocks") as Y.Map<unknown>;

  const tableBlockId = "tbl-1";
  const tableMap = new Y.Map<unknown>();
  tableMap.set("order", "z0");
  tableMap.set("kind", "table");

  const gridCols = new Y.Map<unknown>();
  gridCols.set("c1", { order: "a0", width: 120 });
  gridCols.set("c2", { order: "a1", width: 120 });
  tableMap.set("gridCols", gridCols);

  const rows = new Y.Map<unknown>();
  rows.set("r1", { order: "a0" });
  rows.set("r2", { order: "a1" });
  tableMap.set("rows", rows);

  const cells = new Y.Map<unknown>();
  const cellDefs = [
    { key: "r1:c1", rowId: "r1", colId: "c1", vmerge: "restart", text: "R1C1" },
    { key: "r1:c2", rowId: "r1", colId: "c2", vmerge: "none", text: "R1C2" },
    {
      key: "r2:c1",
      rowId: "r2",
      colId: "c1",
      vmerge: "continue",
      text: "R2C1",
    },
    { key: "r2:c2", rowId: "r2", colId: "c2", vmerge: "none", text: "R2C2" },
  ];

  const cellStories: string[] = [];
  for (const def of cellDefs) {
    const cellStoryId = `cell:${def.rowId}-${def.colId}`;
    cellStories.push(cellStoryId);
    const cellStory = new Y.Map<unknown>();
    cellStory.set("kind", "cell");
    const cBlocks = new Y.Map<unknown>();
    const p = new Y.Map<unknown>();
    p.set("order", "a0");
    p.set("kind", "para");
    p.set("text", new Y.Text(def.text));
    cBlocks.set(`p-${def.rowId}-${def.colId}`, p);
    cellStory.set("blocks", cBlocks);
    stories.set(cellStoryId, cellStory);

    cells.set(def.key, {
      rowId: def.rowId,
      startColId: def.colId,
      endColId: def.colId,
      vmerge: def.vmerge,
      storyId: cellStoryId,
    });
  }

  tableMap.set("cells", cells);
  blocks.set(tableBlockId, tableMap);

  return {
    tableBlockId,
    rowIds: ["r1", "r2"],
    colIds: ["c1", "c2"],
    cellStories,
  };
}

describe("Track Changes: golden .yjs revision interop & 4 markup views", () => {
  test("projects rich-features.yjs across all 4 markup modes and accepts/rejects cleanly", () => {
    const { bytes, expected } = loadGoldenFixture("rich-features");

    // 1. Inspect & verify all 4 markup projections on golden rich-features.yjs
    const ydoc = new Y.Doc();
    Y.applyUpdate(ydoc, bytes, "seed");

    expect(
      listRevisions(ydoc)
        .map((r) => r.revId)
        .sort(),
    ).toEqual([...expected.revisionIds].sort());
    const occs = listRevisionOccurrences(ydoc);
    expect(
      occs.some((o) => o.targetKind === "run" && o.kind === "insert"),
    ).toBe(true);
    expect(
      occs.some((o) => o.targetKind === "run" && o.kind === "delete"),
    ).toBe(true);
    expect(
      occs.some((o) => o.targetKind === "run" && o.kind === "format"),
    ).toBe(true);
    expect(occs.some((o) => o.targetKind === "paraMark")).toBe(true);
    expect(occs.some((o) => o.targetKind === "paraProps")).toBe(true);
    expect(
      occs.some((o) => o.targetKind === "row" && o.kind === "delete"),
    ).toBe(true);

    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "all"))).toBe(
      expected.bodyPlainTextSha256,
    );
    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "none"))).toBe(
      expected.bodyFinalTextSha256,
    );
    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "simple"))).toBe(
      expected.bodyFinalTextSha256,
    );

    const allBlocks = projectStoryView(ydoc, BODY_STORY_ID, "all");
    const simpleBlocks = projectStoryView(ydoc, BODY_STORY_ID, "simple");
    const noneBlocks = projectStoryView(ydoc, BODY_STORY_ID, "none");
    const originalBlocks = projectStoryView(ydoc, BODY_STORY_ID, "original");

    const allP1 = allBlocks[0] as WordDocProjectedPara;
    const simpleP1 = simpleBlocks[0] as WordDocProjectedPara;
    const noneP1 = noneBlocks[0] as WordDocProjectedPara;
    const origP1 = originalBlocks[0] as WordDocProjectedPara;

    expect(allP1.hasRevisionBar).toBe(true);
    expect(simpleP1.hasRevisionBar).toBe(true);
    expect(noneP1.hasRevisionBar).toBe(false);
    expect(origP1.hasRevisionBar).toBe(false);

    // Original restores old para alignment ("center") and run formatting ("italic: false")
    expect(noneP1.props?.align).toBe("left");
    expect(origP1.props?.align).toBe("center");
    const origFormattedRun = origP1.runs.find(
      (r) => typeof r.insert === "string" && r.insert.includes("Formatted"),
    );
    expect(origFormattedRun?.props?.italic).toBe(false);
    // Original hides inserted text while showing deleted text ("Deleted ") and deleted table row ("AfterNested")
    expect(origP1.text).toContain("Deleted ");
    expect(projectStoryText(ydoc, BODY_STORY_ID, "original")).toContain(
      "AfterNested",
    );

    // 2. Accept all converges "all" view to bodyFinalTextSha256
    const acceptDoc = new Y.Doc();
    Y.applyUpdate(acceptDoc, bytes, "seed");
    const accRes = acceptAllRevisions(acceptDoc);
    expect(accRes.changed).toBe(true);
    expect(listRevisions(acceptDoc)).toHaveLength(0);
    expect(listRevisionOccurrences(acceptDoc)).toHaveLength(0);
    expect(sha256Hex(projectStoryText(acceptDoc, BODY_STORY_ID, "all"))).toBe(
      expected.bodyFinalTextSha256,
    );

    // 3. Reject all converges "all" view to original text and restores old props
    const rejectDoc = new Y.Doc();
    Y.applyUpdate(rejectDoc, bytes, "seed");
    const expectedOrigText = projectStoryText(
      rejectDoc,
      BODY_STORY_ID,
      "original",
    );
    const rejRes = rejectAllRevisions(rejectDoc);
    expect(rejRes.changed).toBe(true);
    expect(listRevisions(rejectDoc)).toHaveLength(0);
    expect(listRevisionOccurrences(rejectDoc)).toHaveLength(0);
    expect(projectStoryText(rejectDoc, BODY_STORY_ID, "all")).toBe(
      expectedOrigText,
    );
    const rejP1 = projectStoryView(
      rejectDoc,
      BODY_STORY_ID,
      "all",
    )[0] as WordDocProjectedPara;
    expect(rejP1.props?.align).toBe("center");
  });

  test("decodes complex-fidelity.yjs revisions & accepts cleanly", () => {
    const { bytes, expected } = loadGoldenFixture("complex-fidelity");
    const ydoc = new Y.Doc();
    Y.applyUpdate(ydoc, bytes, "seed");

    expect(
      listRevisions(ydoc)
        .map((r) => r.revId)
        .sort(),
    ).toEqual([...expected.revisionIds].sort());
    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "all"))).toBe(
      expected.bodyPlainTextSha256,
    );
    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "none"))).toBe(
      expected.bodyFinalTextSha256,
    );

    acceptAllRevisions(ydoc);
    expect(listRevisions(ydoc)).toHaveLength(0);
    expect(sha256Hex(projectStoryText(ydoc, BODY_STORY_ID, "all"))).toBe(
      expected.bodyFinalTextSha256,
    );
  });
});

describe("Track Changes: coexisting revIns+revDel, earliest old props, marks, rows & sections", () => {
  test("handles coexisting revIns+revDel across 4 markup views and independent Accept/Reject", () => {
    const makeCoexistingDoc = () => {
      const ydoc = new Y.Doc();
      const session = new WordDocSession(ydoc);
      const blockId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
      insertTextInParagraph(ydoc, BODY_STORY_ID, blockId, 0, "Keep  end");
      setTrackChangesEnabled(ydoc, true);

      // Peer A inserts "draft" at offset 5
      const ins = trackedInsertText(
        ydoc,
        BODY_STORY_ID,
        blockId,
        5,
        "draft",
        { bold: true },
        ALICE,
      );
      // Peer B deletes "draft" (coexisting revIns + revDel)
      const del = trackedDeleteRange(ydoc, BODY_STORY_ID, blockId, 5, 5, BOB);

      // Verify untracked insert right after a deleted run does not inherit `del`
      trackedInsertText(
        ydoc,
        BODY_STORY_ID,
        blockId,
        10,
        "!",
        undefined,
        ALICE,
        { trackChanges: false },
      );

      session.dispose();
      return {
        ydoc,
        blockId,
        revIns: ins.revId!,
        revDel: del.revId!,
      };
    };

    // Projections across all 4 modes
    {
      const { ydoc } = makeCoexistingDoc();
      expect(projectStoryText(ydoc, BODY_STORY_ID, "all")).toBe(
        "Keep draft! end",
      );
      expect(projectStoryText(ydoc, BODY_STORY_ID, "simple")).toBe(
        "Keep ! end",
      );
      expect(projectStoryText(ydoc, BODY_STORY_ID, "none")).toBe("Keep ! end");
      expect(projectStoryText(ydoc, BODY_STORY_ID, "original")).toBe(
        "Keep ! end",
      );

      const allPara = projectStoryView(
        ydoc,
        BODY_STORY_ID,
        "all",
      )[0] as WordDocProjectedPara;
      const coRun = allPara.runs.find((r) => r.insert === "draft");
      expect(coRun?.insRev?.revId).toBeDefined();
      expect(coRun?.delRev?.revId).toBeDefined();
    }

    // 1. Accept Insert only -> strips `ins`, keeps `del`
    {
      const { ydoc, revIns, revDel } = makeCoexistingDoc();
      acceptRevision(ydoc, revIns);
      expect(getRevisionMeta(ydoc, revIns)).toBeUndefined();
      expect(getRevisionMeta(ydoc, revDel)).toBeDefined();
      expect(projectStoryText(ydoc, BODY_STORY_ID, "all")).toBe(
        "Keep draft! end",
      );
      expect(projectStoryText(ydoc, BODY_STORY_ID, "original")).toBe(
        "Keep draft! end",
      );
      expect(projectStoryText(ydoc, BODY_STORY_ID, "none")).toBe("Keep ! end");
    }

    // 2. Reject Delete only -> strips `del`, keeps `ins`
    {
      const { ydoc, revIns, revDel } = makeCoexistingDoc();
      rejectRevision(ydoc, revDel);
      expect(getRevisionMeta(ydoc, revDel)).toBeUndefined();
      expect(getRevisionMeta(ydoc, revIns)).toBeDefined();
      expect(projectStoryText(ydoc, BODY_STORY_ID, "none")).toBe(
        "Keep draft! end",
      );
      expect(projectStoryText(ydoc, BODY_STORY_ID, "original")).toBe(
        "Keep ! end",
      );
    }

    // 3. Accept Delete -> removes range physically even though `ins` was present
    {
      const { ydoc, revIns, revDel } = makeCoexistingDoc();
      acceptRevision(ydoc, revDel);
      expect(getRevisionMeta(ydoc, revDel)).toBeUndefined();
      expect(getRevisionMeta(ydoc, revIns)).toBeUndefined();
      expect(projectStoryText(ydoc, BODY_STORY_ID, "all")).toBe("Keep ! end");
    }

    // 4. Reject Insert -> removes range physically even though `del` was present
    {
      const { ydoc, revIns, revDel } = makeCoexistingDoc();
      rejectRevision(ydoc, revIns);
      expect(getRevisionMeta(ydoc, revIns)).toBeUndefined();
      expect(getRevisionMeta(ydoc, revDel)).toBeUndefined();
      expect(projectStoryText(ydoc, BODY_STORY_ID, "all")).toBe("Keep ! end");
    }
  });

  test("preserves earliest unaccepted `old` props across consecutive format edits on runs, paras, sections & tables", () => {
    const ydoc = new Y.Doc();
    const session = new WordDocSession(ydoc);
    const blockId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    insertTextInParagraph(ydoc, BODY_STORY_ID, blockId, 0, "Hello World", {
      bold: false,
    });
    setTrackChangesEnabled(ydoc, true);

    // Format edit 1: make "Hello World" bold (old: { bold: false })
    const fmt1 = trackedFormatRange(
      ydoc,
      BODY_STORY_ID,
      blockId,
      0,
      11,
      { bold: true },
      ALICE,
    );
    // Format edit 2: make "World" (6..11) italic & red BEFORE fmt1 is accepted/rejected
    const fmt2 = trackedFormatRange(
      ydoc,
      BODY_STORY_ID,
      blockId,
      6,
      5,
      { italic: true, color: { type: "rgb", value: [255, 0, 0] } },
      BOB,
    );

    const runsAll = (
      projectStoryView(ydoc, BODY_STORY_ID, "all")[0] as WordDocProjectedPara
    ).runs;
    const helloRun = runsAll.find((r) => r.insert === "Hello ");
    const worldRun = runsAll.find((r) => r.insert === "World");
    expect(helloRun?.fmtChange?.rev).toBe(fmt1.revId);
    expect(helloRun?.fmtChange?.old).toEqual({ bold: false });
    expect(worldRun?.fmtChange?.rev).toBe(fmt2.revId);
    // Must still be the earliest unaccepted baseline `{ bold: false }`, NOT `{ bold: true }`!
    expect(worldRun?.fmtChange?.old).toEqual({ bold: false });

    // Original view shows earliest props on both sub-runs
    const runsOrig = (
      projectStoryView(
        ydoc,
        BODY_STORY_ID,
        "original",
      )[0] as WordDocProjectedPara
    ).runs;
    expect(runsOrig[0].props).toEqual({ bold: false });
    expect(runsOrig[1].props).toEqual({ bold: false });

    // Rejecting fmt2 restores `{ bold: false }` on "World" and clears italic & color
    rejectRevision(ydoc, fmt2.revId!);
    const afterRej = (
      projectStoryView(ydoc, BODY_STORY_ID, "all")[0] as WordDocProjectedPara
    ).runs;
    const worldAfter = afterRej.find((r) => r.insert === "World");
    expect(worldAfter?.props).toEqual({ bold: false });
    expect(worldAfter?.fmtChange).toBeUndefined();

    // Paragraph, mark & section earliest old props
    trackedFormatParagraphProps(
      ydoc,
      BODY_STORY_ID,
      blockId,
      { align: "center", numbering: { num: 1, level: 0 } },
      ALICE,
      { numChangeOriginal: "1." },
    );
    const paraFmt2 = trackedFormatParagraphProps(
      ydoc,
      BODY_STORY_ID,
      blockId,
      { align: "right" },
      BOB,
    );
    const pAll = projectStoryView(
      ydoc,
      BODY_STORY_ID,
      "all",
    )[0] as WordDocProjectedPara;
    expect(pAll.props?.fmtChange?.old).toEqual({});
    expect(pAll.props?.numChange?.original).toBe("1.");

    rejectRevision(ydoc, paraFmt2.revId!);
    const pAfterRej = projectStoryView(
      ydoc,
      BODY_STORY_ID,
      "all",
    )[0] as WordDocProjectedPara;
    expect(pAfterRej.props?.align).toBeUndefined();
    expect(pAfterRej.props?.numbering).toBeUndefined();

    trackedFormatSectionProps(
      ydoc,
      { kind: "lastSection" },
      { pageW: 595 },
      ALICE,
    );
    const secFmt2 = trackedFormatSectionProps(
      ydoc,
      { kind: "lastSection" },
      { landscape: true },
      BOB,
    );
    expect(projectLastSection(ydoc, "original")?.pageW).toBeUndefined();
    rejectRevision(ydoc, secFmt2.revId!);
    expect(projectLastSection(ydoc, "all")?.landscape).toBeUndefined();
    expect(projectLastSection(ydoc, "all")?.pageW).toBeUndefined();

    trackedFormatParagraphMark(
      ydoc,
      BODY_STORY_ID,
      blockId,
      { bold: true },
      ALICE,
    );
    const markFmt2 = trackedFormatParagraphMark(
      ydoc,
      BODY_STORY_ID,
      blockId,
      { italic: true },
      BOB,
    );
    rejectRevision(ydoc, markFmt2.revId!);
    expect(
      (projectStoryView(ydoc, BODY_STORY_ID, "all")[0] as WordDocProjectedPara)
        .mark,
    ).toBeUndefined();

    // Style paraChange / chrChange projection & reject
    const meta = getWordDocMeta(ydoc)!;
    meta.set("styles", {
      styles: [
        {
          id: "CustomQuote",
          name: "Custom Quote",
          para: { align: "right" },
          chr: { italic: true },
          paraChange: { rev: "rev-st-p", old: { align: "left" } },
          chrChange: { rev: "rev-st-c", old: { italic: false } },
        },
      ],
    });
    const origStyles = projectStyles(ydoc, "original") as {
      styles: Array<{
        para?: { align?: string };
        chr?: { italic?: boolean };
        paraChange?: unknown;
      }>;
    };
    expect(origStyles.styles[0].para).toEqual({ align: "left" });
    expect(origStyles.styles[0].chr).toEqual({ italic: false });
    expect(origStyles.styles[0].paraChange).toBeUndefined();
    rejectRevision(ydoc, "rev-st-p");
    rejectRevision(ydoc, "rev-st-c");
    const afterRejStyles = projectStyles(ydoc, "all") as {
      styles: Array<{ para?: { align?: string }; chr?: { italic?: boolean } }>;
    };
    expect(afterRejStyles.styles[0].para).toEqual({ align: "left" });
    expect(afterRejStyles.styles[0].chr).toEqual({ italic: false });

    session.dispose();
  });

  test("handles Paragraph::mark ins/del merges, row deletions with vmerge promotion, and protection lock", () => {
    const ydoc = new Y.Doc();
    const session = new WordDocSession(ydoc);
    const p0Id = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    insertTextInParagraph(ydoc, BODY_STORY_ID, p0Id, 0, "FirstSecond");
    setTrackChangesEnabled(ydoc, true);

    // Tracked split creates mark.ins on left paragraph
    const split = trackedSplitParagraph(ydoc, BODY_STORY_ID, p0Id, 5, ALICE);
    expect(projectStoryView(ydoc, BODY_STORY_ID, "all")).toHaveLength(2);
    // In "original" view, inserted paragraph break collapses back into one paragraph
    const origMerged = projectStoryView(ydoc, BODY_STORY_ID, "original");
    expect(origMerged).toHaveLength(1);
    expect((origMerged[0] as WordDocProjectedPara).text).toBe("FirstSecond");

    // Mark p0's paragraph mark deleted too (coexisting mark.ins + mark.del)
    const delMark = trackedDeleteParagraphMark(ydoc, BODY_STORY_ID, p0Id, BOB);
    // In "none" and "simple", deleted paragraph mark merges paragraphs
    expect(projectStoryView(ydoc, BODY_STORY_ID, "none")).toHaveLength(1);
    const simpleMerged = projectStoryView(ydoc, BODY_STORY_ID, "simple");
    expect(simpleMerged).toHaveLength(1);
    expect(simpleMerged[0].hasRevisionBar).toBe(true);

    // Put italic on p1's mark and accept p0's mark deletion -> p0 merges with p1 and adopts p1's mark
    trackedFormatParagraphMark(
      ydoc,
      BODY_STORY_ID,
      split.rightBlockId,
      { italic: true },
      ALICE,
      { trackChanges: false },
    );
    acceptRevision(ydoc, delMark.revId!);
    const afterAcceptMark = listOrderedStoryBlocks(ydoc, BODY_STORY_ID);
    expect(afterAcceptMark).toHaveLength(1);
    expect(
      (
        afterAcceptMark[0] as {
          mark?: { italic?: boolean; ins?: string; del?: string };
        }
      ).mark,
    ).toEqual({
      italic: true,
    });

    // Table row deletion + inline object pruning + vmerge promotion
    const tbl = createSampleTable(ydoc);
    const eqRes = trackedInsertInlineObject(
      ydoc,
      tbl.cellStories[0],
      "p-r1-c1",
      0,
      { type: "equation", linear: "a+b" },
      ALICE,
    );
    expect(session.objects?.has(eqRes.objId)).toBe(true);

    trackedFormatTableProps(
      ydoc,
      BODY_STORY_ID,
      tbl.tableBlockId,
      { fixed: true },
      ALICE,
    );
    trackedFormatRowProps(
      ydoc,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r2",
      { cantSplit: true },
      ALICE,
    );
    trackedFormatCellProps(
      ydoc,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r2:c2",
      { shading: [240, 240, 240] },
      ALICE,
    );

    const rowDel = trackedDeleteTableRow(
      ydoc,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r1",
      BOB,
    );

    // "all" shows both rows; "none"/"simple" hides r1 and promotes r2:c1 vmerge from "continue" -> "restart"
    const tblAll = projectStoryView(
      ydoc,
      BODY_STORY_ID,
      "all",
    )[1] as WordDocProjectedTable;
    expect(tblAll.rows).toHaveLength(2);
    expect(tblAll.rows[0].deletedRev?.revId).toBe(rowDel.revId);

    const tblNone = projectStoryView(
      ydoc,
      BODY_STORY_ID,
      "none",
    )[1] as WordDocProjectedTable;
    expect(tblNone.rows).toHaveLength(1);
    expect(tblNone.rows[0].rowId).toBe("r2");
    expect(tblNone.rows[0].cells[0].vmerge).toBe("restart");

    // TrackedChanges protection blocks disabling or accepting revisions
    const meta = getWordDocMeta(ydoc)!;
    const settings = (meta.get("settings") as Record<string, unknown>) ?? {};
    meta.set("settings", { ...settings, protection: "trackedChanges" });
    expect(isTrackChangesLocked(ydoc)).toBe(true);
    expect(() => setTrackChangesEnabled(ydoc, false)).toThrow();
    expect(() => acceptRevision(ydoc, rowDel.revId!)).toThrow();
    meta.set("settings", { ...settings, protection: undefined });

    // Accept row deletion removes r1, its cell stories, and its orphaned inline object
    acceptRevision(ydoc, rowDel.revId!);
    expect(session.objects?.has(eqRes.objId)).toBe(false);
    const storiesMap = session.stories!;
    expect(storiesMap.has("cell:r1-c1")).toBe(false);
    expect(storiesMap.has("cell:r1-c2")).toBe(false);
    expect(storiesMap.has("cell:r2-c1")).toBe(true);

    session.dispose();
  });
});

describe("Track Changes: Y.UndoManager exclusion & remote Accept/Reject Undo reconciliation", () => {
  test("keeps revisions outside Y.UndoManager and never resurrects accepted deletions or rejected insertions on Undo/Redo", () => {
    const docA = new Y.Doc();
    docA.clientID = 101;
    const docB = new Y.Doc();
    docB.clientID = 202;

    const sessionA = new WordDocSession(docA, undefined, {
      captureTimeoutMs: 0,
    });
    const sessionB = new WordDocSession(docB, undefined, {
      captureTimeoutMs: 0,
      ensureRoot: false,
    });
    const detachA = attachRevisionUndoReconciler(docA, sessionA.undoController);

    const p0Id = sessionA.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    const p1 = insertParagraph(docA, BODY_STORY_ID, {
      text: "Base Keep",
      origin: "seed",
    });
    setTrackChangesEnabled(docA, true, { origin: "seed" });
    syncPeers(docA, docB);
    sessionA.undoController.clear();

    // 1. Peer A performs an unrelated edit on p0, then a tracked insertion on p1
    trackedInsertText(
      docA,
      BODY_STORY_ID,
      p0Id,
      0,
      "Unrelated ",
      undefined,
      ALICE,
    );
    sessionA.stopUndoCapturing();
    const p1Ins = trackedInsertText(
      docA,
      BODY_STORY_ID,
      p1.blockId,
      9,
      " Draft",
      undefined,
      ALICE,
    );
    sessionA.stopUndoCapturing();
    syncPeers(docA, docB);

    // Local undo on p1 does NOT remove `revisions[p1Ins.revId]` (outside UndoManager scope)
    expect(sessionA.undo()).toBe(true);
    expect(getRevisionMeta(docA, p1Ins.revId!)).toBeDefined();
    expect(sessionA.redo()).toBe(true);
    expect(projectStoryText(docA, BODY_STORY_ID, "all")).toContain(
      "Base Keep Draft",
    );
    syncPeers(docA, docB);

    // 2. Peer B marks " Draft" as deleted and ACCEPTS the deletion remotely
    const p1Del = trackedDeleteRange(
      docB,
      BODY_STORY_ID,
      p1.blockId,
      9,
      6,
      BOB,
    );
    acceptRevision(docB, p1Del.revId!);
    expect(projectStoryText(docB, BODY_STORY_ID, "all")).toBe(
      "Unrelated \nBase Keep",
    );

    // Sync Peer B's acceptance to Peer A -> reconciles Peer A's Undo/Redo stacks!
    syncPeers(docA, docB);
    expect(getWordDocRevisions(docA)?.has(p1Ins.revId!)).toBe(false);
    expect(getWordDocRevisions(docA)?.has(p1Del.revId!)).toBe(false);

    // Peer A calls Undo + Redo: only "Unrelated " on p0 is undone/redone;
    // " Draft" is NEVER resurrected!
    expect(sessionA.undo()).toBe(true);
    expect(projectStoryText(docA, BODY_STORY_ID, "all")).toBe("Base Keep");
    expect(sessionA.undo()).toBe(false);
    expect(sessionA.redo()).toBe(true);
    expect(projectStoryText(docA, BODY_STORY_ID, "all")).toBe(
      "Unrelated \nBase Keep",
    );

    // 3. Peer A marks " Keep" as deleted (Track Changes ON), then Peer B accepts it remotely
    sessionA.stopUndoCapturing();
    const delKeep = trackedDeleteRange(
      docA,
      BODY_STORY_ID,
      p1.blockId,
      4,
      5,
      ALICE,
    );
    syncPeers(docA, docB);
    acceptRevision(docB, delKeep.revId!);
    syncPeers(docA, docB);

    // Undo/Redo on Peer A cannot resurrect " Keep" or dangling delKeep revId
    while (sessionA.undo()) {
      expect(projectStoryText(docA, BODY_STORY_ID, "all")).not.toContain(
        " Keep",
      );
      expect(listRevisionOccurrences(docA, delKeep.revId!)).toHaveLength(0);
    }
    while (sessionA.redo()) {
      expect(projectStoryText(docA, BODY_STORY_ID, "all")).not.toContain(
        " Keep",
      );
      expect(listRevisionOccurrences(docA, delKeep.revId!)).toHaveLength(0);
    }

    // 4. Peer A formats "Base" (`fmtChange`), then Peer B accepts `revFmt` remotely
    sessionA.stopUndoCapturing();
    const fmtBase = trackedFormatRange(
      docA,
      BODY_STORY_ID,
      p1.blockId,
      0,
      4,
      { bold: true },
      ALICE,
    );
    syncPeers(docA, docB);
    acceptRevision(docB, fmtBase.revId!);
    syncPeers(docA, docB);
    expect(sessionA.canUndo()).toBe(true);
    while (sessionA.undo()) {
      expect(listRevisionOccurrences(docA, fmtBase.revId!)).toHaveLength(0);
    }

    // 5. Peer A edits inside a table row, then Peer B deletes & accepts that row remotely
    const tbl = createSampleTable(docA);
    syncPeers(docA, docB);
    sessionA.undoController.clear();
    trackedInsertText(
      docA,
      tbl.cellStories[0],
      "p-r1-c1",
      4,
      "-edit",
      undefined,
      ALICE,
    );
    syncPeers(docA, docB);
    const rowDel = trackedDeleteTableRow(
      docB,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r1",
      BOB,
    );
    acceptRevision(docB, rowDel.revId!);
    syncPeers(docA, docB);
    expect(sessionA.canUndo()).toBe(false);
    expect(sessionA.canRedo()).toBe(false);
    expect(sessionA.stories?.has(tbl.cellStories[0])).toBe(false);

    // 6. Local accept with WORD_DOC_REVISION_RECONCILE_ORIGIN + explicit undo target
    const localIns = trackedInsertText(
      docA,
      BODY_STORY_ID,
      p1.blockId,
      0,
      "Local ",
      undefined,
      ALICE,
    );
    expect(isTrackChangesEnabled(docA)).toBe(true);
    expect(sessionA.canUndo()).toBe(true);
    rejectRevision(docA, localIns.revId!, {
      origin: WORD_DOC_REVISION_RECONCILE_ORIGIN,
      undo: sessionA.undoController,
    });
    expect(sessionA.canUndo()).toBe(false);
    expect(sessionA.redo()).toBe(false);
    expect(projectStoryText(docA, BODY_STORY_ID, "all")).not.toContain(
      "Local ",
    );

    // 7. Single-occurrence reconciliation of a multi-occurrence revision (revId stays in revisions)
    const multiDocA = new Y.Doc();
    multiDocA.clientID = 301;
    const multiDocB = new Y.Doc();
    multiDocB.clientID = 302;
    const multiSessionA = new WordDocSession(multiDocA, undefined, {
      captureTimeoutMs: 0,
    });
    const multiSessionB = new WordDocSession(multiDocB, undefined, {
      captureTimeoutMs: 0,
      ensureRoot: false,
    });
    const detachMultiA = attachRevisionUndoReconciler(
      multiDocA,
      multiSessionA.undoController,
    );

    const mp0 = multiSessionA.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    const mp1 = insertParagraph(multiDocA, BODY_STORY_ID, {
      text: "Second",
      origin: "seed",
    }).blockId;
    const mp2 = insertParagraph(multiDocA, BODY_STORY_ID, {
      text: "KeepUndo",
      origin: "seed",
    }).blockId;
    setTrackChangesEnabled(multiDocA, true, { origin: "seed" });
    syncPeers(multiDocA, multiDocB);
    multiSessionA.undoController.clear();

    const sharedRevId = createRevision(multiDocA, "insert", ALICE, "seed");
    trackedInsertText(
      multiDocA,
      BODY_STORY_ID,
      mp0,
      0,
      "One ",
      undefined,
      ALICE,
      {
        revId: sharedRevId,
      },
    );
    multiSessionA.stopUndoCapturing();
    trackedInsertText(
      multiDocA,
      BODY_STORY_ID,
      mp1,
      0,
      "Two ",
      undefined,
      ALICE,
      {
        revId: sharedRevId,
      },
    );
    multiSessionA.stopUndoCapturing();
    trackedInsertText(
      multiDocA,
      BODY_STORY_ID,
      mp2,
      0,
      "Free ",
      undefined,
      ALICE,
    );
    multiSessionA.stopUndoCapturing();
    syncPeers(multiDocA, multiDocB);

    // Remote tracked edit from Peer B on mp2 must NOT prune Peer A's local Undo on mp2
    trackedInsertText(
      multiDocB,
      BODY_STORY_ID,
      mp2,
      5,
      "PeerB ",
      undefined,
      BOB,
    );
    syncPeers(multiDocA, multiDocB);
    expect(multiSessionA.undo()).toBe(true); // undoes mp2 "Free "
    expect(projectStoryText(multiDocA, BODY_STORY_ID, "all")).toContain(
      "PeerB ",
    );
    expect(multiSessionA.redo()).toBe(true);

    // Peer B accepts ONLY the occurrence on mp0 (revisions[sharedRevId] stays active for mp1)
    multiDocB.transact(() => {
      const stories = multiDocB
        .getMap("myoxus:word-doc")
        .get("stories") as Y.Map<unknown>;
      const blocks = (stories.get(BODY_STORY_ID) as Y.Map<unknown>).get(
        "blocks",
      ) as Y.Map<unknown>;
      const ytext0 = (blocks.get(mp0) as Y.Map<unknown>).get("text") as Y.Text;
      ytext0.format(0, 4, { ins: null });
    }, WORD_DOC_REVISION_RECONCILE_ORIGIN);
    syncPeers(multiDocA, multiDocB);

    expect(getWordDocRevisions(multiDocA)?.has(sharedRevId)).toBe(true);
    // Undo stack on mp0 was pruned by Y.Text delta detection, while mp2 and mp1 remain intact
    expect(multiSessionA.undo()).toBe(true); // undoes mp2 "Free "
    expect(multiSessionA.undo()).toBe(true); // undoes mp1 "Two "
    expect(multiSessionA.undo()).toBe(false); // mp0 was reconciled & pruned
    expect(projectStoryText(multiDocA, BODY_STORY_ID, "all")).toContain("One ");

    detachMultiA();
    multiSessionA.dispose();
    multiSessionB.dispose();

    detachA();
    sessionA.dispose();
    sessionB.dispose();
  });

  test("enforces settings.protection=trackedChanges on tracked* edits, rejects para.props ins/del, prunes orphan revisions on collapseOwnInsert, merges mark.del section, and reconciles stack-cleared + rows/cells", () => {
    // 1. respectProtection enforcement on tracked* edits
    const protDoc = new Y.Doc();
    const protSession = new WordDocSession(protDoc);
    const p0Id = protSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    insertTextInParagraph(protDoc, BODY_STORY_ID, p0Id, 0, "Base");
    const protMeta = getWordDocMeta(protDoc)!;
    protMeta.set("settings", {
      trackChanges: false,
      protection: "trackedChanges",
    });
    expect(isTrackChangesEnabled(protDoc)).toBe(false);
    expect(isTrackChangesLocked(protDoc)).toBe(true);

    // Forces tracking ON even when settings.trackChanges === false
    const forcedIns = trackedInsertText(
      protDoc,
      BODY_STORY_ID,
      p0Id,
      4,
      "!",
      undefined,
      ALICE,
    );
    expect(forcedIns.revId).toBeTruthy();
    const forcedPara = trackedInsertParagraph(protDoc, BODY_STORY_ID, ALICE, {
      afterBlockId: p0Id,
    });
    expect(forcedPara.revId).toBeTruthy();

    // Refuses untracked edits / physical deletions when trackChanges: false
    expect(() =>
      trackedInsertText(
        protDoc,
        BODY_STORY_ID,
        p0Id,
        0,
        "X",
        undefined,
        ALICE,
        {
          trackChanges: false,
        },
      ),
    ).toThrow(/protection/i);
    expect(() =>
      trackedDeleteRange(protDoc, BODY_STORY_ID, p0Id, 0, 2, ALICE, {
        trackChanges: false,
      }),
    ).toThrow(/protection/i);
    expect(projectStoryText(protDoc, BODY_STORY_ID, "all")).toBe("Base!");

    // Explicit respectProtection: false bypasses the lock
    const bypassedDel = trackedDeleteRange(
      protDoc,
      BODY_STORY_ID,
      p0Id,
      0,
      1,
      ALICE,
      { trackChanges: false, respectProtection: false },
    );
    expect(bypassedDel.deletedPhysically).toBe(true);
    expect(projectStoryText(protDoc, BODY_STORY_ID, "all")).toBe("ase!");
    protSession.dispose();

    // 2. rejectRevision / rejectAllRevisions on para.props.ins and para.props.del
    const propsDoc = new Y.Doc();
    const propsSession = new WordDocSession(propsDoc);
    const propsP1 = propsSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    const propsP2 = insertParagraph(propsDoc, BODY_STORY_ID, {
      afterBlockId: propsP1,
    }).blockId;
    const storiesMap = propsSession.stories!;
    const bodyBlocks = (storiesMap.get(BODY_STORY_ID) as Y.Map<unknown>).get(
      "blocks",
    ) as Y.Map<unknown>;
    const rawPropsP1 = bodyBlocks.get(propsP1) as Y.Map<unknown>;
    const rawPropsP2 = bodyBlocks.get(propsP2) as Y.Map<unknown>;
    const revs = getWordDocRevisions(propsDoc)!;
    revs.set("rev-p-ins", {
      kind: "insert",
      author: "Alice",
      date: "2026-12-30T10:00:00Z",
    });
    revs.set("rev-p-del", {
      kind: "delete",
      author: "Bob",
      date: "2026-12-30T10:05:00Z",
    });
    rawPropsP1.set("props", { ins: "rev-p-ins", align: "center" });
    rawPropsP2.set("props", { del: "rev-p-del" });

    expect(
      listRevisionOccurrences(propsDoc, "rev-p-ins").map((o) => o.targetKind),
    ).toEqual(["paraProps"]);
    const rejIns = rejectRevision(propsDoc, "rev-p-ins");
    expect(rejIns.changed).toBe(true);
    expect(rejIns.removedRevIds).toContain("rev-p-ins");
    expect(rawPropsP1.get("props")).toEqual({ align: "center" });
    expect(revs.has("rev-p-ins")).toBe(false);

    const rejAll = rejectAllRevisions(propsDoc);
    expect(rejAll.changed).toBe(true);
    expect(rejAll.removedRevIds).toContain("rev-p-del");
    expect(rawPropsP2.get("props")).toBeUndefined();
    expect(revs.has("rev-p-del")).toBe(false);
    propsSession.dispose();

    // 3. collapseOwnInsert prunes orphan revisions (and preserves non-orphan revisions)
    const collapseDoc = new Y.Doc();
    const collapseSession = new WordDocSession(collapseDoc);
    const cp0 = collapseSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    setTrackChangesEnabled(collapseDoc, true);
    const singleOwnIns = trackedInsertText(
      collapseDoc,
      BODY_STORY_ID,
      cp0,
      0,
      "Solo",
      undefined,
      ALICE,
    );
    expect(getWordDocRevisions(collapseDoc)?.has(singleOwnIns.revId!)).toBe(
      true,
    );
    const collapsed = trackedDeleteRange(
      collapseDoc,
      BODY_STORY_ID,
      cp0,
      0,
      4,
      ALICE,
      { collapseOwnInsert: true },
    );
    expect(collapsed.deletedPhysically).toBe(true);
    expect(getWordDocRevisions(collapseDoc)?.has(singleOwnIns.revId!)).toBe(
      false,
    );
    expect(listRevisions(collapseDoc)).toHaveLength(0);

    // Partial collapse keeps revId when another slice still references it
    const sharedOwnIns = trackedInsertText(
      collapseDoc,
      BODY_STORY_ID,
      cp0,
      0,
      "KeepDrop",
      undefined,
      ALICE,
    );
    trackedDeleteRange(collapseDoc, BODY_STORY_ID, cp0, 4, 4, ALICE, {
      collapseOwnInsert: true,
    });
    expect(projectStoryText(collapseDoc, BODY_STORY_ID, "all")).toBe("Keep");
    expect(getWordDocRevisions(collapseDoc)?.has(sharedOwnIns.revId!)).toBe(
      true,
    );
    collapseSession.dispose();

    // 4. mark.del merging into a paragraph with section keeps surviving nextProjected.section
    const secDoc = new Y.Doc();
    const secSession = new WordDocSession(secDoc);
    const sp1 = secSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    const sp2 = insertParagraph(secDoc, BODY_STORY_ID, {
      afterBlockId: sp1,
    }).blockId;
    const sp3 = insertParagraph(secDoc, BODY_STORY_ID, {
      afterBlockId: sp2,
    }).blockId;
    insertTextInParagraph(secDoc, BODY_STORY_ID, sp1, 0, "One");
    insertTextInParagraph(secDoc, BODY_STORY_ID, sp2, 0, "Two");
    insertTextInParagraph(secDoc, BODY_STORY_ID, sp3, 0, "Three");
    const secBlocks = (
      secSession.stories!.get(BODY_STORY_ID) as Y.Map<unknown>
    ).get("blocks") as Y.Map<unknown>;
    (secBlocks.get(sp1) as Y.Map<unknown>).set("section", { pageWidth: 595 });
    (secBlocks.get(sp2) as Y.Map<unknown>).set("section", { pageWidth: 842 });
    setTrackChangesEnabled(secDoc, true);
    const secMarkDel = trackedDeleteParagraphMark(
      secDoc,
      BODY_STORY_ID,
      sp1,
      ALICE,
    );

    const noneView = projectStoryView(secDoc, BODY_STORY_ID, "none");
    expect(noneView).toHaveLength(2);
    expect((noneView[0] as WordDocProjectedPara).section).toEqual({
      pageWidth: 842,
    });
    const simpleView = projectStoryView(secDoc, BODY_STORY_ID, "simple");
    expect((simpleView[0] as WordDocProjectedPara).section).toEqual({
      pageWidth: 842,
    });

    // If next paragraph has no section, deleted paragraph's section break does not leak onto merged para
    (secBlocks.get(sp2) as Y.Map<unknown>).delete("section");
    const noneNoNextSec = projectStoryView(secDoc, BODY_STORY_ID, "none");
    expect((noneNoNextSec[0] as WordDocProjectedPara).section).toBeUndefined();

    // Restore sp2 section and verify acceptRevision matches projection
    (secBlocks.get(sp2) as Y.Map<unknown>).set("section", { pageWidth: 842 });
    acceptRevision(secDoc, secMarkDel.revId!);
    const afterSecAccept = listOrderedStoryBlocks(secDoc, BODY_STORY_ID);
    expect(afterSecAccept).toHaveLength(2);
    expect((afterSecAccept[0] as { section?: unknown }).section).toEqual({
      pageWidth: 842,
    });
    secSession.dispose();

    // 5. stack-cleared event shape + remote plain-object rows/cells reconciliation
    const docA = new Y.Doc();
    docA.clientID = 301;
    const docB = new Y.Doc();
    docB.clientID = 302;
    const sessA = new WordDocSession(docA, undefined, { captureTimeoutMs: 0 });
    const sessB = new WordDocSession(docB, undefined, {
      captureTimeoutMs: 0,
      ensureRoot: false,
    });
    const detach = attachRevisionUndoReconciler(docA, sessA.undoController);
    const clearedEvents: Array<{
      undoStackCleared: boolean;
      redoStackCleared: boolean;
    }> = [];
    sessA.undoController.undoManager?.on("stack-cleared", (ev) => {
      clearedEvents.push(ev);
    });

    syncPeers(docA, docB);
    const tbl = createSampleTable(docA);
    setTrackChangesEnabled(docA, true);
    syncPeers(docA, docB);
    sessA.undoController.clear();
    clearedEvents.length = 0;

    // Peer A formats plain-object row r1 & cell r1:c1 locally (captured on undo stack)
    const rowFmt = trackedFormatRowProps(
      docA,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r1",
      { cantSplit: true },
      ALICE,
    );
    sessA.stopUndoCapturing();
    const cellFmt = trackedFormatCellProps(
      docA,
      BODY_STORY_ID,
      tbl.tableBlockId,
      "r1:c1",
      { shading: [220, 220, 220] },
      ALICE,
    );
    syncPeers(docA, docB);
    expect(sessA.canUndo()).toBe(true);

    // Peer B rejects both remotely -> syncs to Peer A -> reconciles stack & emits { undoStackCleared, redoStackCleared }
    rejectRevision(docB, rowFmt.revId!);
    rejectRevision(docB, cellFmt.revId!);
    syncPeers(docA, docB);
    expect(sessA.canUndo()).toBe(false);
    expect(clearedEvents.length).toBeGreaterThan(0);
    expect(clearedEvents.at(-1)).toEqual({
      undoStackCleared: true,
      redoStackCleared: false,
    });

    detach();
    sessA.dispose();
    sessB.dispose();
  });
});
