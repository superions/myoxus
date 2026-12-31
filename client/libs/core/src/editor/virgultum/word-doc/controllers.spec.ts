// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { describe, expect, test } from "vitest";
import * as Y from "yjs";
import {
  BODY_STORY_ID,
  ensureWordDocRoot,
  extractParagraphText,
  getParagraphYText,
  insertInlineObjectInParagraph,
  insertParagraph,
  insertTextInParagraph,
  listOrderedStoryBlocks,
  setParagraphProps,
  WordDocSession,
  type WordDocTextDeltaOp,
} from "@virgultum/content/word-doc";
import { insertContentControl } from "@virgultum/content/word-doc/objects-ops";
import {
  insertTable,
  readTableSnapshot,
} from "@virgultum/content/word-doc/table-ops";
import {
  setTrackChangesEnabled,
  trackedDeleteRange,
  trackedDeleteTableRow,
  trackedInsertText,
} from "@virgultum/content/word-doc/track-changes";
import type { EditorOutlineState } from "@virgultum/core/services";

import { extractMatchSnippet } from "../../../modules/find-replace/engine";
import { WordDocFindReplaceController } from "./find-replace-controller";
import {
  createWordDocOutlineController,
  extractWordDocOutlineTargets,
} from "./outline-controller";

const TEST_LABELS: EditorOutlineState["labels"] = {
  title: "Outline",
  emptyPlaceholder: "No headings",
  previewSettings: "Preview settings",
  visibilityAndSort: "Visibility and sort",
  hiddenContents: "Hidden contents",
  hiddenNoticeTitle: "Hidden title",
  hiddenNoticeBody: "Hidden body",
  hiddenNoticeActionPrefix: "Show",
  hiddenNoticeActionSuffix: "now",
  modeBoth: "Both",
  modeEdgeless: "Edgeless",
  modePage: "Page",
  next: "Next",
  previous: "Prev",
};

function createSession(): {
  session: WordDocSession;
  ydoc: Y.Doc;
  firstBlockId: string;
} {
  const ydoc = new Y.Doc();
  ensureWordDocRoot(ydoc);
  const session = new WordDocSession(ydoc);
  const firstBlockId = listOrderedStoryBlocks(ydoc, BODY_STORY_ID)[0].blockId;
  return { session, ydoc, firstBlockId };
}

describe("word-doc headless controllers (outline + find-replace)", () => {
  test("outline honors outlineLevel=9 body override, clears stale activeId, never resurrects static entries after deleting last heading, and tracks readonly reactively", async () => {
    const { session, ydoc, firstBlockId } = createSession();
    try {
      insertTextInParagraph(
        ydoc,
        BODY_STORY_ID,
        firstBlockId,
        0,
        "Chapter One",
      );
      setParagraphProps(ydoc, BODY_STORY_ID, firstBlockId, {
        style: "Heading1",
      });

      // Heading1 with explicit outlineLevel: 9 is body text per ECMA-376.
      const pOverride = insertParagraph(ydoc, BODY_STORY_ID, {
        afterBlockId: firstBlockId,
        props: { style: "Heading1", outlineLevel: 9 },
      });
      insertTextInParagraph(
        ydoc,
        BODY_STORY_ID,
        pOverride.blockId,
        0,
        "Not a heading",
      );

      const targets = extractWordDocOutlineTargets(ydoc);
      expect(targets.map((t) => [t.label, t.level])).toEqual([
        ["Chapter One", 0],
      ]);

      const controller = createWordDocOutlineController({
        session,
        labels: TEST_LABELS,
        staticEntries: [
          { title: "Stale Print Heading", level: 1, pageIndex: 0 },
        ],
      });
      const unsub = controller.subscribe(() => {});
      expect(controller.getSnapshot().entries.map((e) => e.label)).toEqual([
        "Chapter One",
      ]);
      expect(controller.getSnapshot().readonly).toBe(false);
      controller.navigate(firstBlockId);
      expect(controller.getSnapshot().activeId).toBe(firstBlockId);

      // Demoting the last live heading must yield empty outline + null activeId,
      // NOT resurrect staticEntries.
      setParagraphProps(ydoc, BODY_STORY_ID, firstBlockId, { style: "Normal" });
      await new Promise((r) => setTimeout(r, 30));
      expect(controller.getSnapshot().entries).toEqual([]);
      expect(controller.getSnapshot().activeId).toBeNull();

      // Reactive session.readonly propagation.
      session.setReadonly(true);
      expect(controller.getSnapshot().readonly).toBe(true);

      // Double unsubscribe must be idempotent without refcount underflow.
      unsub();
      unsub();
      const unsub2 = controller.subscribe(() => {});
      unsub2();
    } finally {
      session.dispose();
    }
  });

  test("find-replace handles embed offsets, skips real tracked-deleted runs/rows & locked controls, avoids self-containing replace loops, and records tracked revisions", () => {
    const { session, ydoc, firstBlockId } = createSession();
    try {
      // Paragraph with inline embed before repeated "foo" tokens.
      insertTextInParagraph(
        ydoc,
        BODY_STORY_ID,
        firstBlockId,
        0,
        "Pre foo and foo",
      );
      insertInlineObjectInParagraph(ydoc, BODY_STORY_ID, firstBlockId, 3, {
        type: "field",
        instr: "PAGE",
        result: "1",
      });

      // Add a genuinely tracked-deleted " ghost_foo" run using trackChanges: true.
      const actor = { author: "Alice", date: "2026-12-31T00:00:00Z" };
      trackedInsertText(
        ydoc,
        BODY_STORY_ID,
        firstBlockId,
        16,
        " ghost_foo",
        undefined,
        actor,
        { trackChanges: true },
      );
      trackedDeleteRange(ydoc, BODY_STORY_ID, firstBlockId, 16, 10, actor, {
        trackChanges: true,
      });

      // Verify the deleted run actually persists in Y.Text with attributes.del!
      const p0Text = getParagraphYText(ydoc, BODY_STORY_ID, firstBlockId)!;
      const deltaBefore = p0Text.toDelta() as WordDocTextDeltaOp[];
      expect(
        deltaBefore.some(
          (op) =>
            typeof op.insert === "string" &&
            op.insert.includes("ghost_foo") &&
            typeof op.attributes?.del === "string",
        ),
      ).toBe(true);

      // Add a table with one tracked-deleted row ("foo") and one surviving row ("foo").
      const tbl = insertTable(ydoc, BODY_STORY_ID, {
        afterBlockId: firstBlockId,
        rows: 2,
        cols: 1,
      });
      const snap = readTableSnapshot(ydoc, BODY_STORY_ID, tbl.blockId)!;
      const cell0Story = snap.cellsByRow.get(snap.rows[0].rowId)![0].storyId;
      const cell1Story = snap.cellsByRow.get(snap.rows[1].rowId)![0].storyId;
      const cell0Blk = listOrderedStoryBlocks(ydoc, cell0Story)[0].blockId;
      const cell1Blk = listOrderedStoryBlocks(ydoc, cell1Story)[0].blockId;
      insertTextInParagraph(
        ydoc,
        cell0Story,
        cell0Blk,
        0,
        "foo in deleted row",
      );
      insertTextInParagraph(ydoc, cell1Story, cell1Blk, 0, "foo in live cell");
      trackedDeleteTableRow(
        ydoc,
        BODY_STORY_ID,
        tbl.blockId,
        snap.rows[0].rowId,
        actor,
        { trackChanges: true },
      );

      // Verify row 0 actually remains in the table with props.del set!
      const snapAfterDel = readTableSnapshot(ydoc, BODY_STORY_ID, tbl.blockId)!;
      expect(snapAfterDel.rows).toHaveLength(2);
      expect(typeof snapAfterDel.rows[0].props?.del).toBe("string");

      // Add a contentLocked control containing "foo".
      const pLocked = insertParagraph(ydoc, BODY_STORY_ID, {
        afterBlockId: tbl.blockId,
      });
      insertContentControl(
        ydoc,
        BODY_STORY_ID,
        pLocked.blockId,
        0,
        pLocked.blockId,
        0,
        {
          kind: { type: "text", multiLine: false },
          initialText: "locked foo",
          lock: "contentLocked",
        },
      );

      let jumped = 0;
      const controller = new WordDocFindReplaceController({
        session,
        revisionActor: actor,
        onJumpToMatch: () => {
          jumped += 1;
        },
      });

      // Pre-mount openDocumentFind handoff: setQuery before activate defers jump.
      controller.setQuery("foo", { jump: true });
      expect(jumped).toBe(0);
      controller.activate();
      expect(jumped).toBe(1);

      // Expect 4 live matches: 2 in firstBlockId, 1 in live cell, 1 in locked control.
      // (Tracked-deleted "ghost_foo" run and tracked-deleted table row are excluded.)
      const initialMatches = controller.matches$.value;
      expect(initialMatches).toHaveLength(4);
      expect(initialMatches[3].protected).toBe(true);

      // Snippet for the second match in firstBlockId must not leak "ghost_foo".
      const snippet = extractMatchSnippet(initialMatches[1]);
      expect(snippet.after).not.toContain("ghost_foo");

      // Self-containing replacement ("foo" -> "foobar") advances cleanly past index 0.
      controller.setReplacement("foobar");
      const r1 = controller.replaceActive();
      expect(r1.replacedCount).toBe(1);
      expect(controller.activeIndex$.value).toBe(1);
      expect(
        extractParagraphText(ydoc, BODY_STORY_ID, firstBlockId, "final"),
      ).toContain("foobar and foo");

      // Track Changes enabled -> replacement actually records ins + del revisions!
      setTrackChangesEnabled(ydoc, true);
      const r2 = controller.replaceActive();
      expect(r2.replacedCount).toBe(1);
      const deltaAfterTracked = p0Text.toDelta() as WordDocTextDeltaOp[];
      expect(
        deltaAfterTracked.some(
          (op) =>
            typeof op.insert === "string" &&
            op.insert === "foobar" &&
            typeof op.attributes?.ins === "string",
        ),
      ).toBe(true);
      expect(
        deltaAfterTracked.some(
          (op) =>
            typeof op.insert === "string" &&
            op.insert === "foo" &&
            typeof op.attributes?.del === "string",
        ),
      ).toBe(true);

      // replaceAll skips locked control match cleanly.
      const allRes = controller.replaceAll();
      expect(allRes.skippedProtectedCount).toBe(1);
      expect(
        extractParagraphText(ydoc, BODY_STORY_ID, pLocked.blockId, "final"),
      ).toContain("locked foo");

      // deactivate() resets state cleanly (Ctrl+H -> close -> Ctrl+F contract).
      controller.setReplaceExpanded(true);
      controller.deactivate();
      expect(controller.query$.value).toBe("");
      expect(controller.replaceExpanded$.value).toBe(false);
      expect(controller.matches$.value).toHaveLength(0);
      controller.dispose();
    } finally {
      session.dispose();
    }
  });

  test("find-replace inSelection scopes across multi-block selections containing tables, adjusts end offset on growing single replaceActive, and supports tableCells selection", () => {
    const { session, ydoc, firstBlockId } = createSession();
    try {
      insertTextInParagraph(
        ydoc,
        BODY_STORY_ID,
        firstBlockId,
        0,
        "AA xx xx BB xx",
      );
      const tbl = insertTable(ydoc, BODY_STORY_ID, {
        afterBlockId: firstBlockId,
        rows: 1,
        cols: 2,
      });
      const snap = readTableSnapshot(ydoc, BODY_STORY_ID, tbl.blockId)!;
      const c0Story = snap.cellsByRow.get(snap.rows[0].rowId)![0].storyId;
      const c1Story = snap.cellsByRow.get(snap.rows[0].rowId)![1].storyId;
      const c0Blk = listOrderedStoryBlocks(ydoc, c0Story)[0].blockId;
      const c1Blk = listOrderedStoryBlocks(ydoc, c1Story)[0].blockId;
      insertTextInParagraph(ydoc, c0Story, c0Blk, 0, "cell0 xx");
      insertTextInParagraph(ydoc, c1Story, c1Blk, 0, "cell1 xx");

      const pEnd = insertParagraph(ydoc, BODY_STORY_ID, {
        afterBlockId: tbl.blockId,
      });
      // Two in-selection matches ("xx xx") followed by one out-of-selection match ("tail xx").
      insertTextInParagraph(
        ydoc,
        BODY_STORY_ID,
        pEnd.blockId,
        0,
        "end xx xx tail xx",
      );

      const controller = new WordDocFindReplaceController({ session });
      controller.activate({ query: "xx" });

      // Multi-block selection from offset 3 in firstBlockId through offset 9 in pEnd
      // ("end xx xx") must include both table cells and exclude "tail xx".
      session.setSelection({
        kind: "text",
        storyId: BODY_STORY_ID,
        anchor: { blockId: firstBlockId, offset: 3 },
        focus: { blockId: pEnd.blockId, offset: 9 },
      });
      expect(controller.hasSelection$.value).toBe(true);
      controller.toggleOption("inSelection");
      // 3 in firstBlockId + 1 in c0 + 1 in c1 + 2 in pEnd = 7 matches.
      expect(controller.matches$.value).toHaveLength(7);

      // Select the 1st match in pEnd (index 5) and run a GROWING single replaceActive():
      // adjustSelectionEndOffset must shift endOffset so the 2nd pEnd match stays in scope
      // while "tail xx" stays excluded!
      controller.setReplacement("LONGER_YY");
      controller.selectIndex(5, { jump: false });
      expect(controller.replaceActive().replacedCount).toBe(1);
      // 6 matches remain inside selection (including the 2nd "xx" in pEnd, NOT "tail xx").
      expect(controller.matches$.value).toHaveLength(6);
      expect(
        controller.matches$.value.filter(
          (m) => m.segment.blockId === pEnd.blockId,
        ),
      ).toHaveLength(1);

      const res = controller.replaceAll();
      expect(res.replacedCount).toBe(6);
      expect(
        extractParagraphText(ydoc, BODY_STORY_ID, pEnd.blockId, "final"),
      ).toBe("end LONGER_YY LONGER_YY tail xx");

      // Collapsing selection while inSelection is OFF disables hasSelection$.
      controller.toggleOption("inSelection");
      session.setSelection({
        kind: "text",
        storyId: BODY_STORY_ID,
        anchor: { blockId: firstBlockId, offset: 0 },
        focus: { blockId: firstBlockId, offset: 0 },
      });
      expect(controller.hasSelection$.value).toBe(false);

      // Rectangular tableCells selection scoping to cell 0 only.
      session.setSelection({
        kind: "tableCells",
        storyId: BODY_STORY_ID,
        tableBlockId: tbl.blockId,
        startRowId: snap.rows[0].rowId,
        startColId: snap.gridCols[0].colId,
        endRowId: snap.rows[0].rowId,
        endColId: snap.gridCols[0].colId,
      });
      expect(controller.hasSelection$.value).toBe(true);
      controller.setQuery("LONGER_YY");
      controller.toggleOption("inSelection");
      expect(controller.matches$.value).toHaveLength(1);
      expect(
        controller.resolveMatchLocation(controller.matches$.value[0])?.storyId,
      ).toBe(c0Story);
      controller.dispose();
    } finally {
      session.dispose();
    }
  });
});
