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
  readDomSelection,
  writeDomSelection,
} from "./dom-selection";
import {
  type CanonicalInlineNode,
  type CanonicalRichTextDocument,
  type CanonicalRichTextMark,
  EMPTY_RICH_TEXT_DOCUMENT,
  type MyoxusRichTextDocument,
  type MyoxusRichTextFormatMarkType,
  type RichTextSelection,
  canonicalRichTextDocument,
  clampSelection,
  deleteSelection,
  getActiveMarksState,
  getDocumentLength,
  insertHardBreakAt,
  insertTextAt,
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

const MAX_HISTORY_ENTRIES = 100;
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

function renderInlineNode(node: CanonicalInlineNode, key: string): ReactNode {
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

function renderCanonicalDocument(
  doc: CanonicalRichTextDocument,
  editable: boolean,
): ReactNode {
  return doc.content.map((paragraph, pIndex) => {
    const children = paragraph.content ?? [];
    if (children.length === 0) {
      return (
        <p key={pIndex} data-rt-p={pIndex}>
          {editable ? <br data-rt-empty="true" /> : null}
        </p>
      );
    }
    const endsWithHardBreak =
      editable && children[children.length - 1]?.type === "hardBreak";
    return (
      <p key={pIndex} data-rt-p={pIndex}>
        {children.map((child, cIndex) =>
          renderInlineNode(child, `${pIndex}-${cIndex}`),
        )}
        {endsWithHardBreak ? <br data-rt-trailing="true" /> : null}
      </p>
    );
  });
}

function preventToolbarBlur(event: ReactMouseEvent<HTMLButtonElement>) {
  event.preventDefault();
}

/**
 * Dependency-free AGPL inline RichText editor on native Mantine primitives.
 * Owns canonical serialization, DOM/selection synchronization, IME safety,
 * bounded Undo/Redo history, and accessible Mantine toolbar chrome.
 */
export function RichTextInput({
  "aria-label": ariaLabel,
  autoFocus = false,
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
  const [domEpoch, setDomEpoch] = useState(0);
  const [historyMeta, setHistoryMeta] = useState({
    canUndo: false,
    canRedo: false,
  });
  const [linkPopoverOpen, setLinkPopoverOpen] = useState(false);
  const [linkUrlDraft, setLinkUrlDraft] = useState("");
  const [linkUrlError, setLinkUrlError] = useState(false);

  const surfaceRef = useRef<HTMLDivElement>(null);
  const docRef = useRef(doc);
  docRef.current = doc;
  const selectionRef = useRef(selection);
  selectionRef.current = selection;
  const storedMarksRef = useRef(storedMarks);
  storedMarksRef.current = storedMarks;
  const onChangeRef = useRef(onChange);
  onChangeRef.current = onChange;

  const isComposingRef = useRef(false);
  const pendingSelectionSyncRef = useRef(false);
  const linkSelectionRef = useRef<RichTextSelection>(selection);
  const lastSerializedDocRef = useRef(JSON.stringify(initialDoc));

  // History lives at top-level RichTextInput so transient readOnly flips
  // (e.g. `readOnly={readOnly || saving}` on save errors/conflicts) keep undo.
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
        previousDoc?: CanonicalRichTextDocument;
        previousSelection?: RichTextSelection;
        emitChange?: boolean;
        clearStoredMarks?: boolean;
        remountDom?: boolean;
      } = {},
    ) => {
      const {
        recordHistory = true,
        previousDoc = docRef.current,
        previousSelection = selectionRef.current,
        emitChange = true,
        clearStoredMarks = true,
        remountDom = false,
      } = options;

      const canonical = canonicalRichTextDocument(nextDoc);
      const clampedSel = clampSelection(
        nextSelection,
        getDocumentLength(canonical),
      );
      const serialized = JSON.stringify(canonical);

      if (recordHistory) {
        undoStackRef.current = [
          ...undoStackRef.current.slice(-(MAX_HISTORY_ENTRIES - 1)),
          { doc: previousDoc, selection: previousSelection },
        ];
        redoStackRef.current = [];
        syncHistoryMeta();
      }

      docRef.current = canonical;
      selectionRef.current = clampedSel;
      lastSerializedDocRef.current = serialized;
      pendingSelectionSyncRef.current = true;

      if (clearStoredMarks) {
        storedMarksRef.current = null;
        setStoredMarks(null);
      }
      if (remountDom) {
        setDomEpoch((epoch) => epoch + 1);
      }
      setDoc(canonical);
      setSelection(clampedSel);

      if (emitChange) {
        onChangeRef.current(canonical);
      }
    },
    [syncHistoryMeta],
  );

  // Controlled server/external value synchronization without clobbering active typing.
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
    pendingSelectionSyncRef.current = true;
    setStoredMarks(null);
    setDoc(incoming);
    setSelection(nextSel);
  }, [value]);

  // Autofocus on mount when requested.
  useEffect(() => {
    if (!autoFocus || readOnly) return;
    const surface = surfaceRef.current;
    if (!surface) return;
    const end = getDocumentLength(docRef.current);
    const endSel = { anchor: end, focus: end };
    selectionRef.current = endSel;
    setSelection(endSel);
    surface.focus();
    writeDomSelection(surface, endSel);
  }, [autoFocus, readOnly]);

  // Restore DOM selection synchronously after state-driven commits.
  useLayoutEffect(() => {
    if (readOnly || !pendingSelectionSyncRef.current) return;
    pendingSelectionSyncRef.current = false;
    writeDomSelection(surfaceRef.current, selectionRef.current);
  }, [doc, selection, domEpoch, readOnly]);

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

  const handleUndo = useCallback(() => {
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
          previousSelection: currentSel,
        });
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleInsertText = useCallback(
    (text: string, plainPaste = false) => {
      const currentSel = readCurrentSelection();
      const marks = plainPaste
        ? []
        : getActiveMarksState(
            docRef.current,
            currentSel,
            storedMarksRef.current,
          ).typingMarks;
      const result = insertTextAt(docRef.current, currentSel, text, marks);
      if (result.changed) {
        commitDocument(result.doc, result.selection, {
          previousSelection: currentSel,
          clearStoredMarks: false,
        });
        if (!plainPaste) {
          storedMarksRef.current = marks;
          setStoredMarks(marks);
        } else {
          storedMarksRef.current = null;
          setStoredMarks(null);
        }
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleDelete = useCallback(
    (direction: "backward" | "forward") => {
      const currentSel = readCurrentSelection();
      const result = deleteSelection(docRef.current, currentSel, direction);
      if (result.changed) {
        commitDocument(result.doc, result.selection, {
          previousSelection: currentSel,
        });
      }
    },
    [commitDocument, readCurrentSelection],
  );

  const handleSplitParagraph = useCallback(() => {
    const currentSel = readCurrentSelection();
    const result = splitParagraphAt(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        previousSelection: currentSel,
      });
    }
  }, [commitDocument, readCurrentSelection]);

  const handleInsertHardBreak = useCallback(() => {
    const currentSel = readCurrentSelection();
    const result = insertHardBreakAt(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        previousSelection: currentSel,
      });
    }
  }, [commitDocument, readCurrentSelection]);

  // Native `beforeinput` listener owns browser text insertion and deletion
  // while keeping React as the single DOM owner.
  useEffect(() => {
    const surface = surfaceRef.current;
    if (readOnly || !surface) return;

    const handleBeforeInput = (event: InputEvent) => {
      if (isComposingRef.current || event.defaultPrevented) return;
      const inputType = event.inputType;
      if (inputType === "insertText" || inputType === "insertReplacementText") {
        if (typeof event.data === "string") {
          event.preventDefault();
          handleInsertText(event.data, false);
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
      if (
        inputType === "deleteContentBackward" ||
        inputType === "deleteWordBackward" ||
        inputType === "deleteSoftLineBackward"
      ) {
        event.preventDefault();
        handleDelete("backward");
        return;
      }
      if (
        inputType === "deleteContentForward" ||
        inputType === "deleteWordForward"
      ) {
        event.preventDefault();
        handleDelete("forward");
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
    readOnly,
  ]);

  const handleKeyDown = useCallback(
    (event: ReactKeyboardEvent<HTMLDivElement>) => {
      if (isComposingRef.current) return;
      const command = classifyRichTextKeyDown(
        event.nativeEvent,
        linkPopoverOpen,
      );
      if (!command) return;

      event.preventDefault();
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
        handleDelete(command.direction);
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
      const plainText = event.clipboardData?.getData("text/plain") ?? "";
      if (plainText.length === 0) return;
      handleInsertText(plainText, true);
    },
    [handleInsertText],
  );

  const reconcileDirectDomMutation = useCallback(() => {
    const surface = surfaceRef.current;
    if (!surface || isComposingRef.current) return;
    const extracted = extractDocumentFromDom(surface);
    if (JSON.stringify(extracted) === lastSerializedDocRef.current) return;
    const nextSel = readDomSelection(
      surface,
      getDocumentLength(extracted),
      selectionRef.current,
    );
    commitDocument(extracted, nextSel, { remountDom: true });
  }, [commitDocument]);

  const handleOpenLinkPopover = useCallback(() => {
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
    const result = setLinkOnSelection(
      docRef.current,
      targetSelection,
      linkUrlDraft,
    );
    if (result.invalidUrl) {
      setLinkUrlError(true);
      return;
    }
    setLinkUrlError(false);
    setLinkPopoverOpen(false);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
        previousSelection: targetSelection,
      });
    }
    surfaceRef.current?.focus();
  }, [commitDocument, linkUrlDraft]);

  const handleUnsetLink = useCallback(() => {
    const currentSel = readCurrentSelection();
    const result = unsetLinkOnSelection(docRef.current, currentSel);
    if (result.changed) {
      commitDocument(result.doc, result.selection, {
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
        {renderCanonicalDocument(doc, false)}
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
      <Group p="xs" wrap="wrap" role="toolbar">
        <ActionIcon.Group>
          <Tooltip label={resolvedLabels.boldControlLabel}>
            <ActionIcon
              size="sm"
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
                  variant={
                    activeMarksState.activeLinkHref ? "light" : "default"
                  }
                  aria-label={resolvedLabels.linkControlLabel}
                  aria-pressed={Boolean(activeMarksState.activeLinkHref)}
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
                  event.preventDefault();
                  setLinkPopoverOpen(false);
                  surfaceRef.current?.focus();
                }
              }}
            >
              <Stack p="xs" miw="16rem">
                <TextInput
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
                    }
                  }}
                />
                <Group justify="flex-end">
                  <Button size="xs" onClick={handleSaveLink}>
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
              disabled={!activeMarksState.activeLinkHref}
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
              disabled={!historyMeta.canUndo}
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
              disabled={!historyMeta.canRedo}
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

      <Typography styles={RICH_TEXT_SURFACE_STYLES}>
        <Box
          key={domEpoch}
          ref={surfaceRef}
          contentEditable
          suppressContentEditableWarning
          role="textbox"
          aria-multiline="true"
          aria-label={ariaLabel}
          p="xs"
          mih="5rem"
          onKeyDown={handleKeyDown}
          onPaste={handlePaste}
          onCompositionStart={() => {
            isComposingRef.current = true;
          }}
          onCompositionEnd={() => {
            isComposingRef.current = false;
            reconcileDirectDomMutation();
          }}
          onInput={reconcileDirectDomMutation}
        >
          {renderCanonicalDocument(doc, true)}
        </Box>
      </Typography>
    </Paper>
  );
}
