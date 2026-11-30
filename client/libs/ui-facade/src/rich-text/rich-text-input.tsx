// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import {
  ActionIcon,
  Box,
  Button,
  Divider,
  Group,
  Paper,
  Popover,
  Stack,
  TextInput,
  Tooltip,
  Typography,
} from "@mantine/core";
import { useI18n } from "@myoxus/i18n";
import {
  BoldIcon,
  CodeIcon,
  ItalicIcon,
  LinkIcon,
  RedoIcon,
  StrikeThroughIcon,
  UndoIcon,
  UnlinkIcon,
} from "@myoxus/icons/react";
import {
  type ClipboardEvent,
  type FocusEventHandler,
  type KeyboardEvent as ReactKeyboardEvent,
  type MouseEvent as ReactMouseEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import {
  classifyRichTextKeyDown,
  extractDocumentFromDom,
  parseHtmlClipboardToDocument,
  readDomSelection,
  readStaticRangeSelection,
  syncEditableSurfaceDom,
  writeDomSelection,
} from "./dom-selection";
import {
  type CanonicalInlineNode,
  type CanonicalRichTextDocument,
  type CanonicalRichTextMark,
  EMPTY_RICH_TEXT_DOCUMENT,
  type MyoxusRichTextDocument,
  type MyoxusRichTextFormatMarkType,
  type RichTextDeleteGranularity,
  type RichTextSelection,
  canonicalRichTextDocument,
  clampSelection,
  deleteSelection,
  extractPlainTextInRange,
  getActiveMarksState,
  getDocumentLength,
  insertDocumentFragmentAt,
  insertHardBreakAt,
  insertTextAt,
  normalizeRichTextLinkHref,
  selectionBounds,
  setLinkOnSelection,
  splitParagraphAt,
  toggleFormatMarkOnSelection,
  unsetLinkOnSelection,
} from "./model";

export type RichTextInputLabels = {
  boldControlLabel?: string;
  italicControlLabel?: string;
  strikeControlLabel?: string;
  codeControlLabel?: string;
  linkControlLabel?: string;
  unlinkControlLabel?: string;
  undoControlLabel?: string;
  redoControlLabel?: string;
  linkEditorInputLabel?: string;
  linkEditorInputPlaceholder?: string;
  linkEditorSave?: string;
};

export type RichTextInputProps = {
  "aria-label": string;
  autoFocus?: boolean;
  /** Non-destructive save/pending lock; keeps `[contenteditable]` mounted and preserves focus/caret. */
  busy?: boolean;
  labels?: RichTextInputLabels;
  readOnly?: boolean;
  /** Native Mantine content presentation without input chrome; used with readOnly. */
  unstyled?: boolean;
  value: MyoxusRichTextDocument;
  onChange: (value: MyoxusRichTextDocument) => void;
  onFocus?: FocusEventHandler<HTMLDivElement>;
};

type HistoryEntry = {
  doc: CanonicalRichTextDocument;
  selection: RichTextSelection;
};

type HistoryCommitKind = "typing" | "discrete";

const MAX_HISTORY_ENTRIES = 100;
const TYPING_COALESCE_WINDOW_MS = 800;
const LINK_PLACEHOLDER_DEFAULT = "https://example.com/";
const RICH_TEXT_SURFACE_STYLES = {
  root: {
    overflowWrap: "break-word" as const,
    whiteSpace: "pre-wrap" as const,
  },
};

function readI18nMessage(i18n: unknown, key: string, fallback: string): string {
  if (!i18n || typeof i18n !== "object") return fallback;
  const entry = (i18n as Record<string, unknown>)[key];
  if (typeof entry !== "function") return fallback;
  try {
    const resolved = (entry as () => unknown)();
    return typeof resolved === "string" &&
      resolved.length > 0 &&
      resolved !== key
      ? resolved
      : fallback;
  } catch {
    return fallback;
  }
}

function useResolvedRichTextLabels(
  overrides?: RichTextInputLabels,
): Required<RichTextInputLabels> {
  const i18n = useI18n();
  return useMemo(
    () => ({
      boldControlLabel:
        overrides?.boldControlLabel ??
        readI18nMessage(i18n, "com.myoxus.database.rich-text.bold", "Bold"),
      italicControlLabel:
        overrides?.italicControlLabel ??
        readI18nMessage(i18n, "com.myoxus.database.rich-text.italic", "Italic"),
      strikeControlLabel:
        overrides?.strikeControlLabel ??
        readI18nMessage(
          i18n,
          "com.myoxus.database.rich-text.strike",
          "Strikethrough",
        ),
      codeControlLabel:
        overrides?.codeControlLabel ??
        readI18nMessage(
          i18n,
          "com.myoxus.database.rich-text.code",
          "Inline code",
        ),
      linkControlLabel:
        overrides?.linkControlLabel ??
        readI18nMessage(i18n, "com.myoxus.database.rich-text.link", "Add link"),
      unlinkControlLabel:
        overrides?.unlinkControlLabel ??
        readI18nMessage(
          i18n,
          "com.myoxus.database.rich-text.unlink",
          "Remove link",
        ),
      undoControlLabel:
        overrides?.undoControlLabel ??
        readI18nMessage(i18n, "com.myoxus.database.rich-text.undo", "Undo"),
      redoControlLabel:
        overrides?.redoControlLabel ??
        readI18nMessage(i18n, "com.myoxus.database.rich-text.redo", "Redo"),
      linkEditorInputLabel:
        overrides?.linkEditorInputLabel ??
        readI18nMessage(
          i18n,
          "com.myoxus.database.rich-text.link-url",
          "Link URL",
        ),
      linkEditorInputPlaceholder:
        overrides?.linkEditorInputPlaceholder ?? LINK_PLACEHOLDER_DEFAULT,
      linkEditorSave:
        overrides?.linkEditorSave ?? readI18nMessage(i18n, "Save", "Save"),
    }),
    [i18n, overrides],
  );
}

function renderReadOnlyInlineNode(
  node: CanonicalInlineNode,
  key: string,
): ReactNode {
  if (node.type === "hardBreak") {
    return <br key={key} data-rt-hard-break="true" />;
  }
  let content: ReactNode = node.text;
  for (const mark of node.marks ?? []) {
    if (mark.type === "code") {
      content = <code>{content}</code>;
    } else if (mark.type === "strike") {
      content = <s>{content}</s>;
    } else if (mark.type === "italic") {
      content = <em>{content}</em>;
    } else if (mark.type === "bold") {
      content = <strong>{content}</strong>;
    } else if (mark.type === "link") {
      content = (
        <a href={mark.attrs.href} target="_blank" rel="noopener noreferrer">
          {content}
        </a>
      );
    }
  }
  return <span key={key}>{content}</span>;
}

function renderReadOnlyDocument(doc: CanonicalRichTextDocument): ReactNode {
  return doc.content.map((paragraph, pIndex) => {
    const children = paragraph.content ?? [];
    if (children.length === 0) {
      return <p key={pIndex} data-rt-p={pIndex} />;
    }
    return (
      <p key={pIndex} data-rt-p={pIndex}>
        {children.map((child, cIndex) =>
          renderReadOnlyInlineNode(child, `${pIndex}-${cIndex}`),
        )}
      </p>
    );
  });
}

function preventToolbarBlur(event: ReactMouseEvent<HTMLButtonElement>) {
  event.preventDefault();
}

/**
 * Dependency-free AGPL inline RichText editor on native Mantine primitives.
 * Owns canonical serialization, in-place DOM/selection synchronization, IME
 * safety, grapheme/word/line deletion, schema-filtered HTML paste, coalesced
 * Undo/Redo history, and accessible Mantine toolbar chrome.
 */
export function RichTextInput({
  "aria-label": ariaLabel,
  autoFocus = false,
  busy = false,
  labels,
  onChange,
  onFocus,
  readOnly = false,
  unstyled = false,
  value,
}: RichTextInputProps) {
  const resolvedLabels = useResolvedRichTextLabels(labels);
  const initialDoc = useMemo(
    () => canonicalRichTextDocument(value ?? EMPTY_RICH_TEXT_DOCUMENT),
    // Initial snapshot only; controlled updates are synchronized via useEffect.
    // eslint-disable-next-line react-hooks/exhaustive-deps
    [],
  );

  const [doc, setDoc] = useState<CanonicalRichTextDocument>(initialDoc);
  const [selection, setSelection] = useState<RichTextSelection>(() => {
    const len = getDocumentLength(initialDoc);
    return { anchor: len, focus: len };
  });
  const [storedMarks, setStoredMarks] = useState<
    CanonicalRichTextMark[] | null
  >(null);
  const [historyMeta, setHistoryMeta] = useState({
    canUndo: false,
    canRedo: false,
  });
  const [linkPopoverOpen, setLinkPopoverOpen] = useState(false);
  const [linkUrlDraft, setLinkUrlDraft] = useState("");
  const [linkUrlError, setLinkUrlError] = useState(false);

  const surfaceRef = useRef<HTMLDivElement>(null);
  const linkInputRef = useRef<HTMLInputElement>(null);
  const linkSaveButtonRef = useRef<HTMLButtonElement>(null);

  const docRef = useRef(doc);
  docRef.current = doc;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const storedMarksRef = useRef(storedMarks);
  storedMarksRef.current = storedMarks;
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;
  const busyRef = useRef(busy);
  busyRef.current = busy;

  const isComposingRef = useRef(false);
  const didAutoFocusRef = useRef(false);
  const pendingSelectionSyncRef = useRef(false);
  const linkSelectionRef = useRef<RichTextSelection>(selection);
  const lastSerializedDocRef = useRef(JSON.stringify(initialDoc));
  const lastHistoryBurstRef = useRef<{
    kind: HistoryCommitKind;
    timestamp: number;
  } | null>(null);

  // History lives at top-level RichTextInput so transient saving locks preserve
  // undo/redo, while external server/conflict reloads clear stale history.
  const undoStackRef = useRef<HistoryEntry[]>([]);
  const redoStackRef = useRef<HistoryEntry[]>([]);

  const syncHistoryMeta = useCallback(() => {
    setHistoryMeta({
      canUndo: undoStackRef.current.length > 0,
      canRedo: redoStackRef.current.length > 0,
    });
  }, []);

  const readCurrentSelection = useCallback((): RichTextSelection => {
    const len = getDocumentLength(docRef.current);
    const current = readDomSelection(
      surfaceRef.current,
      len,
      selectionRef.current,
    );
    selectionRef.current = current;
    return current;
  }, []);

  const commitDocument = useCallback(
    (
      nextDoc: CanonicalRichTextDocument,
      nextSelection: RichTextSelection,
      options: {
        recordHistory?: boolean;
        historyKind?: HistoryCommitKind;
        previousDoc?: CanonicalRichTextDocument;
        previousSelection?: RichTextSelection;
        emitChange?: boolean;
        clearStoredMarks?: boolean;
      } = {},
    ) => {
      const {
        recordHistory = true,
        historyKind = "discrete",
        previousDoc = docRef.current,
        previousSelection = selectionRef.current,
        emitChange = true,
        clearStoredMarks = true,
      } = options;

      const canonical = canonicalRichTextDocument(nextDoc);
      const clampedSel = clampSelection(
        nextSelection,
        getDocumentLength(canonical),
      );
      const serialized = JSON.stringify(canonical);

      if (recordHistory) {
        const now = Date.now();
        const prevBurst = lastHistoryBurstRef.current;
        const canCoalesce =
          historyKind === "typing" &&
          prevBurst?.kind === "typing" &&
          now - prevBurst.timestamp <= TYPING_COALESCE_WINDOW_MS &&
          undoStackRef.current.length > 0;

        if (!canCoalesce) {
          undoStackRef.current = [
            ...undoStackRef.current.slice(-(MAX_HISTORY_ENTRIES - 1)),
            { doc: previousDoc, selection: previousSelection },
          ];
        }
        redoStackRef.current = [];
        lastHistoryBurstRef.current = { kind: historyKind, timestamp: now };
        syncHistoryMeta();
      } else {
        lastHistoryBurstRef.current = null;
      }

      docRef.current = canonical;
      selectionRef.current = clampedSel;
      lastSerializedDocRef.current = serialized;
      pendingSelectionSyncRef.current = true;

      if (clearStoredMarks) {
        storedMarksRef.current = null;
        setStoredMarks(null);
      }

      setDoc(canonical);
      setSelection(clampedSel);

      if (emitChange) {
        onChangeRef.current(canonical);
      }
    },
    [syncHistoryMeta],
  );

  // Synchronize external/server value resets and clear stale undo/redo stacks.
  useEffect(() => {
    const incoming = canonicalRichTextDocument(
      value ?? EMPTY_RICH_TEXT_DOCUMENT,
    );
    const incomingSerialized = JSON.stringify(incoming);
    if (incomingSerialized === lastSerializedDocRef.current) return;

    const nextLen = getDocumentLength(incoming);
    const nextSel = clampSelection(selectionRef.current, nextLen);
    docRef.current = incoming;
    selectionRef.current = nextSel;
    lastSerializedDocRef.current = incomingSerialized;
    storedMarksRef.current = null;
    undoStackRef.current = [];
    redoStackRef.current = [];
    lastHistoryBurstRef.current = null;
    pendingSelectionSyncRef.current = true;
    setStoredMarks(null);
    setDoc(incoming);
    setSelection(nextSel);
    syncHistoryMeta();
  }, [syncHistoryMeta, value]);

  // Reconcile mounted `[contenteditable]` DOM in place (no remounting) and
  // restore exact caret/selection offsets synchronously after commits.
  useLayoutEffect(() => {
    if (readOnly) return;
    const surface = surfaceRef.current;
    if (!surface || isComposingRef.current) return;
    syncEditableSurfaceDom(surface, doc, !busy);
    if (pendingSelectionSyncRef.current) {
      pendingSelectionSyncRef.current = false;
      writeDomSelection(surface, selectionRef.current);
    }
  }, [busy, doc, readOnly, selection]);

  // Autofocus once on initial editable mount (never jump caret on later flips).
  useEffect(() => {
    if (!autoFocus || readOnly || didAutoFocusRef.current) return;
    const surface = surfaceRef.current;
    if (!surface) return;
    didAutoFocusRef.current = true;
    const end = getDocumentLength(docRef.current);
    const endSel = { anchor: end, focus: end };
    selectionRef.current = endSel;
    setSelection(endSel);
    surface.focus();
    writeDomSelection(surface, endSel, true);
  }, [autoFocus, readOnly]);

  // Focus the Link URL input whenever the Link popover opens.
  useEffect(() => {
    if (!linkPopoverOpen) return;
    const focusInput = () => {
      linkInputRef.current?.focus();
      linkInputRef.current?.select?.();
    };
    focusInput();
    const raf =
      typeof requestAnimationFrame === "function"
        ? requestAnimationFrame(focusInput)
        : 0;
    return () => {
      if (raf && typeof cancelAnimationFrame === "function") {
        cancelAnimationFrame(raf);
      }
    };
  }, [linkPopoverOpen]);

  // Track user caret/selection changes inside the editable surface.
  useEffect(() => {
    if (readOnly) return;
    const handleSelectionChange = () => {
      const surface = surfaceRef.current;
      if (!surface || isComposingRef.current) return;
      const domSel = window.getSelection();
      if (!domSel || domSel.rangeCount === 0) return;
      if (
        !domSel.anchorNode ||
        !domSel.focusNode ||
        !surface.contains(domSel.anchorNode) ||
        !surface.contains(domSel.focusNode)
      ) {
        return;
      }
      const next = readDomSelection(
        surface,
        getDocumentLength(docRef.current),
        selectionRef.current,
      );
      if (
        next.anchor !== selectionRef.current.anchor ||
        next.focus !== selectionRef.current.focus
      ) {
        selectionRef.current = next;
        storedMarksRef.current = null;
        setStoredMarks(null);
        setSelection(next);
      }
    };
    document.addEventListener("selectionchange", handleSelectionChange);
    return () => {
      document.removeEventListener("selectionchange", handleSelectionChange);
    };
  }, [readOnly]);

  const restoreSurfaceFocusAndSelection = useCallback(
    (targetSelection: RichTextSelection) => {
      const surface = surfaceRef.current;
      if (!surface) return;
      const clamped = clampSelection(
        targetSelection,
        getDocumentLength(docRef.current),
      );
      selectionRef.current = clamped;
      pendingSelectionSyncRef.current = true;
      setSelection(clamped);
      surface.focus();
      writeDomSelection(surface, clamped, true);
    },
    [],
  );

  const handleUndo = useCallback(() => {
    if (busyRef.current) return;
    const previous = undoStackRef.current.pop();
    if (!previous) return;
    redoStackRef.current.push({
      doc: docRef.current,
      selection: readCurrentSelection(),
    });
    syncHistoryMeta();
    commitDocument(previous.doc, previous.selection, {
      recordHistory: false,
      emitChange: true,
    });
  }, [commitDocument, readCurrentSelection, syncHistoryMeta]);

  const handleRedo = useCallback(() => {
    if (busyRef.current) return;
    const next = redoStackRef.current.pop();
    if (!next) return;
    undoStackRef.current.push({
      doc: docRef.current,
      selection: readCurrentSelection(),
    });
    syncHistoryMeta();
    commitDocument(next.doc, next.selection, {
      recordHistory: false,
      emitChange: true,
    });
  }, [commitDocument, readCurrentSelection, syncHistoryMeta]);

  const handleToggleFormatMark = useCallback(
    (mark: MyoxusRichTextFormatMarkType) => {
      if (busyRef.current) return;
      const currentSel = readCurrentSelection();
      const { collapsed } = selectionBounds(currentSel);
      if (collapsed) {
        const active = getActiveMarksState(
          docRef.current,
          currentSel,
          storedMarksRef.current,
        );
        const nextMarks = active.activeFormatMarks.has(mark)
          ? active.typingMarks.filter((m) => m.type !== mark)
          : [...active.typingMarks, { type: mark }];
        storedMarksRef.current = nextMarks;
        setStoredMarks(nextMarks);
        return;
      }
      const result = toggleFormatMarkOnSelection(
        docRef.current,
        currentSel,
        mark,
      );
      if (result.changed) {
        commitDocument(result.doc, result.selection, {
          historyKind: "discrete",
          previousSelection: currentSel,
        });
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleInsertText = useCallback(
    (
      text: string,
      options: {
        historyKind?: HistoryCommitKind;
        targetSelection?: RichTextSelection;
      } = {},
    ) => {
      if (busyRef.current) return;
      const currentSel = options.targetSelection ?? readCurrentSelection();
      const marks = getActiveMarksState(
        docRef.current,
        currentSel,
        storedMarksRef.current,
      ).typingMarks;
      const result = insertTextAt(docRef.current, currentSel, text, marks);
      if (result.changed) {
        commitDocument(result.doc, result.selection, {
          historyKind: options.historyKind ?? "typing",
          previousSelection: currentSel,
          clearStoredMarks: false,
        });
        storedMarksRef.current = marks;
        setStoredMarks(marks);
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleDelete = useCallback(
    (
      direction: "backward" | "forward",
      granularity: RichTextDeleteGranularity = "character",
      targetSelection?: RichTextSelection,
    ) => {
      if (busyRef.current) return;
      const currentSel = targetSelection ?? readCurrentSelection();
      const result = deleteSelection(
        docRef.current,
        currentSel,
        direction,
        granularity,
      );
      if (result.changed) {
        commitDocument(result.doc, result.selection, {
          historyKind: "discrete",
          previousSelection: currentSel,
        });
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleSplitParagraph = useCallback(() => {
    if (busyRef.current) return;
    const currentSel = readCurrentSelection();
    const result = splitParagraphAt(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        historyKind: "discrete",
        previousSelection: currentSel,
      });
    }
  }, [commitDocument, readCurrentSelection]);

  const handleInsertHardBreak = useCallback(() => {
    if (busyRef.current) return;
    const currentSel = readCurrentSelection();
    const result = insertHardBreakAt(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        historyKind: "discrete",
        previousSelection: currentSel,
      });
    }
  }, [commitDocument, readCurrentSelection]);

  // Native `beforeinput` listener owns browser text insertion, spellcheck
  // replacement, cut, and character/word/line deletion while keeping the
  // mounted `[contenteditable]` root synced in place.
  useEffect(() => {
    const surface = surfaceRef.current;
    if (readOnly || !surface) return;

    const handleBeforeInput = (event: InputEvent) => {
      if (isComposingRef.current || event.defaultPrevented) return;
      if (busyRef.current) {
        event.preventDefault();
        return;
      }

      const inputType = event.inputType;
      const staticRange = event.getTargetRanges?.()?.[0] ?? null;
      const targetSel = staticRange
        ? (readStaticRangeSelection(
            surface,
            staticRange,
            getDocumentLength(docRef.current),
          ) ?? undefined)
        : undefined;

      if (inputType === "insertText" || inputType === "insertReplacementText") {
        const transferred = event.dataTransfer?.getData("text/plain");
        const text =
          typeof event.data === "string" && event.data.length > 0
            ? event.data
            : typeof transferred === "string" && transferred.length > 0
              ? transferred
              : typeof event.data === "string"
                ? event.data
                : null;
        if (text !== null) {
          event.preventDefault();
          handleInsertText(text, {
            historyKind:
              inputType === "insertReplacementText" ? "discrete" : "typing",
            targetSelection: targetSel,
          });
        }
        return;
      }
      if (inputType === "insertLineBreak") {
        event.preventDefault();
        handleInsertHardBreak();
        return;
      }
      if (inputType === "insertParagraph") {
        event.preventDefault();
        handleSplitParagraph();
        return;
      }
      if (inputType === "deleteByCut") {
        event.preventDefault();
        const sel = targetSel ?? readCurrentSelection();
        if (!selectionBounds(sel).collapsed) {
          handleDelete("backward", "character", sel);
        }
        return;
      }
      if (inputType === "deleteContentBackward") {
        event.preventDefault();
        handleDelete("backward", "character", targetSel);
        return;
      }
      if (inputType === "deleteWordBackward") {
        event.preventDefault();
        handleDelete("backward", "word", targetSel);
        return;
      }
      if (
        inputType === "deleteSoftLineBackward" ||
        inputType === "deleteHardLineBackward"
      ) {
        event.preventDefault();
        handleDelete("backward", "line", targetSel);
        return;
      }
      if (inputType === "deleteContentForward") {
        event.preventDefault();
        handleDelete("forward", "character", targetSel);
        return;
      }
      if (inputType === "deleteWordForward") {
        event.preventDefault();
        handleDelete("forward", "word", targetSel);
        return;
      }
      if (inputType === "historyUndo") {
        event.preventDefault();
        handleUndo();
        return;
      }
      if (inputType === "historyRedo") {
        event.preventDefault();
        handleRedo();
      }
    };

    surface.addEventListener("beforeinput", handleBeforeInput);
    return () => {
      surface.removeEventListener("beforeinput", handleBeforeInput);
    };
  }, [
    handleDelete,
    handleInsertHardBreak,
    handleInsertText,
    handleRedo,
    handleSplitParagraph,
    handleUndo,
    readCurrentSelection,
    readOnly,
  ]);

  const closeLinkPopoverAndRestoreFocus = useCallback(() => {
    setLinkPopoverOpen(false);
    setLinkUrlError(false);
    restoreSurfaceFocusAndSelection(linkSelectionRef.current);
  }, [restoreSurfaceFocusAndSelection]);

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (isComposingRef.current) return;
      const command = classifyRichTextKeyDown(
        event.nativeEvent,
        linkPopoverOpen,
      );
      if (!command) return;

      event.preventDefault();
      if (command.kind === "close-link-popover") {
        event.stopPropagation();
        event.nativeEvent.stopPropagation();
        closeLinkPopoverAndRestoreFocus();
        return;
      }
      if (command.kind === "select-all") {
        const len = getDocumentLength(docRef.current);
        const allSel = { anchor: 0, focus: len };
        selectionRef.current = allSel;
        storedMarksRef.current = null;
        pendingSelectionSyncRef.current = true;
        setStoredMarks(null);
        setSelection(allSel);
        writeDomSelection(surfaceRef.current, allSel);
        return;
      }
      if (command.kind === "move-boundary") {
        const len = getDocumentLength(docRef.current);
        const currentSel = readCurrentSelection();
        const targetOffset = command.edge === "start" ? 0 : len;
        const nextSel: RichTextSelection = command.extend
          ? { anchor: currentSel.anchor, focus: targetOffset }
          : { anchor: targetOffset, focus: targetOffset };
        selectionRef.current = nextSel;
        storedMarksRef.current = null;
        pendingSelectionSyncRef.current = true;
        setStoredMarks(null);
        setSelection(nextSel);
        writeDomSelection(surfaceRef.current, nextSel);
        return;
      }
      if (command.kind === "delete") {
        handleDelete(command.direction, command.granularity);
        return;
      }
      if (command.kind === "split-paragraph") {
        handleSplitParagraph();
        return;
      }
      if (command.kind === "insert-hard-break") {
        handleInsertHardBreak();
        return;
      }
      if (command.kind === "toggle-mark") {
        handleToggleFormatMark(command.mark);
        return;
      }
      if (command.kind === "undo") {
        handleUndo();
        return;
      }
      if (command.kind === "redo") {
        handleRedo();
      }
    },
    [
      closeLinkPopoverAndRestoreFocus,
      handleDelete,
      handleInsertHardBreak,
      handleRedo,
      handleSplitParagraph,
      handleToggleFormatMark,
      handleUndo,
      linkPopoverOpen,
      readCurrentSelection,
    ],
  );

  const handlePaste = useCallback(
    (event: ClipboardEvent<HTMLDivElement>) => {
      event.preventDefault();
      event.stopPropagation();
      if (busyRef.current) return;

      const html = event.clipboardData?.getData("text/html") ?? "";
      if (html.trim().length > 0) {
        const parsedFragment = parseHtmlClipboardToDocument(html);
        if (parsedFragment) {
          const currentSel = readCurrentSelection();
          const result = insertDocumentFragmentAt(
            docRef.current,
            currentSel,
            parsedFragment,
          );
          if (result.changed) {
            commitDocument(result.doc, result.selection, {
              historyKind: "discrete",
              previousSelection: currentSel,
            });
          }
          return;
        }
      }

      const plainText = event.clipboardData?.getData("text/plain") ?? "";
      if (plainText.length === 0) return;
      handleInsertText(plainText, { historyKind: "discrete" });
    },
    [commitDocument, handleInsertText, readCurrentSelection],
  );

  const handleCut = useCallback(
    (event: ClipboardEvent<HTMLDivElement>) => {
      if (busyRef.current) {
        event.preventDefault();
        return;
      }
      const currentSel = readCurrentSelection();
      if (selectionBounds(currentSel).collapsed) return;
      event.preventDefault();
      event.stopPropagation();
      const plainText = extractPlainTextInRange(docRef.current, currentSel);
      event.clipboardData?.setData("text/plain", plainText);
      handleDelete("backward", "character", currentSel);
    },
    [handleDelete, readCurrentSelection],
  );

  const handleSurfaceClick = useCallback(
    (event: ReactMouseEvent<HTMLDivElement>) => {
      const anchor = (event.target as HTMLElement | null)?.closest?.("a");
      if (!anchor) return;
      // Enforce `openOnClick: false` during editing so normal clicks place the
      // caret cleanly; Cmd/Ctrl+Click still opens validated links safely.
      event.preventDefault();
      if (event.metaKey || event.ctrlKey) {
        const safeHref = normalizeRichTextLinkHref(anchor.getAttribute("href"));
        if (safeHref) {
          window.open(safeHref, "_blank", "noopener,noreferrer");
        }
      }
    },
    [],
  );

  const reconcileDirectDomMutation = useCallback(() => {
    const surface = surfaceRef.current;
    if (!surface || isComposingRef.current || busyRef.current) return;
    const extracted = extractDocumentFromDom(surface);
    const nextSel = readDomSelection(
      surface,
      getDocumentLength(extracted),
      selectionRef.current,
    );
    if (JSON.stringify(extracted) === lastSerializedDocRef.current) {
      // Ensure DOM remains canonical after cancelled/no-op IME compositions.
      syncEditableSurfaceDom(surface, docRef.current, !busyRef.current);
      writeDomSelection(surface, nextSel);
      return;
    }
    commitDocument(extracted, nextSel, { historyKind: "typing" });
  }, [commitDocument]);

  const handleOpenLinkPopover = useCallback(() => {
    if (busyRef.current) return;
    const currentSel = readCurrentSelection();
    linkSelectionRef.current = currentSel;
    const state = getActiveMarksState(
      docRef.current,
      currentSel,
      storedMarksRef.current,
    );
    setLinkUrlDraft(state.activeLinkHref ?? "");
    setLinkUrlError(false);
    setLinkPopoverOpen(true);
  }, [readCurrentSelection]);

  const handleSaveLink = useCallback(() => {
    const targetSelection = linkSelectionRef.current;
    if (linkUrlDraft.trim().length === 0) {
      const removed = unsetLinkOnSelection(docRef.current, targetSelection);
      setLinkUrlError(false);
      setLinkPopoverOpen(false);
      if (removed.changed) {
        commitDocument(removed.doc, removed.selection, {
          historyKind: "discrete",
          previousSelection: targetSelection,
        });
      }
      restoreSurfaceFocusAndSelection(targetSelection);
      return;
    }

    const result = setLinkOnSelection(
      docRef.current,
      targetSelection,
      linkUrlDraft,
    );
    if (result.invalidUrl) {
      setLinkUrlError(true);
      linkInputRef.current?.focus();
      return;
    }
    setLinkUrlError(false);
    setLinkPopoverOpen(false);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        historyKind: "discrete",
        previousSelection: targetSelection,
      });
      restoreSurfaceFocusAndSelection(result.selection);
    } else {
      restoreSurfaceFocusAndSelection(targetSelection);
    }
  }, [commitDocument, linkUrlDraft, restoreSurfaceFocusAndSelection]);

  const handleUnsetLink = useCallback(() => {
    if (busyRef.current) return;
    const currentSel = readCurrentSelection();
    const result = unsetLinkOnSelection(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        historyKind: "discrete",
        previousSelection: currentSel,
      });
    }
  }, [commitDocument, readCurrentSelection]);

  const activeMarksState = useMemo(
    () => getActiveMarksState(doc, selection, storedMarks),
    [doc, selection, storedMarks],
  );

  if (readOnly) {
    const readOnlyContent = (
      <Typography styles={RICH_TEXT_SURFACE_STYLES}>
        {renderReadOnlyDocument(doc)}
      </Typography>
    );
    if (unstyled) {
      return (
        <Box
          data-myoxus-ui-role="input:rich-text"
          aria-label={ariaLabel}
          onFocus={onFocus}
        >
          {readOnlyContent}
        </Box>
      );
    }
    return (
      <Paper
        withBorder
        p="xs"
        data-myoxus-ui-role="input:rich-text"
        aria-label={ariaLabel}
        onFocus={onFocus}
      >
        {readOnlyContent}
      </Paper>
    );
  }

  return (
    <Paper withBorder data-myoxus-ui-role="input:rich-text" onFocus={onFocus}>
      <Box pos="sticky" top={0} bg="var(--mantine-color-body)">
        <Group p="xs" wrap="wrap" role="toolbar">
          <ActionIcon.Group>
            <Tooltip label={resolvedLabels.boldControlLabel}>
              <ActionIcon
                size="sm"
                disabled={busy}
                variant={
                  activeMarksState.activeFormatMarks.has("bold")
                    ? "light"
                    : "default"
                }
                aria-label={resolvedLabels.boldControlLabel}
                aria-pressed={activeMarksState.activeFormatMarks.has("bold")}
                onMouseDown={preventToolbarBlur}
                onClick={() => handleToggleFormatMark("bold")}
              >
                <BoldIcon />
              </ActionIcon>
            </Tooltip>
            <Tooltip label={resolvedLabels.italicControlLabel}>
              <ActionIcon
                size="sm"
                disabled={busy}
                variant={
                  activeMarksState.activeFormatMarks.has("italic")
                    ? "light"
                    : "default"
                }
                aria-label={resolvedLabels.italicControlLabel}
                aria-pressed={activeMarksState.activeFormatMarks.has("italic")}
                onMouseDown={preventToolbarBlur}
                onClick={() => handleToggleFormatMark("italic")}
              >
                <ItalicIcon />
              </ActionIcon>
            </Tooltip>
            <Tooltip label={resolvedLabels.strikeControlLabel}>
              <ActionIcon
                size="sm"
                disabled={busy}
                variant={
                  activeMarksState.activeFormatMarks.has("strike")
                    ? "light"
                    : "default"
                }
                aria-label={resolvedLabels.strikeControlLabel}
                aria-pressed={activeMarksState.activeFormatMarks.has("strike")}
                onMouseDown={preventToolbarBlur}
                onClick={() => handleToggleFormatMark("strike")}
              >
                <StrikeThroughIcon />
              </ActionIcon>
            </Tooltip>
            <Tooltip label={resolvedLabels.codeControlLabel}>
              <ActionIcon
                size="sm"
                disabled={busy}
                variant={
                  activeMarksState.activeFormatMarks.has("code")
                    ? "light"
                    : "default"
                }
                aria-label={resolvedLabels.codeControlLabel}
                aria-pressed={activeMarksState.activeFormatMarks.has("code")}
                onMouseDown={preventToolbarBlur}
                onClick={() => handleToggleFormatMark("code")}
              >
                <CodeIcon />
              </ActionIcon>
            </Tooltip>
          </ActionIcon.Group>

          <ActionIcon.Group>
            <Popover
              opened={linkPopoverOpen}
              closeOnEscape={false}
              onChange={(nextOpen) => {
                setLinkPopoverOpen(nextOpen);
                if (!nextOpen) setLinkUrlError(false);
              }}
              withinPortal
            >
              <Popover.Target>
                <Tooltip label={resolvedLabels.linkControlLabel}>
                  <ActionIcon
                    size="sm"
                    disabled={busy}
                    variant={activeMarksState.hasAnyLink ? "light" : "default"}
                    aria-label={resolvedLabels.linkControlLabel}
                    aria-pressed={activeMarksState.hasAnyLink}
                    onMouseDown={preventToolbarBlur}
                    onClick={handleOpenLinkPopover}
                  >
                    <LinkIcon />
                  </ActionIcon>
                </Tooltip>
              </Popover.Target>
              <Popover.Dropdown
                data-myoxus-ui-role="rich-text-link-popover"
                onKeyDown={(event) => {
                  if (event.key === "Escape") {
                    event.stopPropagation();
                    event.nativeEvent.stopPropagation();
                    event.preventDefault();
                    closeLinkPopoverAndRestoreFocus();
                    return;
                  }
                  if (event.key === "Tab") {
                    // Keep Tab focus trapped cleanly between URL input and Save button.
                    event.preventDefault();
                    const active = document.activeElement;
                    if (active === linkInputRef.current) {
                      linkSaveButtonRef.current?.focus();
                    } else {
                      linkInputRef.current?.focus();
                    }
                  }
                }}
              >
                <Stack p="xs" miw="16rem">
                  <TextInput
                    ref={linkInputRef}
                    size="xs"
                    label={resolvedLabels.linkEditorInputLabel}
                    placeholder={resolvedLabels.linkEditorInputPlaceholder}
                    value={linkUrlDraft}
                    error={linkUrlError}
                    onChange={(event) => {
                      setLinkUrlDraft(event.currentTarget.value);
                      if (linkUrlError) setLinkUrlError(false);
                    }}
                    onKeyDown={(event) => {
                      if (event.key === "Enter") {
                        event.preventDefault();
                        event.stopPropagation();
                        handleSaveLink();
                      } else if (event.key === "Escape") {
                        event.preventDefault();
                        event.stopPropagation();
                        event.nativeEvent.stopPropagation();
                        closeLinkPopoverAndRestoreFocus();
                      }
                    }}
                  />
                  <Group justify="flex-end">
                    <Button
                      ref={linkSaveButtonRef}
                      size="xs"
                      onClick={handleSaveLink}
                    >
                      {resolvedLabels.linkEditorSave}
                    </Button>
                  </Group>
                </Stack>
              </Popover.Dropdown>
            </Popover>

            <Tooltip label={resolvedLabels.unlinkControlLabel}>
              <ActionIcon
                size="sm"
                variant="default"
                disabled={busy || !activeMarksState.hasAnyLink}
                aria-label={resolvedLabels.unlinkControlLabel}
                onMouseDown={preventToolbarBlur}
                onClick={handleUnsetLink}
              >
                <UnlinkIcon />
              </ActionIcon>
            </Tooltip>
          </ActionIcon.Group>

          <ActionIcon.Group>
            <Tooltip label={resolvedLabels.undoControlLabel}>
              <ActionIcon
                size="sm"
                variant="default"
                disabled={busy || !historyMeta.canUndo}
                aria-label={resolvedLabels.undoControlLabel}
                onMouseDown={preventToolbarBlur}
                onClick={handleUndo}
              >
                <UndoIcon />
              </ActionIcon>
            </Tooltip>
            <Tooltip label={resolvedLabels.redoControlLabel}>
              <ActionIcon
                size="sm"
                variant="default"
                disabled={busy || !historyMeta.canRedo}
                aria-label={resolvedLabels.redoControlLabel}
                onMouseDown={preventToolbarBlur}
                onClick={handleRedo}
              >
                <RedoIcon />
              </ActionIcon>
            </Tooltip>
          </ActionIcon.Group>
        </Group>
        <Divider />
      </Box>

      <Typography styles={RICH_TEXT_SURFACE_STYLES}>
        <Box
          ref={surfaceRef}
          contentEditable={!busy}
          suppressContentEditableWarning
          role="textbox"
          aria-multiline="true"
          aria-label={ariaLabel}
          aria-busy={busy || undefined}
          p="xs"
          mih="5rem"
          onClick={handleSurfaceClick}
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
          onCut={handleCut}
          onCompositionStart={() => {
            isComposingRef.current = true;
          }}
          onCompositionEnd={() => {
            isComposingRef.current = false;
            reconcileDirectDomMutation();
          }}
          onInput={reconcileDirectDomMutation}
        />
      </Typography>
    </Paper>
  );
}
