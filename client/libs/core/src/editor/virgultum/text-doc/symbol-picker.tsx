// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { SparklesIcon } from "@myoxus/icons/react";
import {
  Button,
  Divider,
  Input,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  SettingsNotice,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  sanitizeWordFontName,
  type TextDocParaBlock,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  insertWordSymbol,
  TEXT_DOC_SPECIAL_CHARACTERS,
  type TextDocSpecialCharacter,
} from "@virgultum/content/text-doc/fields-ops";
import { findFirstParagraphInStoryTree } from "@virgultum/content/text-doc/notes-ops";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useState,
} from "react";

import { focusWordStoryBlock } from "./node-renderers/table-view";
import {
  deleteTextSelectionInSession,
  getResolvedTypingAttrsAt,
  paragraphAlignedText,
} from "./selection-ops";

export interface TextDocSymbolPickerProps {
  readonly session: TextDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
}

const SYMBOL_FONT_GLYPHS: readonly TextDocSpecialCharacter[] = [
  { id: "alpha", char: "\u03B1", symFont: "Symbol" },
  { id: "beta", char: "\u03B2", symFont: "Symbol" },
  { id: "gamma", char: "\u03B3", symFont: "Symbol" },
  { id: "delta", char: "\u03B4", symFont: "Symbol" },
  { id: "Delta", char: "\u0394", symFont: "Symbol" },
  { id: "pi", char: "\u03C0", symFont: "Symbol" },
  { id: "sigma", char: "\u03A3", symFont: "Symbol" },
  { id: "omega", char: "\u03A9", symFont: "Symbol" },
  { id: "infty", char: "\u221E", symFont: "Symbol" },
  { id: "approx", char: "\u2248", symFont: "Symbol" },
  { id: "rarr", char: "\u2192", symFont: "Symbol" },
  { id: "harr", char: "\u2194", symFont: "Symbol" },
];

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function formatCodePoint(ch: string): string {
  const cp = ch.codePointAt(0);
  if (cp === undefined) return "";
  return `U+${cp.toString(16).toUpperCase().padStart(4, "0")}`;
}

function specialCharacterDisplay(item: TextDocSpecialCharacter): string {
  if (item.id === "nbsp") return "⍽";
  if (item.id === "nbhyphen") return "‑";
  return item.char;
}

function specialCharacterLabel(
  t: ReturnType<typeof useI18n>,
  item: TextDocSpecialCharacter,
): string {
  switch (item.id) {
    case "nbsp":
      return `${t["com.myoxus.text-doc.symbol.nbsp"]()} (${formatCodePoint(item.char)})`;
    case "nbhyphen":
      return `${t["com.myoxus.text-doc.symbol.nbhyphen"]()} (${formatCodePoint(item.char)})`;
    case "ndash":
      return `${t["com.myoxus.text-doc.symbol.ndash"]()} (${formatCodePoint(item.char)})`;
    case "mdash":
      return `${t["com.myoxus.text-doc.symbol.mdash"]()} (${formatCodePoint(item.char)})`;
    default:
      return `${item.char} (${formatCodePoint(item.char)})`;
  }
}

/**
 * `Insert -> Symbol` picker (`WD-09b-2`) inserting special characters (NBSP,
 * non-breaking hyphen, en/em dash, typographic & math symbols) and `w:sym`
 * symbol-font characters via `insertWordSymbol`.
 */
export function TextDocSymbolPicker({
  session,
  activeStoryId,
  readonly,
}: TextDocSymbolPickerProps) {
  const t = useI18n();
  const [open, setOpen] = useState(false);
  const [customSymFont, setCustomSymFont] = useState("Symbol");
  const [fontError, setFontError] = useState<string | null>(null);

  const disabled = readonly || session.readonly;

  useEffect(() => {
    if (disabled) setOpen(false);
  }, [disabled]);

  const handleOpenChange = useCallback((nextOpen: boolean) => {
    if (nextOpen) {
      setFontError(null);
    }
    setOpen(nextOpen);
  }, []);

  const handleInsert = useCallback(
    (char: string, useSymFont: boolean) => {
      if (disabled) return;
      let cleanFont: string | undefined;
      if (useSymFont) {
        const sanitized = sanitizeWordFontName(customSymFont.trim());
        if (!sanitized) {
          setFontError(t["com.myoxus.text-doc.symbol.font-invalid"]());
          return;
        }
        cleanFont = sanitized;
      }
      setFontError(null);

      const storyId = activeStoryId || BODY_STORY_ID;
      let targetStoryId = storyId;
      let targetBlockId: string | null = null;
      let targetOffset = 0;
      let nextOffset = 0;

      session.transactLocal(() => {
        const sel = session.selection;
        if (sel && sel.storyId === storyId) {
          if (sel.kind === "text") {
            const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
            if (
              ordered.start.blockId !== ordered.end.blockId ||
              ordered.start.offset !== ordered.end.offset
            ) {
              const collapsed = deleteTextSelectionInSession(
                session,
                storyId,
                sel,
              );
              targetBlockId = collapsed.blockId;
              targetOffset = collapsed.offset;
            } else {
              targetBlockId = ordered.start.blockId;
              targetOffset = ordered.start.offset;
            }
          } else if (sel.kind === "object") {
            targetBlockId = sel.blockId;
            targetOffset = sel.offset + 1;
          }
        }

        if (!targetBlockId) {
          const paras = listOrderedStoryBlocks(
            session.ydoc,
            targetStoryId,
          ).filter((b): b is TextDocParaBlock => b.kind === "para");
          if (paras.length > 0) {
            const last = paras[paras.length - 1];
            targetBlockId = last.blockId;
            targetOffset = paragraphAlignedText(
              session,
              targetStoryId,
              last.blockId,
            ).length;
          } else {
            const nested = findFirstParagraphInStoryTree(
              session.ydoc,
              targetStoryId,
            );
            if (!nested) return;
            targetStoryId = nested.storyId;
            targetBlockId = nested.blockId;
            targetOffset = paragraphAlignedText(
              session,
              targetStoryId,
              targetBlockId,
            ).length;
          }
        }

        const baseAttrs = getResolvedTypingAttrsAt(
          session,
          targetStoryId,
          targetBlockId,
          targetOffset,
        );
        const attrs = baseAttrs ? { ...baseAttrs } : undefined;
        if (attrs && !useSymFont) {
          delete attrs.symFont;
        }

        nextOffset = insertWordSymbol(
          session.ydoc,
          targetStoryId,
          targetBlockId,
          targetOffset,
          { char, ...(cleanFont ? { symFont: cleanFont } : {}) },
          { attrs, origin: session.localOrigin },
        );
      });

      if (!targetBlockId) return;
      const committedBlockId = targetBlockId;
      setOpen(false);
      session.setSelection({
        kind: "text",
        storyId: targetStoryId,
        anchor: { blockId: committedBlockId, offset: nextOffset },
        focus: { blockId: committedBlockId, offset: nextOffset },
      });
      requestAnimationFrame(() =>
        focusWordStoryBlock(
          session,
          targetStoryId,
          committedBlockId,
          nextOffset,
        ),
      );
    },
    [activeStoryId, customSymFont, disabled, session, t],
  );

  return (
    <Popover open={open} returnFocus={false} onOpenChange={handleOpenChange}>
      <PopoverTarget>
        <Button
          size="compact"
          variant="plain"
          prefix={<SparklesIcon />}
          disabled={disabled}
          data-testid="text-doc-insert-symbol-btn"
          onMouseDown={keepEditorFocus}
          onClick={() => handleOpenChange(!open)}
        >
          {t["com.myoxus.text-doc.symbol.btn"]()}
        </Button>
      </PopoverTarget>
      <PopoverContent
        className="text-doc-symbol-popover"
        data-testid="text-doc-symbol-popover"
      >
        <Stack gap="sm">
          <Stack gap="2xs">
            <MyoxusText typographySlot="caption" tone="secondary">
              {t["com.myoxus.text-doc.symbol.common"]()}
            </MyoxusText>
            <div className="text-doc-symbol-grid">
              {TEXT_DOC_SPECIAL_CHARACTERS.map((item) => {
                const label = specialCharacterLabel(t, item);
                return (
                  <Tooltip key={item.id} content={label}>
                    <Button
                      size="compact"
                      variant="secondary"
                      className="text-doc-symbol-btn"
                      aria-label={label}
                      data-testid={`text-doc-symbol-${item.id}`}
                      onMouseDown={keepEditorFocus}
                      onClick={() => handleInsert(item.char, false)}
                    >
                      {specialCharacterDisplay(item)}
                    </Button>
                  </Tooltip>
                );
              })}
            </div>
          </Stack>

          <Divider />

          <Stack gap="2xs">
            <MyoxusText typographySlot="caption" tone="secondary">
              {t["com.myoxus.text-doc.symbol.math-greek"]()}
            </MyoxusText>
            <Input
              label={t["com.myoxus.text-doc.symbol.font-label"]()}
              value={customSymFont}
              block
              maxLength={64}
              data-testid="text-doc-symbol-font-input"
              onChange={(val) => {
                setCustomSymFont(val);
                if (fontError) setFontError(null);
              }}
            />
            {fontError ? (
              <SettingsNotice
                tone="error"
                data-testid="text-doc-symbol-font-error"
              >
                {fontError}
              </SettingsNotice>
            ) : null}
            <div className="text-doc-symbol-grid">
              {SYMBOL_FONT_GLYPHS.map((item) => {
                const label = `${item.char} (${formatCodePoint(item.char)})`;
                return (
                  <Tooltip key={item.id} content={label}>
                    <Button
                      size="compact"
                      variant="secondary"
                      className="text-doc-symbol-btn"
                      aria-label={label}
                      data-testid={`text-doc-symbol-${item.id}`}
                      onMouseDown={keepEditorFocus}
                      onClick={() => handleInsert(item.char, true)}
                    >
                      {item.char}
                    </Button>
                  </Tooltip>
                );
              })}
            </div>
          </Stack>
        </Stack>
      </PopoverContent>
    </Popover>
  );
}
