// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  CodeIcon,
  DeleteIcon,
  ExternalLinkIcon,
  LockIcon,
  UnlockIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  Button,
  Group,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Stack,
} from "@myoxus/ui-facade";
import {
  deleteInlineEmbedAtOffset,
  getParagraphDelta,
  getWordDocObjects,
  sanitizeWordUrl,
  toPlainObject,
  type WordDocTextDeltaOp,
} from "@virgultum/content/word-doc";
import {
  normalizeBookmarkName,
  sanitizeFieldInstruction,
  setFieldLocked,
  tokenizeWordFieldInstruction,
  type WordDocFieldToken,
} from "@virgultum/content/word-doc/fields-ops";
import {
  type KeyboardEvent as ReactKeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import * as Y from "yjs";

import { openSafeWordDrawingLink } from "./image-view";
import type { WordDocInlineObjectViewProps } from "./index";
import { focusWordStoryBlock } from "./table-view";

interface ParsedFieldLink {
  readonly kind: "none" | "safe" | "blocked";
  readonly href?: string;
  readonly isBookmark?: boolean;
}

const VALUE_SWITCHES = new Set(["\\l", "\\o", "\\t", "\\*", "\\#", "\\@"]);

function isSwitchToken(tok: WordDocFieldToken | undefined): boolean {
  return tok !== undefined && !tok.quoted && tok.value.startsWith("\\");
}

function resolveFieldLink(instr: string): ParsedFieldLink {
  const tokens = tokenizeWordFieldInstruction(instr.trim());
  if (tokens.length === 0 || tokens[0].quoted) return { kind: "none" };
  const keyword = tokens[0].value.toUpperCase();

  if (keyword === "HYPERLINK") {
    const checked = sanitizeFieldInstruction(instr);
    if (!checked.ok) {
      return { kind: "blocked" };
    }
    let urlArg: string | null = null;
    let anchor: string | null = null;
    let i = 1;
    while (i < tokens.length) {
      const tok = tokens[i];
      if (!isSwitchToken(tok)) {
        if (!urlArg && tok.value.trim().length > 0) {
          urlArg = tok.value.trim();
        }
        i += 1;
        continue;
      }
      const lower = tok.value.toLowerCase();
      let switchVal: string | null = null;
      if (VALUE_SWITCHES.has(lower) && !isSwitchToken(tokens[i + 1])) {
        switchVal = tokens[i + 1]?.value ?? null;
        i += switchVal !== null ? 2 : 1;
      } else {
        i += 1;
      }
      if (lower === "\\l" && switchVal !== null) {
        const stripped = switchVal.trim().replace(/^#+/, "");
        if (stripped.length > 0) {
          anchor = stripped;
        }
      }
    }
    const rawTarget =
      urlArg && anchor
        ? `${urlArg.split("#")[0]}#${anchor}`
        : urlArg
          ? urlArg
          : anchor
            ? `#${anchor}`
            : null;
    if (!rawTarget) return { kind: "blocked" };
    const safe = sanitizeWordUrl(rawTarget);
    if (!safe.ok) return { kind: "blocked" };
    return {
      kind: "safe",
      href: safe.href,
      isBookmark: safe.href.startsWith("#"),
    };
  }

  if (keyword === "REF" || keyword === "PAGEREF") {
    let bookmarkArg: string | null = null;
    let hasHyperlinkSwitch = false;
    let i = 1;
    while (i < tokens.length) {
      const tok = tokens[i];
      if (!isSwitchToken(tok)) {
        if (!bookmarkArg && tok.value.trim().length > 0) {
          bookmarkArg = tok.value.trim();
        }
        i += 1;
        continue;
      }
      const lower = tok.value.toLowerCase();
      if (lower === "\\h") {
        hasHyperlinkSwitch = true;
      }
      if (VALUE_SWITCHES.has(lower) && !isSwitchToken(tokens[i + 1])) {
        i += 2;
      } else {
        i += 1;
      }
    }
    if (bookmarkArg && hasHyperlinkSwitch) {
      const bm = normalizeBookmarkName(bookmarkArg);
      if (bm) {
        return { kind: "safe", href: `#${bm}`, isBookmark: true };
      }
    }
  }

  return { kind: "none" };
}

function isTocKeyword(instr: string): boolean {
  const tokens = tokenizeWordFieldInstruction(instr.trim());
  return (
    tokens.length > 0 &&
    !tokens[0].quoted &&
    tokens[0].value.toUpperCase() === "TOC"
  );
}

function findLiveEmbedOffset(
  ydoc: Y.Doc,
  storyId: string,
  blockId: string,
  objId: string,
): number | null {
  const delta = getParagraphDelta(
    ydoc,
    storyId,
    blockId,
  ) as WordDocTextDeltaOp[];
  let pos = 0;
  for (const op of delta) {
    if (typeof op.insert === "string") {
      pos += op.insert.length;
    } else if (
      op.insert &&
      typeof op.insert === "object" &&
      "objId" in op.insert &&
      op.insert.objId === objId
    ) {
      return pos;
    } else {
      pos += 1;
    }
  }
  return null;
}

/**
 * Interactive Field (`PAGE`, `NUMPAGES`, `DATE`, `REF`, `PAGEREF`, `SEQ`,
 * `HYPERLINK`), Range-Field (`TOC`), and Bookmark marker renderer (`WD-09b-2`).
 * Scopes Yjs observation strictly to its own object `Y.Map`, supports `Shift+F9`
 * field-code toggling (including `fieldStart` range fields), field locking,
 * safe `HYPERLINK` allowlisting, and `#bookmark` navigation targets.
 */
export function WordDocFieldView({
  session,
  storyId,
  blockId,
  objId,
  objectData,
  readonly,
  selected,
  showFieldCodes = false,
  onSelectObject,
}: WordDocInlineObjectViewProps) {
  const t = useI18n();
  const [objTick, setObjTick] = useState(0);
  const [popoverOpen, setPopoverOpen] = useState(false);
  const [localCodeToggle, setLocalCodeToggle] = useState(false);
  const spanRef = useRef<HTMLSpanElement>(null);

  const isSimpleField = objectData.type === "field";
  const isFieldStart = objectData.type === "fieldStart";
  const isObservableField = isSimpleField || isFieldStart;
  const disabled = readonly || session.readonly;

  useEffect(() => {
    if (!isObservableField) return;
    const objects = getWordDocObjects(session.ydoc);
    const objMap = objects?.get(objId);
    if (!(objMap instanceof Y.Map)) return;
    const onObjChange = () => {
      setObjTick((v) => v + 1);
    };
    objMap.observe(onObjChange);
    return () => {
      objMap.unobserve(onObjChange);
    };
  }, [isObservableField, objId, session.ydoc]);

  useEffect(() => {
    setLocalCodeToggle(false);
  }, [objId, showFieldCodes]);

  useEffect(() => {
    if (!selected) {
      setPopoverOpen(false);
    }
  }, [selected]);

  const liveField = useMemo(() => {
    void objTick;
    if (!isObservableField) return null;
    const live = toPlainObject(getWordDocObjects(session.ydoc)?.get(objId));
    const src = live ?? objectData;
    const instr =
      typeof src.instr === "string"
        ? src.instr.trim()
        : typeof src.instruction === "string"
          ? src.instruction.trim()
          : "";
    const result = typeof src.result === "string" ? src.result : "";
    return {
      instr,
      result,
      code: src.code === true,
      locked: src.locked === true,
      dirty: src.dirty === true,
    };
  }, [isObservableField, objId, objTick, objectData, session.ydoc]);

  const fieldLink = useMemo(
    () =>
      isSimpleField && liveField
        ? resolveFieldLink(liveField.instr)
        : ({ kind: "none" } as const),
    [isSimpleField, liveField],
  );

  const handleToggleCode = useCallback(() => {
    if (!isObservableField) return;
    // Pure view-local toggle: never mutates Y.Doc, never pollutes Y.UndoManager,
    // never dirties unmodified imports, and works in read-only/Original modes.
    setLocalCodeToggle((prev) => !prev);
  }, [isObservableField]);

  const handleToggleLock = useCallback(() => {
    if (disabled || !isObservableField || !liveField) return;
    setFieldLocked(session.ydoc, objId, !liveField.locked, session.localOrigin);
  }, [disabled, isObservableField, liveField, objId, session]);

  const handleFollowLink = useCallback(() => {
    if (fieldLink.kind !== "safe" || !fieldLink.href) return;
    setPopoverOpen(false);
    openSafeWordDrawingLink(fieldLink.href, spanRef.current);
  }, [fieldLink]);

  const handleDeleteField = useCallback(() => {
    if (disabled || !isSimpleField) return;
    setPopoverOpen(false);
    const liveOffset = findLiveEmbedOffset(
      session.ydoc,
      storyId,
      blockId,
      objId,
    );
    if (liveOffset === null) return;
    deleteInlineEmbedAtOffset(
      session.ydoc,
      storyId,
      blockId,
      liveOffset,
      session.localOrigin,
    );
    requestAnimationFrame(() =>
      focusWordStoryBlock(session, storyId, blockId, liveOffset),
    );
  }, [blockId, disabled, isSimpleField, objId, session, storyId]);

  if (objectData.type === "bookmarkStart") {
    const bmName =
      typeof objectData.name === "string" ? objectData.name.trim() : "";
    return (
      <span
        className="word-doc-bookmark-marker"
        contentEditable={false}
        data-word-obj-id={objId}
        data-word-obj-type="bookmarkStart"
        data-word-bookmark={bmName || undefined}
        data-testid={bmName ? `word-doc-bookmark-${bmName}` : undefined}
        title={bmName || undefined}
      />
    );
  }

  if (objectData.type === "bookmarkEnd" || objectData.type === "fieldEnd") {
    const pairId =
      typeof objectData.pairId === "string" ? objectData.pairId : undefined;
    return (
      <span
        className="word-doc-inline-marker"
        contentEditable={false}
        data-word-obj-id={objId}
        data-word-obj-type={objectData.type}
        data-word-field-pair={pairId}
      />
    );
  }

  const baseIsCode = Boolean(showFieldCodes) || liveField?.code === true;
  const isCode = localCodeToggle ? !baseIsCode : baseIsCode;

  if (isFieldStart && !isCode) {
    const pairId =
      typeof objectData.pairId === "string" ? objectData.pairId : undefined;
    return (
      <span
        className="word-doc-inline-marker"
        contentEditable={false}
        data-word-obj-id={objId}
        data-word-obj-type="fieldStart"
        data-word-field-pair={pairId}
        data-word-field-instr={liveField?.instr || undefined}
      />
    );
  }

  const instr = liveField?.instr ?? "";
  const isLocked = liveField?.locked === true;
  const isEmptySimpleToc =
    isSimpleField && !isCode && liveField?.result === "" && isTocKeyword(instr);

  const displayText = isCode
    ? `{ ${instr || t["com.myoxus.word-doc.object.field"]()} }`
    : isEmptySimpleToc
      ? t["com.myoxus.header.menu.toc"]()
      : liveField && liveField.result.length > 0
        ? liveField.result
        : instr || t["com.myoxus.word-doc.object.field"]();

  const handleKeyDown = (event: ReactKeyboardEvent<HTMLSpanElement>) => {
    if (event.shiftKey && event.key === "F9") {
      event.preventDefault();
      event.stopPropagation();
      handleToggleCode();
      return;
    }
    if (event.key === "Enter" || event.key === " ") {
      event.preventDefault();
      event.stopPropagation();
      setPopoverOpen((prev) => !prev);
      return;
    }
    if (
      (event.key === "Backspace" || event.key === "Delete") &&
      !disabled &&
      isSimpleField &&
      !popoverOpen
    ) {
      event.preventDefault();
      event.stopPropagation();
      handleDeleteField();
    }
  };

  return (
    <Popover
      open={popoverOpen}
      returnFocus={false}
      onOpenChange={setPopoverOpen}
    >
      <PopoverTarget>
        <span
          ref={spanRef}
          role="button"
          tabIndex={0}
          className="word-doc-inline-field"
          contentEditable={false}
          data-word-obj-id={objId}
          data-word-obj-type={objectData.type}
          data-field-code={isCode ? "true" : undefined}
          data-field-locked={isLocked ? "true" : undefined}
          data-field-toc={isEmptySimpleToc ? "true" : undefined}
          data-field-link={
            fieldLink.kind !== "none" ? fieldLink.kind : undefined
          }
          data-selected={selected ? "true" : undefined}
          data-testid={`word-doc-field-${objId}`}
          title={
            fieldLink.kind === "blocked"
              ? t["com.myoxus.word-doc.canvas.blocked-link-title"]()
              : instr || undefined
          }
          onMouseDown={(event) => {
            if (event.button === 2) {
              event.stopPropagation();
              onSelectObject?.(objId);
            }
          }}
          onClick={(event) => {
            event.stopPropagation();
            if (
              fieldLink.kind === "safe" &&
              fieldLink.href &&
              (event.ctrlKey || event.metaKey || readonly)
            ) {
              event.preventDefault();
              openSafeWordDrawingLink(fieldLink.href, event.currentTarget);
              return;
            }
            if (selected) {
              setPopoverOpen((prev) => !prev);
            } else {
              onSelectObject?.(objId);
            }
          }}
          onDoubleClick={(event) => {
            event.stopPropagation();
            onSelectObject?.(objId);
            setPopoverOpen(true);
          }}
          onKeyDown={handleKeyDown}
        >
          {displayText}
        </span>
      </PopoverTarget>
      <PopoverContent
        className="word-doc-field-popover"
        data-testid="word-doc-field-popover"
      >
        <Stack gap="xs">
          <Group justify="space-between" align="center" gap="xs">
            <MyoxusText typographySlot="caption" tone="secondary">
              {t["com.myoxus.word-doc.object.field"]()}
            </MyoxusText>
            {isLocked ? (
              <Badge tone="warning">
                {t["com.myoxus.word-doc.fields.locked-badge"]()}
              </Badge>
            ) : null}
          </Group>
          <code className="word-doc-field-code-preview">
            {instr || t["com.myoxus.word-doc.object.field"]()}
          </code>
          {fieldLink.kind === "blocked" ? (
            <MyoxusText typographySlot="caption" tone="secondary">
              {t["com.myoxus.word-doc.canvas.blocked-link-title"]()}
            </MyoxusText>
          ) : null}
          <Group gap="xs" wrap="wrap">
            {fieldLink.kind === "safe" && fieldLink.href ? (
              <Button
                size="compact"
                variant="secondary"
                prefix={<ExternalLinkIcon />}
                data-testid="word-doc-field-follow"
                onClick={handleFollowLink}
              >
                {fieldLink.isBookmark
                  ? t["com.myoxus.word-doc.fields.bookmark-goto"]()
                  : t["com.myoxus.word-doc.fields.follow-link"]()}
              </Button>
            ) : null}
            <Button
              size="compact"
              variant={isCode ? "primary" : "secondary"}
              prefix={<CodeIcon />}
              data-testid="word-doc-field-toggle-code"
              onClick={handleToggleCode}
            >
              {t["com.myoxus.word-doc.fields.code-toggle"]()}
            </Button>
            {!disabled ? (
              <>
                <Button
                  size="compact"
                  variant="secondary"
                  prefix={isLocked ? <UnlockIcon /> : <LockIcon />}
                  data-testid="word-doc-field-toggle-lock"
                  onClick={handleToggleLock}
                >
                  {isLocked
                    ? t["com.myoxus.editor.context-menu.unlock"]()
                    : t["com.myoxus.editor.toolbar.lock"]()}
                </Button>
                {isSimpleField ? (
                  <Button
                    size="compact"
                    variant="plain"
                    prefix={<DeleteIcon />}
                    data-testid="word-doc-field-delete"
                    onClick={handleDeleteField}
                  >
                    {t["Delete"]()}
                  </Button>
                ) : null}
              </>
            ) : null}
          </Group>
        </Stack>
      </PopoverContent>
    </Popover>
  );
}
