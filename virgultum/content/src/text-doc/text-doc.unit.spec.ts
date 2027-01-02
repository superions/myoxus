// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { createHash } from "node:crypto";
import { readFileSync } from "node:fs";
import { resolve } from "node:path";

import { describe, expect, test } from "vitest";
import * as Y from "yjs";

import {
  type AwarenessLike,
  BODY_STORY_ID,
  CELL_STORY_PREFIX,
  clampUtf16Offset,
  formatCssFontFamily,
  getParagraphYText,
  insertInlineObjectInParagraph,
  insertParagraph,
  mergeParagraphWithNext,
  parseSanitizedWordClipboardHtml,
  readMapField,
  sanitizeWordFontName,
  sanitizeWordUrl,
  toggleParagraphList,
  TEXT_DOC_COMMENT_ANCHOR_ORIGIN,
  TEXT_DOC_MAX_BLOCKS_PER_STORY,
  TEXT_DOC_MAX_OBJECTS,
  TEXT_DOC_MAX_REVISIONS,
  TEXT_DOC_MAX_STORIES,
  TEXT_DOC_MAX_TOTAL_BLOCKS,
  TEXT_DOC_REVISION_RECONCILE_ORIGIN,
  TEXT_DOC_ROOT_KEY,
  TEXT_DOC_SCHEMA_VERSION,
  WORD_HIGHLIGHT_PALETTE,
  TextDocSession,
} from "./index";
import { insertTable } from "./table-ops";

interface GoldenFixtureExpectation {
  fixture: string;
  schemaVersion: number;
  storyCount: number;
  storyIds: string[];
  blockCount: number;
  objectCount: number;
  revisionCount: number;
  revisionIds: string[];
  markerPairs: Record<string, string[]>;
  oleRefs: string[];
  opaqueRefs: string[];
  relativeBlobKeys: string[];
  bodyPlainTextSha256: string;
  bodyFinalTextSha256: string;
}

class TestAwareness implements AwarenessLike {
  private readonly states = new Map<number, Record<string, unknown>>();
  private readonly listeners = new Set<() => void>();

  constructor(readonly clientID: number) {
    this.states.set(clientID, {});
  }

  getLocalState(): Record<string, unknown> | null {
    return this.states.get(this.clientID) ?? null;
  }

  setLocalStateField(field: string, value: unknown): void {
    const current = { ...this.states.get(this.clientID) };
    if (value === null || value === undefined) {
      delete current[field];
    } else {
      current[field] = value;
    }
    this.states.set(this.clientID, current);
    this.emit();
  }

  getStates(): Map<number, Record<string, unknown>> {
    return this.states;
  }

  syncFrom(peer: TestAwareness): void {
    const peerState = peer.getLocalState();
    if (peerState) {
      this.states.set(peer.clientID, structuredClone(peerState));
    } else {
      this.states.delete(peer.clientID);
    }
    this.emit();
  }

  on(event: "change", handler: () => void): void {
    if (event === "change") this.listeners.add(handler);
  }

  off(event: "change", handler: () => void): void {
    if (event === "change") this.listeners.delete(handler);
  }

  private emit(): void {
    for (const listener of this.listeners) {
      listener();
    }
  }
}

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
  const dir = resolve(process.cwd(), "build/fixtures/contracts/text-doc");
  const bytes = readFileSync(resolve(dir, `${name}.yjs`));
  const expected = JSON.parse(
    readFileSync(resolve(dir, `${name}.json`), "utf8"),
  ) as GoldenFixtureExpectation;
  return { bytes: new Uint8Array(bytes), expected };
}

describe("TextDoc golden .yjs interoperability", () => {
  for (const fixtureName of [
    "complex-fidelity",
    "rich-features",
    "hundred-page-stress",
  ]) {
    test(`decodes ${fixtureName}.yjs matching frozen Rust schema & hashes`, () => {
      const { bytes, expected } = loadGoldenFixture(fixtureName);
      const ydoc = new Y.Doc();
      Y.applyUpdate(ydoc, bytes, "seed");

      const session = new TextDocSession(ydoc, undefined, {
        ensureRoot: false,
      });

      const root = session.root;
      expect(root).toBeInstanceOf(Y.Map);
      expect(root?.get("schemaVersion")).toBe(TEXT_DOC_SCHEMA_VERSION);
      expect(root?.get("schemaVersion")).toBe(expected.schemaVersion);

      const stories = session.stories!;
      expect(stories.size).toBe(expected.storyCount);
      expect([...stories.keys()].sort()).toEqual([...expected.storyIds].sort());

      let totalBlocks = 0;
      stories.forEach((rawStory) => {
        if (rawStory instanceof Y.Map) {
          const blocks = rawStory.get("blocks");
          if (blocks instanceof Y.Map) {
            totalBlocks += blocks.size;
          }
        }
      });
      expect(totalBlocks).toBe(expected.blockCount);

      const objects = session.objects!;
      expect(objects.size).toBe(expected.objectCount);

      const revisions = session.revisions!;
      expect(revisions.size).toBe(expected.revisionCount);
      expect([...revisions.keys()].sort()).toEqual(
        [...expected.revisionIds].sort(),
      );

      const actualMarkers: Record<string, string[]> = {};
      const actualOleRefs: string[] = [];
      const actualOpaqueRefs: string[] = [];
      const actualBlobKeys = new Set<string>();

      const collectNestedRefs = (value: unknown) => {
        if (value instanceof Y.Map) {
          value.forEach((v, k) => {
            if (typeof v === "string") {
              if (k === "oleRef") actualOleRefs.push(v);
              else if (k === "opaqueRef") actualOpaqueRefs.push(v);
              else if (k === "blobKey") actualBlobKeys.add(v);
            } else {
              collectNestedRefs(v);
            }
          });
          return;
        }
        if (value instanceof Y.Array) {
          for (const item of value.toArray()) {
            collectNestedRefs(item);
          }
          return;
        }
        if (Array.isArray(value)) {
          for (const item of value) {
            collectNestedRefs(item);
          }
          return;
        }
        if (typeof value === "object" && value !== null) {
          for (const [k, v] of Object.entries(value)) {
            if (typeof v === "string") {
              if (k === "oleRef") actualOleRefs.push(v);
              else if (k === "opaqueRef") actualOpaqueRefs.push(v);
              else if (k === "blobKey") actualBlobKeys.add(v);
            } else {
              collectNestedRefs(v);
            }
          }
        }
      };

      objects.forEach((rawObj) => {
        const obj = rawObj as Y.Map<unknown> | Record<string, unknown>;
        const type = readMapField(obj, "type");
        const pairId = readMapField(obj, "pairId");
        if (typeof type === "string" && typeof pairId === "string") {
          actualMarkers[type] = actualMarkers[type] ?? [];
          actualMarkers[type].push(pairId);
        }
        collectNestedRefs(rawObj);
      });

      const svgImages = session.meta?.get("svgImages");
      if (svgImages instanceof Y.Map) {
        svgImages.forEach((val) => {
          if (typeof val === "string") actualBlobKeys.add(val);
        });
      }

      for (const list of Object.values(actualMarkers)) {
        list.sort();
      }
      const expectedMarkersSorted: Record<string, string[]> = {};
      for (const [k, v] of Object.entries(expected.markerPairs)) {
        expectedMarkersSorted[k] = [...v].sort();
      }
      expect(actualMarkers).toEqual(expectedMarkersSorted);
      expect(actualOleRefs.sort()).toEqual([...expected.oleRefs].sort());
      expect(actualOpaqueRefs.sort()).toEqual([...expected.opaqueRefs].sort());
      expect([...actualBlobKeys].sort()).toEqual(
        [...expected.relativeBlobKeys].sort(),
      );

      expect(sha256Hex(session.getPlainText(BODY_STORY_ID, "plain"))).toBe(
        expected.bodyPlainTextSha256,
      );
      expect(sha256Hex(session.getPlainText(BODY_STORY_ID, "final"))).toBe(
        expected.bodyFinalTextSha256,
      );

      session.dispose();
    });
  }
});

describe("TextDocSession collaborative editing, relative positions & scoped Undo", () => {
  test("converges concurrent two-peer typing, UTF-16 surrogate offsets, split/merge & atomic embeds", () => {
    const docA = new Y.Doc();
    docA.clientID = 101;
    const docB = new Y.Doc();
    docB.clientID = 202;

    const awA = new TestAwareness(docA.clientID);
    const awB = new TestAwareness(docB.clientID);

    const sessionA = new TextDocSession(docA, awA);
    const sessionB = new TextDocSession(docB, awB, { ensureRoot: false });

    const firstBlockId = sessionA.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    sessionA.insertText(BODY_STORY_ID, firstBlockId, 0, "Hello 😀 world!");
    sessionA.setParagraphProps(BODY_STORY_ID, firstBlockId, {
      align: "left",
    });
    // Place a section break on the first paragraph to verify splitParagraph moves it to the trailing half.
    sessionA.transactLocal(() => {
      const blocks = sessionA.stories!.get(BODY_STORY_ID) as Y.Map<unknown>;
      const blkMap = (blocks.get("blocks") as Y.Map<unknown>).get(
        firstBlockId,
      ) as Y.Map<unknown>;
      blkMap.set("section", { pageW: 595, pageH: 842 });
    });

    syncPeers(docA, docB);

    // Peer B sets a RelativePosition selection after "Hello 😀" (UTF-16 index 8: 6 + 2 for emoji).
    sessionB.setSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: firstBlockId, offset: 8 },
      focus: { blockId: firstBlockId, offset: 8 },
    });
    awA.syncFrom(awB);

    // Peer A inserts prefix concurrently while Peer B inserts suffix concurrently.
    sessionA.insertText(BODY_STORY_ID, firstBlockId, 0, "Lead: ");
    sessionB.insertText(BODY_STORY_ID, firstBlockId, 8, " bold", {
      bold: true,
    });

    syncPeers(docA, docB);
    expect(sessionA.getPlainText(BODY_STORY_ID)).toBe(
      sessionB.getPlainText(BODY_STORY_ID),
    );
    expect(sessionA.getPlainText(BODY_STORY_ID)).toBe(
      "Lead: Hello 😀 bold world!",
    );

    // RelativePosition (assoc = 0) resolved on Peer A tracks Peer B's shifted
    // position past both Peer A's "Lead: " (6) and Peer B's " bold" (5) -> 19.
    const remotePeers = sessionA.getRemoteSelections();
    expect(remotePeers).toHaveLength(1);
    expect(remotePeers[0].selection).toMatchObject({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: firstBlockId, offset: 19 },
    });

    // Split paragraph after "Lead: Hello 😀" (UTF-16 offset 14).
    const split = sessionA.splitParagraph(BODY_STORY_ID, firstBlockId, 14);
    const afterSplit = sessionA.getOrderedBlocks(BODY_STORY_ID);
    expect(afterSplit).toHaveLength(2);
    expect(
      sessionA.getParagraphPlainText(BODY_STORY_ID, split.leftBlockId),
    ).toBe("Lead: Hello 😀");
    expect(
      sessionA.getParagraphPlainText(BODY_STORY_ID, split.rightBlockId),
    ).toBe(" bold world!");
    // Section break moved to trailing paragraph.
    expect(
      afterSplit[0].kind === "para" ? afterSplit[0].section : undefined,
    ).toBeUndefined();
    expect(
      afterSplit[1].kind === "para" ? afterSplit[1].section : undefined,
    ).toEqual({
      pageW: 595,
      pageH: 842,
    });

    // Insert atomic inline object and verify cleanup on delete.
    const objId = sessionA.insertInlineObject(
      BODY_STORY_ID,
      split.rightBlockId,
      0,
      {
        type: "equation",
        linear: "x^2",
      },
    );
    expect(sessionA.objects?.has(objId)).toBe(true);
    expect(
      sessionA.getParagraphPlainText(BODY_STORY_ID, split.rightBlockId),
    ).toBe("x^2 bold world!");
    expect(
      sessionA.deleteInlineEmbed(BODY_STORY_ID, split.rightBlockId, 0),
    ).toBe(true);
    expect(sessionA.objects?.has(objId)).toBe(false);

    // Merge back and verify section is preserved.
    const merged = sessionA.mergeWithNextParagraph(
      BODY_STORY_ID,
      split.leftBlockId,
    );
    expect(merged?.mergedBlockId).toBe(split.leftBlockId);
    const afterMerge = sessionA.getOrderedBlocks(BODY_STORY_ID);
    expect(afterMerge).toHaveLength(1);
    expect(sessionA.getPlainText(BODY_STORY_ID)).toBe(
      "Lead: Hello 😀 bold world!",
    );
    expect(
      afterMerge[0].kind === "para" ? afterMerge[0].section : undefined,
    ).toEqual({
      pageW: 595,
      pageH: 842,
    });

    sessionA.dispose();
    sessionB.dispose();
  });

  test("per-user Y.UndoManager strictly excludes revisions and non-tracked origins", () => {
    const docA = new Y.Doc();
    docA.clientID = 11;
    const docB = new Y.Doc();
    docB.clientID = 22;

    const sessionA = new TextDocSession(docA, undefined, {
      captureTimeoutMs: 0,
    });
    const sessionB = new TextDocSession(docB, undefined, {
      captureTimeoutMs: 0,
      ensureRoot: false,
    });

    const blockId = sessionA.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    sessionA.insertText(BODY_STORY_ID, blockId, 0, "Alpha");
    syncPeers(docA, docB);

    // Peer B adds text AND writes revision metadata.
    sessionB.insertText(BODY_STORY_ID, blockId, 5, " Beta", { ins: "rev-1" });
    sessionB.transactLocal(() => {
      sessionB.revisions!.set("rev-1", {
        kind: "insert",
        author: "Bob",
        date: "2026-12-30T12:00:00Z",
      });
    });

    // Peer A also modifies revisions directly and writes a non-tracked comment anchor.
    sessionA.transactLocal(() => {
      sessionA.revisions!.set("rev-local", {
        kind: "delete",
        author: "Alice",
        date: "2026-12-30T12:01:00Z",
      });
    });
    sessionA.transactWithOrigin(TEXT_DOC_COMMENT_ANCHOR_ORIGIN, () => {
      sessionA.objects!.set(
        "comment-1",
        new Y.Map([
          ["type", "commentStart"],
          ["pairId", "p1"],
        ]),
      );
    });
    sessionA.transactWithOrigin(TEXT_DOC_REVISION_RECONCILE_ORIGIN, () => {
      sessionA.revisions!.set("rev-reconcile", {
        kind: "format",
        author: "System",
        date: "2026-12-30T12:02:00Z",
      });
    });

    syncPeers(docA, docB);

    // Peer A undo reverts only Peer A's "Alpha" insertion; Peer B's text,
    // revisions, and comment anchor remain intact.
    expect(sessionA.canUndo()).toBe(true);
    expect(sessionA.undo()).toBe(true);
    expect(sessionA.getPlainText(BODY_STORY_ID)).toBe(" Beta");
    expect(sessionA.revisions?.has("rev-1")).toBe(true);
    expect(sessionA.revisions?.has("rev-local")).toBe(true);
    expect(sessionA.revisions?.has("rev-reconcile")).toBe(true);
    expect(sessionA.objects?.has("comment-1")).toBe(true);

    expect(sessionA.redo()).toBe(true);
    expect(sessionA.getPlainText(BODY_STORY_ID)).toBe("Alpha Beta");

    sessionA.dispose();
    sessionB.dispose();
  });

  test("exposes pluggable selection-commit, paste-image, and new-comment hooks", async () => {
    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);
    const blockId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;

    const committed: string[] = [];
    const unsubCommit = session.registerSelectionCommitHook((ev) => {
      committed.push(ev.selection.kind);
    });
    session.commitSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId, offset: 0 },
      focus: { blockId, offset: 0 },
    });
    expect(committed).toEqual(["text"]);
    unsubCommit();

    const pastedFiles: string[] = [];
    session.registerPasteImageHook((ev) => {
      pastedFiles.push(...ev.files.map((f) => f.name));
      return true;
    });
    const imgFile = new File([new Uint8Array([1, 2, 3])], "diagram.png", {
      type: "image/png",
    });
    const imgResult = await session.pasteClipboardData({ files: [imgFile] });
    expect(imgResult.pasted).toBe(true);
    expect(pastedFiles).toEqual(["diagram.png"]);

    const commentQuotes: string[] = [];
    expect(session.hasNewCommentHook()).toBe(false);
    session.registerNewCommentHook((ev) => {
      commentQuotes.push(ev.quote ?? "");
      return true;
    });
    expect(session.hasNewCommentHook()).toBe(true);
    expect(await session.requestNewComment("Key clause")).toBe(true);
    expect(commentQuotes).toEqual(["Key clause"]);

    session.dispose();
  });
});

describe("Edit Canvas sanitization & detached DOMParser clipboard", () => {
  test("enforces URL allowlist and rejects dangerous schemes & UNC paths", () => {
    expect(sanitizeWordUrl("https://example.com/docs?q=1")).toEqual({
      ok: true,
      href: "https://example.com/docs?q=1",
    });
    expect(sanitizeWordUrl("http://localhost:3010/test")).toEqual({
      ok: true,
      href: "http://localhost:3010/test",
    });
    expect(sanitizeWordUrl("mailto:team@example.com")).toEqual({
      ok: true,
      href: "mailto:team@example.com",
    });
    expect(sanitizeWordUrl("#section-2")).toEqual({
      ok: true,
      href: "#section-2",
    });

    for (const bad of [
      "javascript:alert(1)",
      "  JaVaScRiPt:alert(1)",
      "java\tscript:alert(1)",
      "vbscript:msgbox(1)",
      "data:text/html,<script>alert(1)</script>",
      "file:///etc/passwd",
      "blob:https://example.com/123",
      "//evil.example/payload",
      "\\\\corp-fs\\secret\\doc.docx",
      "#",
      "#bad space",
      "",
    ]) {
      expect(sanitizeWordUrl(bad).ok).toBe(false);
    }
  });

  test("quotes safe font names and rejects CSS injection payloads", () => {
    expect(sanitizeWordFontName("Times New Roman")).toBe("Times New Roman");
    expect(sanitizeWordFontName("'Calibri'")).toBe("Calibri");
    expect(formatCssFontFamily("Times New Roman", ["serif"])).toBe(
      '"Times New Roman", serif',
    );
    expect(
      sanitizeWordFontName("Arial; background: url(https://evil.test)"),
    ).toBeNull();
    expect(sanitizeWordFontName("Foo{color:red}")).toBeNull();
    expect(sanitizeWordFontName("expression(alert(1))")).toBeNull();
    expect(formatCssFontFamily("Arial; color:red", ["sans-serif"])).toBe(
      "sans-serif",
    );
    expect(WORD_HIGHLIGHT_PALETTE).toHaveLength(17);
  });

  test("strips unsafe HTML/scripts/links/external images via detached DOMParser and pastes cleanly", async () => {
    const html = `
      <div>
        <h1>Contract Title</h1>
        <script>window.__xss = true;</script>
        <iframe src="https://evil.example/frame"></iframe>
        <p>
          <strong>Important</strong>
          <a href="javascript:alert(1)">bad-link</a>
          <a href="https://myoxus.example/spec">good-link</a>
          <img src="https://tracker.invalid/pixel.png" onerror="alert(1)" alt="tracker" />
        </p>
        <ul>
          <li>First bullet</li>
        </ul>
      </div>
    `;

    const parsed = parseSanitizedWordClipboardHtml(html);
    expect(parsed.blockedUrls).toBe(1);
    expect(parsed.blockedExternalImages).toBe(1);
    expect(parsed.paragraphs).toHaveLength(3);
    expect(parsed.paragraphs[0].props?.style).toBe("Heading1");
    expect(parsed.paragraphs[0].runs.map((r) => r.text).join("")).toBe(
      "Contract Title",
    );
    const bodyRuns = parsed.paragraphs[1].runs;
    expect(bodyRuns.some((r) => r.props?.bold && r.text === "Important")).toBe(
      true,
    );
    expect(
      bodyRuns.find((r) => r.text.includes("bad-link"))?.props?.link,
    ).toBeUndefined();
    expect(
      bodyRuns.find((r) => r.text.includes("good-link"))?.props?.link,
    ).toBe("https://myoxus.example/spec");
    expect(parsed.paragraphs[2].listKind).toBe("bullet");

    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);
    const blockId = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    session.setSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId, offset: 0 },
      focus: { blockId, offset: 0 },
    });

    const pasteRes = await session.pasteClipboardData({ html });
    expect(pasteRes.pasted).toBe(true);
    expect(pasteRes.blockedUrls).toBe(1);
    expect(pasteRes.blockedExternalImages).toBe(1);
    expect(session.getPlainText(BODY_STORY_ID)).toContain("Contract Title");
    expect(session.getPlainText(BODY_STORY_ID)).toContain("First bullet");
    expect(session.getPlainText(BODY_STORY_ID)).not.toContain("__xss");

    const rejectedLink = session.insertSanitizedLink(
      BODY_STORY_ID,
      blockId,
      0,
      4,
      "javascript:alert(1)",
    );
    expect(rejectedLink.ok).toBe(false);

    const rootName = TEXT_DOC_ROOT_KEY;
    expect(ydoc.share.has(rootName)).toBe(true);
    session.dispose();

    const preSyncDoc = new Y.Doc();
    const preSyncSession = new TextDocSession(preSyncDoc, undefined, {
      ensureRoot: false,
    });
    expect(preSyncDoc.share.has(rootName)).toBe(false);
    Y.applyUpdate(preSyncDoc, Y.encodeStateAsUpdate(ydoc), "sync");
    expect(preSyncDoc.share.has(rootName)).toBe(true);
    expect(preSyncSession.canUndo()).toBe(false);
    const syncedBlockId =
      preSyncSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    preSyncSession.insertText(BODY_STORY_ID, syncedBlockId, 0, "Post-sync ");
    expect(preSyncSession.canUndo()).toBe(true);
    preSyncSession.dispose();
  });

  test("aligns guard constants & ParaProps.numbering, clamps UTF-16 offsets across embeds+surrogates, deletes multi-paragraph paste selections, preserves li>p and td>p clipboard structure, and cleans table cell stories + trailing section on merge", async () => {
    expect(TEXT_DOC_MAX_STORIES).toBe(8_192);
    expect(TEXT_DOC_MAX_BLOCKS_PER_STORY).toBe(65_536);
    expect(TEXT_DOC_MAX_TOTAL_BLOCKS).toBe(131_072);
    expect(TEXT_DOC_MAX_OBJECTS).toBe(131_072);
    expect(TEXT_DOC_MAX_REVISIONS).toBe(65_536);

    const ydoc = new Y.Doc();
    const session = new TextDocSession(ydoc);
    const p0Id = session.getOrderedBlocks(BODY_STORY_ID)[0].blockId;

    // 1. toggleParagraphList writes canonical `numbering` (not `num`)
    toggleParagraphList(
      ydoc,
      BODY_STORY_ID,
      p0Id,
      "bullet",
      2,
      session.localOrigin,
    );
    const listedBlock = session.getBlock(BODY_STORY_ID, p0Id);
    expect(listedBlock?.kind).toBe("para");
    if (listedBlock?.kind === "para") {
      expect(listedBlock.props?.numbering).toEqual({
        num: expect.any(Number),
        level: 2,
      });
      expect(listedBlock.props?.num).toBeUndefined();
    }

    // 2. clampUtf16Offset counts embed before surrogate pair without splitting emoji
    const objId = insertInlineObjectInParagraph(
      ydoc,
      BODY_STORY_ID,
      p0Id,
      0,
      { type: "image", w: 20, h: 20, packageMediaKey: "word/media/icon.png" },
      { origin: session.localOrigin },
    );
    expect(typeof objId === "string" && objId.length > 0).toBe(true);
    session.insertText(BODY_STORY_ID, p0Id, 1, "A😀B");
    const ytext = getParagraphYText(ydoc, BODY_STORY_ID, p0Id)!;
    // Indices: [0]=embed, [1]='A', [2..4]='😀', [4]='B' -> offset 3 splits '😀', must clamp to 2
    expect(clampUtf16Offset(ytext, 3)).toBe(2);
    expect(clampUtf16Offset(ytext, 4)).toBe(4);

    // 3. clipboard preserves li>p listKind/level and td>p tab-delimited cells
    const listAndTableHtml = `
      <ul>
        <li><p>Outer</p><ul><li><p>Inner</p></li></ul></li>
      </ul>
      <table>
        <tr><td><p>C1</p></td><td><p>C2</p></td></tr>
      </table>
    `;
    const parsed = parseSanitizedWordClipboardHtml(listAndTableHtml);
    expect(parsed.paragraphs).toHaveLength(3);
    expect(parsed.paragraphs[0]).toMatchObject({
      listKind: "bullet",
      listLevel: 0,
    });
    expect(parsed.paragraphs[0].runs.map((r) => r.text).join("")).toBe("Outer");
    expect(parsed.paragraphs[1]).toMatchObject({
      listKind: "bullet",
      listLevel: 1,
    });
    expect(parsed.paragraphs[1].runs.map((r) => r.text).join("")).toBe("Inner");
    expect(parsed.paragraphs[2].runs.map((r) => r.text).join("")).toBe(
      "C1\tC2",
    );

    // 4. deleteBlock on a table removes nested cell:* stories & unreferenced cell objects
    const tbl = insertTable(ydoc, BODY_STORY_ID, { rows: 1, cols: 2 });
    const nested = insertTable(ydoc, tbl.cellStoryIds[0], { rows: 1, cols: 1 });
    const cellParaId = session.getOrderedBlocks(nested.cellStoryIds[0])[0]
      .blockId;
    const nestedObjId = insertInlineObjectInParagraph(
      ydoc,
      nested.cellStoryIds[0],
      cellParaId,
      0,
      { type: "image", w: 10, h: 10, packageMediaKey: "word/media/cell.png" },
    );
    expect(session.stories?.has(tbl.cellStoryIds[0])).toBe(true);
    expect(session.stories?.has(nested.cellStoryIds[0])).toBe(true);
    expect(session.objects?.has(nestedObjId)).toBe(true);
    expect(session.deleteBlock(BODY_STORY_ID, tbl.blockId)).toBe(true);
    expect(session.stories?.has(tbl.cellStoryIds[0])).toBe(false);
    expect(session.stories?.has(nested.cellStoryIds[0])).toBe(false);
    expect(session.objects?.has(nestedObjId)).toBe(false);
    for (const sid of session.stories!.keys()) {
      expect(sid.startsWith(CELL_STORY_PREFIX)).toBe(false);
    }

    // 5. mergeParagraphWithNext keeps nextSection when both paragraphs carry section
    const s1Block = insertParagraph(ydoc, BODY_STORY_ID, {
      text: "Sect1",
      section: { pageW: 595, pageH: 842 },
    }).blockId;
    const s2Block = insertParagraph(ydoc, BODY_STORY_ID, {
      text: "Sect2",
      afterBlockId: s1Block,
      section: { pageW: 792, pageH: 612, landscape: true },
    }).blockId;
    const merged = mergeParagraphWithNext(ydoc, BODY_STORY_ID, s1Block);
    expect(merged?.removedBlockId).toBe(s2Block);
    const mergedBlock = session.getBlock(BODY_STORY_ID, s1Block);
    expect(mergedBlock?.kind).toBe("para");
    if (mergedBlock?.kind === "para") {
      expect(mergedBlock.section).toEqual({
        pageW: 792,
        pageH: 612,
        landscape: true,
      });
    }

    // 6. Multi-paragraph selection paste deletes selected range before inserting
    const pasteDoc = new Y.Doc();
    const pasteSession = new TextDocSession(pasteDoc);
    const aId = pasteSession.getOrderedBlocks(BODY_STORY_ID)[0].blockId;
    pasteSession.insertText(BODY_STORY_ID, aId, 0, "Alpha tail");
    const midTbl = insertTable(pasteDoc, BODY_STORY_ID, { rows: 1, cols: 1 });
    const bId = insertParagraph(pasteDoc, BODY_STORY_ID, {
      text: "Head Omega",
      afterBlockId: midTbl.blockId,
    }).blockId;
    pasteSession.setSelection({
      kind: "text",
      storyId: BODY_STORY_ID,
      anchor: { blockId: aId, offset: 5 },
      focus: { blockId: bId, offset: 4 },
    });
    const pasteRes = await pasteSession.pasteClipboardData({
      text: " ONE\nTWO",
    });
    expect(pasteRes.pasted).toBe(true);
    expect(pasteSession.getPlainText(BODY_STORY_ID)).toBe(
      "Alpha ONE\nTWO Omega",
    );
    expect(pasteSession.stories?.has(midTbl.cellStoryIds[0])).toBe(false);

    pasteSession.dispose();
    session.dispose();
  });
});
