// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  refreshTextDocFields,
  TextDocFieldRefreshHttpError,
} from "@myoxus/core/modules/text-doc/api";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { useI18n } from "@myoxus/i18n";
import {
  BookmarkIcon,
  ChevronDownIcon,
  CodeIcon,
  DeleteIcon,
  MathPanelIcon,
  RefreshCwIcon,
  TocIcon,
} from "@myoxus/icons/react";
import { useServiceOptional } from "@myoxus/infra";
import {
  Button,
  Checkbox,
  Divider,
  Group,
  IconButton,
  Input,
  Menu,
  MenuItem,
  MyoxusText,
  notify,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  SettingsNotice,
  Stack,
  ToolbarRibbonGroup,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  insertParagraph,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  type TextDocParaBlock,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  applyRefreshedFields,
  buildFieldInstruction,
  deleteWordBookmark,
  findWordBookmark,
  insertWordBookmark,
  insertWordEquation,
  insertWordField,
  insertWordRangeField,
  listWordBookmarks,
  listWordFields,
  normalizeBookmarkName,
  sanitizeFieldInstruction,
  tokenizeWordFieldInstruction,
  type TextDocBookmark,
  type TextDocFieldPreset,
  type TextDocFieldToken,
  type TextDocRefreshedFieldUpdate,
  type TextDocTocEntryUpdate,
} from "@virgultum/content/text-doc/fields-ops";
import {
  findFirstParagraphInStoryTree,
  isStoryDescendantOf,
  isStoryInsideHeaderOrFooter,
} from "@virgultum/content/text-doc/notes-ops";
import {
  listDocumentSections,
  type TextDocHeaderFooterKind,
  type TextDocHeaderFooterSlot,
} from "@virgultum/content/text-doc/section-ops";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { requestAutoOpenWordEquation } from "../node-renderers/equation-anchor";
import { openSafeWordDrawingLink } from "../node-renderers/image-view";
import { focusWordStoryBlock } from "../node-renderers/table-view";
import {
  deleteTextSelectionInSession,
  getResolvedTypingAttrsAt,
  paragraphAlignedText,
} from "../selection-ops";
import { TextDocSymbolPicker } from "../symbol-picker";
import type { TextDocInsertGroupProps } from "./index";

type FieldPresetKind =
  "page" | "numpages" | "date" | "ref" | "pageref" | "seq" | "hyperlink";

const SYNC_WAIT_TIMEOUT_MS = 5_000;
const REFRESH_TIMEOUT_MS = 30_000;
const FIELD_VALUE_SWITCHES = new Set([
  "\\l",
  "\\o",
  "\\t",
  "\\*",
  "\\#",
  "\\@",
]);

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function isSwitchTok(tok: TextDocFieldToken | undefined): boolean {
  return tok !== undefined && !tok.quoted && tok.value.startsWith("\\");
}

function parseFieldArgs(instr: string): {
  readonly keyword: string;
  readonly positional: readonly string[];
  readonly switches: ReadonlyMap<string, string | null>;
} {
  const tokens = tokenizeWordFieldInstruction(instr.trim());
  if (tokens.length === 0 || tokens[0].quoted) {
    return { keyword: "", positional: [], switches: new Map() };
  }
  const keyword = tokens[0].value.toUpperCase();
  const positional: string[] = [];
  const switches = new Map<string, string | null>();
  let i = 1;
  while (i < tokens.length) {
    const tok = tokens[i];
    if (!isSwitchTok(tok)) {
      positional.push(tok.value);
      i += 1;
      continue;
    }
    const sw = tok.value.toLowerCase();
    if (FIELD_VALUE_SWITCHES.has(sw) && !isSwitchTok(tokens[i + 1])) {
      switches.set(sw, tokens[i + 1]?.value ?? null);
      i += 2;
    } else {
      switches.set(sw, null);
      i += 1;
    }
  }
  return { keyword, positional, switches };
}

/**
 * Single-pass OOXML date picture formatter honoring `'literal'` runs and
 * delegating month/weekday names to `Intl.DateTimeFormat(locale, ...)`.
 */
function formatOoxmlDateMask(
  date: Date,
  mask: string,
  locale?: string,
): string {
  const raw = mask.trim() || "yyyy-MM-dd";
  const fmt = (options: Intl.DateTimeFormatOptions): string =>
    new Intl.DateTimeFormat(locale || undefined, options).format(date);
  const yyyy = String(date.getFullYear());
  const yy = yyyy.slice(-2);
  const monthNum = date.getMonth() + 1;
  const dayNum = date.getDate();

  let out = "";
  let i = 0;
  while (i < raw.length) {
    const ch = raw[i];
    if (ch === "'") {
      i += 1;
      while (i < raw.length && raw[i] !== "'") {
        out += raw[i];
        i += 1;
      }
      if (i < raw.length && raw[i] === "'") i += 1;
      continue;
    }
    const rest = raw.slice(i);
    if (rest.startsWith("yyyy") || rest.startsWith("YYYY")) {
      out += yyyy;
      i += 4;
    } else if (rest.startsWith("yy") || rest.startsWith("YY")) {
      out += yy;
      i += 2;
    } else if (rest.startsWith("MMMM")) {
      out += fmt({ month: "long" });
      i += 4;
    } else if (rest.startsWith("MMM")) {
      out += fmt({ month: "short" });
      i += 3;
    } else if (rest.startsWith("MM")) {
      out += String(monthNum).padStart(2, "0");
      i += 2;
    } else if (ch === "M") {
      out += String(monthNum);
      i += 1;
    } else if (rest.startsWith("dddd") || rest.startsWith("DDDD")) {
      out += fmt({ weekday: "long" });
      i += 4;
    } else if (rest.startsWith("ddd") || rest.startsWith("DDD")) {
      out += fmt({ weekday: "short" });
      i += 3;
    } else if (rest.startsWith("dd") || rest.startsWith("DD")) {
      out += String(dayNum).padStart(2, "0");
      i += 2;
    } else if (ch === "d" || ch === "D") {
      out += String(dayNum);
      i += 1;
    } else {
      out += ch;
      i += 1;
    }
  }
  return out;
}

function extractBookmarkText(
  session: TextDocSession,
  bookmark: TextDocBookmark,
): string {
  const blocks = listOrderedStoryBlocks(session.ydoc, bookmark.startStoryId);
  if (bookmark.startStoryId === bookmark.endStoryId) {
    if (bookmark.startBlockId === bookmark.endBlockId) {
      const aligned = paragraphAlignedText(
        session,
        bookmark.startStoryId,
        bookmark.startBlockId,
      );
      const slice = aligned
        .slice(bookmark.startOffset, bookmark.endOffset)
        .replaceAll("\uFFFC", "")
        .trim();
      if (slice.length > 0) return slice;
      return aligned.replaceAll("\uFFFC", "").trim();
    }
    const startIdx = blocks.findIndex(
      (b) => b.blockId === bookmark.startBlockId,
    );
    const endIdx = blocks.findIndex((b) => b.blockId === bookmark.endBlockId);
    if (startIdx !== -1 && endIdx !== -1 && endIdx >= startIdx) {
      const parts: string[] = [];
      for (let i = startIdx; i <= endIdx; i += 1) {
        const blk = blocks[i];
        if (blk.kind !== "para") continue;
        const full = paragraphAlignedText(
          session,
          bookmark.startStoryId,
          blk.blockId,
        );
        const seg =
          i === startIdx
            ? full.slice(bookmark.startOffset)
            : i === endIdx
              ? full.slice(0, bookmark.endOffset)
              : full;
        const clean = seg.replaceAll("\uFFFC", "").trim();
        if (clean) parts.push(clean);
      }
      return parts.join(" ");
    }
  }
  return paragraphAlignedText(
    session,
    bookmark.startStoryId,
    bookmark.startBlockId,
  )
    .replaceAll("\uFFFC", "")
    .trim();
}

function parseTocLevelRange(
  switches: ReadonlyMap<string, string | null>,
): [number, number] {
  const outlineSpec = switches.get("\\o");
  if (!outlineSpec) return [1, 3];
  const match = /(\d+)\s*-\s*(\d+)/.exec(outlineSpec);
  if (!match) return [1, 3];
  const min = Math.max(1, Math.min(9, Number.parseInt(match[1], 10)));
  const max = Math.max(min, Math.min(9, Number.parseInt(match[2], 10)));
  return [min, max];
}

function findOwningHeaderFooterBand(
  session: TextDocSession,
  storyId: string,
): {
  readonly storyId: string;
  readonly sectionIndex: number;
  readonly kind: TextDocHeaderFooterKind;
  readonly slot: TextDocHeaderFooterSlot;
} | null {
  const sections = listDocumentSections(session.ydoc);
  for (const sec of sections) {
    for (const slot of ["default", "first", "even"] as const) {
      const hId = sec.props.headers[slot];
      if (hId && isStoryDescendantOf(session.ydoc, storyId, hId)) {
        return {
          storyId: hId,
          sectionIndex: sec.sectionIndex,
          kind: "header",
          slot,
        };
      }
      const fId = sec.props.footers[slot];
      if (fId && isStoryDescendantOf(session.ydoc, storyId, fId)) {
        return {
          storyId: fId,
          sectionIndex: sec.sectionIndex,
          kind: "footer",
          slot,
        };
      }
    }
  }
  return null;
}

function resolveInsertionPoint(
  session: TextDocSession,
  activeStoryId: string,
  preferLastParagraph: boolean,
): {
  storyId: string;
  startBlockId: string;
  startOffset: number;
  endBlockId: string;
  endOffset: number;
} | null {
  const storyId = activeStoryId || BODY_STORY_ID;
  const sel = session.selection;
  if (sel && sel.storyId === storyId) {
    if (sel.kind === "text") {
      const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
      return {
        storyId,
        startBlockId: ordered.start.blockId,
        startOffset: ordered.start.offset,
        endBlockId: ordered.end.blockId,
        endOffset: ordered.end.offset,
      };
    }
    if (sel.kind === "object") {
      return {
        storyId,
        startBlockId: sel.blockId,
        startOffset: sel.offset + 1,
        endBlockId: sel.blockId,
        endOffset: sel.offset + 1,
      };
    }
  }

  const paras = listOrderedStoryBlocks(session.ydoc, storyId).filter(
    (b): b is TextDocParaBlock => b.kind === "para",
  );
  if (paras.length > 0) {
    const target = preferLastParagraph ? paras[paras.length - 1] : paras[0];
    const len = paragraphAlignedText(session, storyId, target.blockId).length;
    return {
      storyId,
      startBlockId: target.blockId,
      startOffset: len,
      endBlockId: target.blockId,
      endOffset: len,
    };
  }

  const nested = findFirstParagraphInStoryTree(session.ydoc, storyId);
  if (!nested) return null;
  const len = paragraphAlignedText(
    session,
    nested.storyId,
    nested.blockId,
  ).length;
  return {
    storyId: nested.storyId,
    startBlockId: nested.blockId,
    startOffset: len,
    endBlockId: nested.blockId,
    endOffset: len,
  };
}

/**
 * Insert -> Fields / TOC / Bookmarks / Symbol / Equation ribbon groups
 * (`WD-09b-2`), wiring server TOC/PAGEREF refresh, bookmark navigation,
 * `HYPERLINK` allowlisting, `Insert -> Symbol`, and OMML equations.
 */
export function TextDocInsertFieldsGroup({
  session,
  activeStoryId,
  readonly,
  markupMode,
  showComments,
  workspaceId,
  docId,
  onActivateStory,
  onActivateBand,
}: TextDocInsertGroupProps) {
  const t = useI18n();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const [docTick, setDocTick] = useState(0);
  const [refreshing, setRefreshing] = useState(false);

  const [fieldPopoverOpen, setFieldPopoverOpen] = useState(false);
  const [fieldKind, setFieldKind] = useState<FieldPresetKind>("date");
  const [dateFormat, setDateFormat] = useState("yyyy-MM-dd");
  const [selectedBookmark, setSelectedBookmark] = useState("");
  const [refHyperlink, setRefHyperlink] = useState(true);
  const [seqIdentifier, setSeqIdentifier] = useState("Figure");
  const [hyperlinkUrl, setHyperlinkUrl] = useState("");
  const [fieldError, setFieldError] = useState<string | null>(null);

  const [bookmarkPopoverOpen, setBookmarkPopoverOpen] = useState(false);
  const [bookmarkName, setBookmarkName] = useState("");
  const [bookmarkError, setBookmarkError] = useState<string | null>(null);
  const [equationMenuOpen, setEquationMenuOpen] = useState(false);

  const abortRef = useRef<AbortController | null>(null);
  const disabled = readonly || session.readonly;

  useEffect(() => {
    setDocTick((v) => v + 1);
    const unsub = session.subscribe(() => {
      setDocTick((v) => v + 1);
    });
    return () => {
      unsub();
      abortRef.current?.abort();
      setFieldPopoverOpen(false);
      setBookmarkPopoverOpen(false);
      setEquationMenuOpen(false);
    };
  }, [session]);

  const bookmarks = useMemo(() => {
    void docTick;
    return listWordBookmarks(session.ydoc);
  }, [docTick, session.ydoc]);

  const handleOpenFieldPopover = useCallback(
    (nextOpen: boolean) => {
      if (nextOpen) {
        setFieldError(null);
        const currentBookmarks = listWordBookmarks(session.ydoc);
        if (
          currentBookmarks.length > 0 &&
          !currentBookmarks.some((b) => b.name === selectedBookmark)
        ) {
          setSelectedBookmark(currentBookmarks[0].name);
        } else if (currentBookmarks.length === 0) {
          setSelectedBookmark("");
        }
      }
      setFieldPopoverOpen(nextOpen);
    },
    [selectedBookmark, session.ydoc],
  );

  const handleOpenBookmarkPopover = useCallback((nextOpen: boolean) => {
    if (nextOpen) {
      setBookmarkError(null);
    }
    setBookmarkPopoverOpen(nextOpen);
  }, []);

  const runRefreshFields = useCallback(
    async (silentIfEmpty = false, force = false) => {
      if (disabled) return;
      if (refreshing && !force) return;
      abortRef.current?.abort();
      const controller = new AbortController();
      abortRef.current = controller;
      setRefreshing(true);

      try {
        let serverResult: Awaited<
          ReturnType<typeof refreshTextDocFields>
        > | null = null;
        if (workspaceId && docId) {
          const docEngine = workspace?.engine?.doc;
          if (docEngine && typeof docEngine.waitForSynced === "function") {
            const syncController = new AbortController();
            const timer = setTimeout(
              () => syncController.abort(),
              SYNC_WAIT_TIMEOUT_MS,
            );
            const onOuterAbort = () => syncController.abort();
            controller.signal.addEventListener("abort", onOuterAbort, {
              once: true,
            });
            try {
              await docEngine.waitForSynced(docId, syncController.signal);
            } catch {
              // Proceed with server refresh even if sync wait timed out.
            } finally {
              clearTimeout(timer);
              controller.signal.removeEventListener("abort", onOuterAbort);
            }
          }
          if (controller.signal.aborted) return;
          const timeoutController = new AbortController();
          const reqTimer = setTimeout(
            () => timeoutController.abort(),
            REFRESH_TIMEOUT_MS,
          );
          const onAbort = () => timeoutController.abort();
          controller.signal.addEventListener("abort", onAbort, { once: true });
          try {
            serverResult = await refreshTextDocFields(workspaceId, docId, {
              markupMode,
              showComments,
              signal: timeoutController.signal,
            });
          } finally {
            clearTimeout(reqTimer);
            controller.signal.removeEventListener("abort", onAbort);
          }
        }
        if (controller.signal.aborted) return;

        const { simple, range } = listWordFields(session.ydoc);
        const updates: TextDocRefreshedFieldUpdate[] = [];
        const seqCounters = new Map<string, number>();

        // Partition server `pageRefs` by formatted vs unformatted (`\p` sets
        // `formattedPage: null`) so repeated `PAGEREF` fields for the same
        // bookmark never clobber or misassign across formats.
        const pageRefFormatted = new Map<string, string>();
        const pageRefPlain = new Map<string, string>();
        if (serverResult) {
          for (const pr of serverResult.pageRefs) {
            const key = pr.bookmark.toLowerCase();
            if (
              typeof pr.formattedPage === "string" &&
              pr.formattedPage.trim().length > 0
            ) {
              if (!pageRefFormatted.has(key)) {
                pageRefFormatted.set(key, pr.formattedPage.trim());
              }
            } else if (!pageRefPlain.has(key)) {
              pageRefPlain.set(key, String(pr.pageNumber));
            }
          }
        }

        const buildTocLines = (
          switches: ReadonlyMap<string, string | null>,
        ): TextDocTocEntryUpdate[] => {
          if (!serverResult) return [];
          const [minLvl, maxLvl] = parseTocLevelRange(switches);
          const filtered: TextDocTocEntryUpdate[] = serverResult.tocEntries
            .filter((entry) => entry.level >= minLvl && entry.level <= maxLvl)
            .map((entry) => ({
              text: entry.title,
              level: entry.level,
              pageNumber: String(entry.pageNumber),
              ...(entry.bookmark ? { bookmark: entry.bookmark } : {}),
            }));
          return filtered.length > 0
            ? filtered
            : [
                {
                  text: t["com.myoxus.text-doc.fields.toc-empty"](),
                  level: 1,
                  pageNumber: "",
                },
              ];
        };

        const now = new Date();
        for (const field of simple) {
          const parsed = parseFieldArgs(field.instr);
          const kw = parsed.keyword;
          const firstArg = parsed.positional[0];

          if (kw === "NUMPAGES" && serverResult) {
            updates.push({
              objId: field.objId,
              result: String(Math.max(1, serverResult.pageCount)),
            });
          } else if (kw === "PAGEREF" && firstArg && serverResult) {
            const key = firstArg.toLowerCase();
            const wantsPlain = parsed.switches.has("\\p");
            const resolved = wantsPlain
              ? (pageRefPlain.get(key) ?? pageRefFormatted.get(key))
              : (pageRefFormatted.get(key) ?? pageRefPlain.get(key));
            if (resolved) {
              updates.push({ objId: field.objId, result: resolved });
            }
          } else if (kw === "DATE") {
            const mask = parsed.switches.get("\\@") ?? "yyyy-MM-dd";
            updates.push({
              objId: field.objId,
              result: formatOoxmlDateMask(now, mask, t.language),
            });
          } else if (kw === "REF" && firstArg) {
            const bm = findWordBookmark(session.ydoc, firstArg);
            if (bm) {
              const txt = extractBookmarkText(session, bm);
              if (txt) {
                updates.push({ objId: field.objId, result: txt });
              }
            }
          } else if (kw === "SEQ" && firstArg) {
            const ident = firstArg.toLowerCase();
            const next = (seqCounters.get(ident) ?? 0) + 1;
            seqCounters.set(ident, next);
            updates.push({ objId: field.objId, result: String(next) });
          } else if (kw === "TOC" && field.result === "" && serverResult) {
            updates.push({
              simpleTocObjId: field.objId,
              tocEntries: buildTocLines(parsed.switches),
            });
          }
        }

        if (serverResult) {
          for (const rf of range) {
            const parsed = parseFieldArgs(rf.instr);
            if (parsed.keyword !== "TOC") continue;
            updates.push({
              pairId: rf.pairId,
              tocEntries: buildTocLines(parsed.switches),
            });
          }
        }

        const summary = applyRefreshedFields(
          session.ydoc,
          updates,
          session.localOrigin,
        );
        if (summary.updated > 0) {
          notify({
            title:
              summary.skippedLocked > 0
                ? t["com.myoxus.text-doc.fields.refresh-done-locked"]({
                    count: String(summary.updated),
                    locked: String(summary.skippedLocked),
                  })
                : t["com.myoxus.text-doc.fields.refresh-done"]({
                    count: String(summary.updated),
                  }),
          });
        } else if (!silentIfEmpty) {
          notify({
            title: t["com.myoxus.text-doc.fields.refresh-none"](),
          });
        }
      } catch (err) {
        if (controller.signal.aborted) return;
        if (err instanceof TextDocFieldRefreshHttpError && err.status === 429) {
          notify.error({
            title: t["com.myoxus.text-doc.print.busy-error"](),
          });
        } else {
          notify.error({
            title: t["com.myoxus.common.operation-failed"](),
          });
        }
      } finally {
        if (abortRef.current === controller) {
          abortRef.current = null;
          setRefreshing(false);
        }
      }
    },
    [
      disabled,
      docId,
      markupMode,
      refreshing,
      session,
      showComments,
      t,
      workspace,
      workspaceId,
    ],
  );

  const handleInsertToc = useCallback(() => {
    if (disabled) return;
    // Always insert TOC into the main document body (never inside H/F/note/cell).
    const point = resolveInsertionPoint(session, BODY_STORY_ID, false);
    if (!point) return;

    const tocInstr = buildFieldInstruction({
      kind: "toc",
      minLevel: 1,
      maxLevel: 3,
    });
    session.transactLocal(() => {
      let tocBlockId = point.endBlockId;
      const currentText = paragraphAlignedText(
        session,
        BODY_STORY_ID,
        point.endBlockId,
      ).trim();
      if (currentText.length > 0) {
        const created = insertParagraph(session.ydoc, BODY_STORY_ID, {
          afterBlockId: point.endBlockId,
          origin: session.localOrigin,
        });
        tocBlockId = created.blockId;
      }

      insertWordRangeField(
        session.ydoc,
        BODY_STORY_ID,
        tocBlockId,
        0,
        tocBlockId,
        0,
        {
          instr: tocInstr,
          initialResultText: t["com.myoxus.text-doc.fields.toc-placeholder"](),
          origin: session.localOrigin,
        },
      );
    });
    void runRefreshFields(true, true);
  }, [disabled, runRefreshFields, session, t]);

  const handleInsertFieldSubmit = useCallback(() => {
    if (disabled) return;
    setFieldError(null);

    let preset: TextDocFieldPreset;
    let initialResult = "";

    switch (fieldKind) {
      case "page":
        preset = { kind: "page" };
        initialResult = "1";
        break;
      case "numpages":
        preset = { kind: "numpages" };
        initialResult = "1";
        break;
      case "date": {
        const mask = dateFormat.trim() || "yyyy-MM-dd";
        preset = { kind: "date", format: mask };
        initialResult = formatOoxmlDateMask(new Date(), mask, t.language);
        break;
      }
      case "ref": {
        const bm = normalizeBookmarkName(selectedBookmark);
        if (!bm) {
          setFieldError(t["com.myoxus.text-doc.fields.no-bookmarks"]());
          return;
        }
        preset = { kind: "ref", bookmark: bm, hyperlink: refHyperlink };
        const found = findWordBookmark(session.ydoc, bm);
        initialResult = (found && extractBookmarkText(session, found)) || bm;
        break;
      }
      case "pageref": {
        const bm = normalizeBookmarkName(selectedBookmark);
        if (!bm) {
          setFieldError(t["com.myoxus.text-doc.fields.no-bookmarks"]());
          return;
        }
        preset = { kind: "pageref", bookmark: bm, hyperlink: refHyperlink };
        initialResult = "1";
        break;
      }
      case "seq": {
        const ident = seqIdentifier.trim().replace(/[^A-Za-z0-9_]/g, "");
        if (!ident) {
          setFieldError(t["com.myoxus.text-doc.fields.seq-identifier"]());
          return;
        }
        preset = { kind: "seq", identifier: ident };
        const existingSeqCount = listWordFields(session.ydoc).simple.filter(
          (f) => {
            const parsed = parseFieldArgs(f.instr);
            return (
              parsed.keyword === "SEQ" &&
              (parsed.positional[0] ?? "").toLowerCase() === ident.toLowerCase()
            );
          },
        ).length;
        initialResult = String(existingSeqCount + 1);
        break;
      }
      case "hyperlink": {
        const trimmedUrl = hyperlinkUrl.trim();
        let instr: string;
        try {
          instr = buildFieldInstruction({
            kind: "hyperlink",
            url: trimmedUrl,
          });
        } catch {
          setFieldError(t["com.myoxus.text-doc.fields.hyperlink-invalid"]());
          return;
        }
        const checked = sanitizeFieldInstruction(instr);
        if (!checked.ok) {
          setFieldError(t["com.myoxus.text-doc.fields.hyperlink-invalid"]());
          return;
        }
        preset = { kind: "hyperlink", url: trimmedUrl };
        initialResult = trimmedUrl;
        break;
      }
    }

    const instr = buildFieldInstruction(preset);
    const point = resolveInsertionPoint(session, activeStoryId, true);
    if (!point) return;

    const attrs = getResolvedTypingAttrsAt(
      session,
      point.storyId,
      point.endBlockId,
      point.endOffset,
    );
    const inserted = insertWordField(
      session.ydoc,
      point.storyId,
      point.endBlockId,
      point.endOffset,
      {
        instr,
        result: initialResult,
        attrs,
        origin: session.localOrigin,
      },
    );

    setFieldPopoverOpen(false);
    setHyperlinkUrl("");
    const nextOffset = inserted.offset + 1;
    session.setSelection({
      kind: "text",
      storyId: point.storyId,
      anchor: { blockId: point.endBlockId, offset: nextOffset },
      focus: { blockId: point.endBlockId, offset: nextOffset },
    });
    requestAnimationFrame(() =>
      focusWordStoryBlock(session, point.storyId, point.endBlockId, nextOffset),
    );
  }, [
    activeStoryId,
    dateFormat,
    disabled,
    fieldKind,
    hyperlinkUrl,
    refHyperlink,
    selectedBookmark,
    seqIdentifier,
    session,
    t,
  ]);

  const handleAddBookmark = useCallback(() => {
    if (disabled) return;
    setBookmarkError(null);
    const normalized = normalizeBookmarkName(bookmarkName);
    if (!normalized) {
      setBookmarkError(t["com.myoxus.text-doc.fields.bookmark-invalid"]());
      return;
    }
    if (findWordBookmark(session.ydoc, normalized)) {
      setBookmarkError(t["com.myoxus.text-doc.fields.bookmark-duplicate"]());
      return;
    }
    const point = resolveInsertionPoint(session, activeStoryId, true);
    if (!point) return;

    try {
      insertWordBookmark(
        session.ydoc,
        point.storyId,
        point.startBlockId,
        point.startOffset,
        point.endBlockId,
        point.endOffset,
        normalized,
        { origin: session.localOrigin },
      );
      setBookmarkName("");
      setSelectedBookmark(normalized);
    } catch {
      setBookmarkError(t["com.myoxus.text-doc.fields.bookmark-invalid"]());
    }
  }, [activeStoryId, bookmarkName, disabled, session, t]);

  const handleJumpBookmark = useCallback(
    (bm: TextDocBookmark) => {
      setBookmarkPopoverOpen(false);
      if (isStoryInsideHeaderOrFooter(session.ydoc, bm.startStoryId)) {
        const band = findOwningHeaderFooterBand(session, bm.startStoryId);
        if (band) {
          onActivateBand?.(band, bm.startStoryId);
        }
      } else {
        onActivateStory?.(bm.startStoryId);
      }
      requestAnimationFrame(() => {
        focusWordStoryBlock(
          session,
          bm.startStoryId,
          bm.startBlockId,
          bm.startOffset + 1,
        );
        openSafeWordDrawingLink(`#${bm.name}`, null);
      });
    },
    [onActivateBand, onActivateStory, session],
  );

  const handleDeleteBookmark = useCallback(
    (bm: TextDocBookmark) => {
      if (disabled) return;
      deleteWordBookmark(session.ydoc, bm.pairId, session.localOrigin);
    },
    [disabled, session],
  );

  const handleInsertEquation = useCallback(
    (display: boolean) => {
      setEquationMenuOpen(false);
      if (disabled) return;
      const storyId = activeStoryId || BODY_STORY_ID;
      let targetStoryId = storyId;
      let targetBlockId: string | null = null;
      let targetOffset = 0;
      let initialLinear = "x^2 + y^2 = r^2";
      let inserted: { objId: string; offset: number } | null = null;

      session.transactLocal(() => {
        const sel = session.selection;
        if (sel && sel.storyId === storyId) {
          if (sel.kind === "text") {
            const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
            if (
              ordered.start.blockId === ordered.end.blockId &&
              ordered.end.offset > ordered.start.offset
            ) {
              const selectedSlice = paragraphAlignedText(
                session,
                storyId,
                ordered.start.blockId,
              )
                .slice(ordered.start.offset, ordered.end.offset)
                .replaceAll("\uFFFC", "")
                .trim();
              if (selectedSlice.length > 0 && selectedSlice.length <= 200) {
                initialLinear = selectedSlice;
              }
              const collapsed = deleteTextSelectionInSession(
                session,
                storyId,
                sel,
              );
              targetBlockId = collapsed.blockId;
              targetOffset = collapsed.offset;
            } else {
              targetBlockId = ordered.end.blockId;
              targetOffset = ordered.end.offset;
            }
          } else if (sel.kind === "object") {
            targetBlockId = sel.blockId;
            targetOffset = sel.offset + 1;
          }
        }

        if (!targetBlockId) {
          const point = resolveInsertionPoint(session, storyId, true);
          if (!point) return;
          targetStoryId = point.storyId;
          targetBlockId = point.endBlockId;
          targetOffset = point.endOffset;
        }

        const attrs = getResolvedTypingAttrsAt(
          session,
          targetStoryId,
          targetBlockId,
          targetOffset,
        );
        inserted = insertWordEquation(
          session.ydoc,
          targetStoryId,
          targetBlockId,
          targetOffset,
          {
            linear: initialLinear,
            latex: initialLinear,
            display,
            attrs,
            origin: session.localOrigin,
          },
        );
      });

      if (!inserted || !targetBlockId) return;
      const committed = inserted as { objId: string; offset: number };
      requestAutoOpenWordEquation(committed.objId);
      session.setSelection({
        kind: "object",
        storyId: targetStoryId,
        blockId: targetBlockId,
        offset: committed.offset,
        objId: committed.objId,
      });
    },
    [activeStoryId, disabled, session],
  );

  const fieldTypeOptions = [
    { value: "page", label: t["com.myoxus.text-doc.fields.type.page"]() },
    {
      value: "numpages",
      label: t["com.myoxus.text-doc.fields.type.numpages"](),
    },
    { value: "date", label: t["com.myoxus.text-doc.fields.type.date"]() },
    { value: "ref", label: t["com.myoxus.text-doc.fields.type.ref"]() },
    { value: "pageref", label: t["com.myoxus.text-doc.fields.type.pageref"]() },
    { value: "seq", label: t["com.myoxus.text-doc.fields.type.seq"]() },
    {
      value: "hyperlink",
      label: t["com.myoxus.text-doc.fields.type.hyperlink"](),
    },
  ];

  const bookmarkOptions = bookmarks.map((b) => ({
    value: b.name,
    label: b.name,
  }));

  return (
    <>
      <ToolbarRibbonGroup label={t["com.myoxus.text-doc.fields.group"]()}>
        <Group gap="2xs" wrap="nowrap">
          <Button
            size="compact"
            variant="plain"
            prefix={<TocIcon />}
            disabled={disabled}
            data-testid="text-doc-insert-toc-btn"
            onMouseDown={keepEditorFocus}
            onClick={handleInsertToc}
          >
            {t["com.myoxus.header.menu.toc"]()}
          </Button>
          <Popover
            open={bookmarkPopoverOpen}
            returnFocus={false}
            onOpenChange={handleOpenBookmarkPopover}
          >
            <PopoverTarget>
              <Button
                size="compact"
                variant="plain"
                prefix={<BookmarkIcon />}
                disabled={disabled && bookmarks.length === 0}
                data-testid="text-doc-insert-bookmark-btn"
                onMouseDown={keepEditorFocus}
                onClick={() => handleOpenBookmarkPopover(!bookmarkPopoverOpen)}
              >
                {t["com.myoxus.text-doc.fields.bookmark"]()}
              </Button>
            </PopoverTarget>
            <PopoverContent
              className="text-doc-field-popover"
              data-testid="text-doc-bookmark-popover"
            >
              <Stack gap="sm">
                <MyoxusText typographySlot="label-compact">
                  {t["com.myoxus.text-doc.fields.bookmark"]()}
                </MyoxusText>
                {!disabled ? (
                  <Group gap="xs" align="flex-end" wrap="nowrap">
                    <Input
                      label={t["com.myoxus.common.name"]()}
                      value={bookmarkName}
                      maxLength={40}
                      block
                      data-testid="text-doc-bookmark-name-input"
                      onChange={(val) => {
                        setBookmarkName(val);
                        if (bookmarkError) setBookmarkError(null);
                      }}
                      onEnter={handleAddBookmark}
                    />
                    <Button
                      size="compact"
                      variant="primary"
                      disabled={bookmarkName.trim().length === 0}
                      data-testid="text-doc-bookmark-add-btn"
                      onClick={handleAddBookmark}
                    >
                      {t["com.myoxus.common.add"]()}
                    </Button>
                  </Group>
                ) : null}

                {bookmarkError ? (
                  <SettingsNotice
                    tone="error"
                    data-testid="text-doc-bookmark-error"
                  >
                    {bookmarkError}
                  </SettingsNotice>
                ) : null}

                <Divider />

                {bookmarks.length === 0 ? (
                  <MyoxusText typographySlot="caption" tone="secondary">
                    {t["com.myoxus.text-doc.fields.bookmark-empty"]()}
                  </MyoxusText>
                ) : (
                  <Stack gap="2xs" className="text-doc-bookmark-list">
                    {bookmarks.map((bm) => (
                      <div
                        key={bm.pairId}
                        className="text-doc-bookmark-row"
                        data-testid={`text-doc-bookmark-item-${bm.name}`}
                      >
                        <Button
                          size="compact"
                          variant="plain"
                          data-testid={`text-doc-bookmark-goto-${bm.name}`}
                          onClick={() => handleJumpBookmark(bm)}
                        >
                          {bm.name}
                        </Button>
                        {!disabled ? (
                          <Tooltip content={t["Delete"]()}>
                            <IconButton
                              size="compact"
                              variant="plain"
                              aria-label={`${t["Delete"]()} ${bm.name}`}
                              data-testid={`text-doc-bookmark-delete-${bm.name}`}
                              onClick={() => handleDeleteBookmark(bm)}
                            >
                              <DeleteIcon />
                            </IconButton>
                          </Tooltip>
                        ) : null}
                      </div>
                    ))}
                  </Stack>
                )}
              </Stack>
            </PopoverContent>
          </Popover>
        </Group>

        <Group gap="2xs" wrap="nowrap">
          <Popover
            open={fieldPopoverOpen}
            returnFocus={false}
            onOpenChange={handleOpenFieldPopover}
          >
            <PopoverTarget>
              <Button
                size="compact"
                variant="plain"
                prefix={<CodeIcon />}
                disabled={disabled}
                data-testid="text-doc-insert-field-btn"
                onMouseDown={keepEditorFocus}
                onClick={() => handleOpenFieldPopover(!fieldPopoverOpen)}
              >
                {t["com.myoxus.text-doc.object.field"]()}
              </Button>
            </PopoverTarget>
            <PopoverContent
              className="text-doc-field-popover"
              data-testid="text-doc-insert-field-popover"
            >
              <Stack gap="sm">
                <MyoxusText typographySlot="label-compact">
                  {t["com.myoxus.text-doc.fields.insert-field"]()}
                </MyoxusText>
                <Select
                  label={t["com.myoxus.text-doc.fields.type"]()}
                  value={fieldKind}
                  block
                  data={fieldTypeOptions}
                  data-testid="text-doc-field-type-select"
                  onChange={(val) => {
                    if (val) {
                      setFieldKind(val as FieldPresetKind);
                      setFieldError(null);
                    }
                  }}
                />

                {fieldKind === "date" ? (
                  <Input
                    label={t["com.myoxus.text-doc.fields.date-format"]()}
                    value={dateFormat}
                    block
                    data-testid="text-doc-field-date-format-input"
                    onChange={(val) => setDateFormat(val)}
                    onEnter={handleInsertFieldSubmit}
                  />
                ) : null}

                {fieldKind === "ref" || fieldKind === "pageref" ? (
                  bookmarks.length > 0 ? (
                    <Stack gap="xs">
                      <Select
                        label={t[
                          "com.myoxus.text-doc.fields.bookmark-target"
                        ]()}
                        value={selectedBookmark}
                        block
                        data={bookmarkOptions}
                        data-testid="text-doc-field-bookmark-select"
                        onChange={(val) => {
                          if (val) setSelectedBookmark(val);
                        }}
                      />
                      <Checkbox
                        size="xs"
                        checked={refHyperlink}
                        label={t[
                          "com.myoxus.text-doc.fields.hyperlink-as-link"
                        ]()}
                        data-testid="text-doc-field-ref-hyperlink"
                        onChange={(_ev, checked) => setRefHyperlink(checked)}
                      />
                    </Stack>
                  ) : (
                    <SettingsNotice tone="info">
                      {t["com.myoxus.text-doc.fields.no-bookmarks"]()}
                    </SettingsNotice>
                  )
                ) : null}

                {fieldKind === "seq" ? (
                  <Input
                    label={t["com.myoxus.text-doc.fields.seq-identifier"]()}
                    value={seqIdentifier}
                    block
                    data-testid="text-doc-field-seq-input"
                    onChange={(val) => setSeqIdentifier(val)}
                    onEnter={handleInsertFieldSubmit}
                  />
                ) : null}

                {fieldKind === "hyperlink" ? (
                  <Input
                    label={t["com.myoxus.text-doc.fields.hyperlink-url"]()}
                    value={hyperlinkUrl}
                    block
                    data-testid="text-doc-field-hyperlink-input"
                    onChange={(val) => {
                      setHyperlinkUrl(val);
                      if (fieldError) setFieldError(null);
                    }}
                    onEnter={handleInsertFieldSubmit}
                  />
                ) : null}

                {fieldError ? (
                  <SettingsNotice
                    tone="error"
                    data-testid="text-doc-field-error"
                  >
                    {fieldError}
                  </SettingsNotice>
                ) : null}

                <Group justify="flex-end" gap="xs">
                  <Button
                    size="compact"
                    variant="primary"
                    disabled={
                      disabled ||
                      ((fieldKind === "ref" || fieldKind === "pageref") &&
                        bookmarks.length === 0)
                    }
                    data-testid="text-doc-insert-field-submit"
                    onClick={handleInsertFieldSubmit}
                  >
                    {t["com.myoxus.common.insert"]()}
                  </Button>
                </Group>
              </Stack>
            </PopoverContent>
          </Popover>

          <Button
            size="compact"
            variant="plain"
            prefix={<RefreshCwIcon />}
            disabled={disabled || refreshing}
            aria-busy={refreshing}
            data-testid="text-doc-refresh-fields-btn"
            onMouseDown={keepEditorFocus}
            onClick={() => void runRefreshFields(false)}
          >
            {t["com.myoxus.text-doc.fields.refresh"]()}
          </Button>
        </Group>
      </ToolbarRibbonGroup>

      <ToolbarRibbonGroup
        label={t["com.myoxus.icon-picker.emoji-group.symbols"]()}
      >
        <Group gap="2xs" wrap="nowrap">
          <TextDocSymbolPicker
            session={session}
            activeStoryId={activeStoryId}
            readonly={readonly}
          />
        </Group>
        <Group gap="2xs" wrap="nowrap">
          <Menu
            rootOptions={{
              open: equationMenuOpen,
              onOpenChange: setEquationMenuOpen,
              returnFocus: false,
            }}
            items={
              <>
                <MenuItem
                  data-testid="text-doc-insert-equation-inline"
                  onSelect={() => handleInsertEquation(false)}
                >
                  {t["com.myoxus.editor.slash.inline-equation"]()}
                </MenuItem>
                <MenuItem
                  data-testid="text-doc-insert-equation-display"
                  onSelect={() => handleInsertEquation(true)}
                >
                  {t["com.myoxus.text-doc.fields.equation-display"]()}
                </MenuItem>
              </>
            }
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<MathPanelIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled}
              data-testid="text-doc-insert-equation-btn"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.editor.slash.equation"]()}
            </Button>
          </Menu>
        </Group>
      </ToolbarRibbonGroup>
    </>
  );
}
