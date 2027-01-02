// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AlignBottomIcon,
  AlignTopIcon,
  BookmarkIcon,
  ChevronDownIcon,
  HashIcon,
  NumberedListIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Group,
  Menu,
  MenuItem,
  MenuSeparator,
  ToolbarRibbonGroup,
} from "@myoxus/ui-facade";
import {
  BODY_STORY_ID,
  listOrderedStoryBlocks,
  normalizeTextSelectionOrder,
  type TextDocParaBlock,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  findFirstParagraphInStoryTree,
  getHeaderFooterConfig,
  insertPageNumberPreset,
  insertWordNote,
  isDisallowedNoteAnchorStory,
  isStoryInsideHeaderOrFooter,
  removeSectionHeaderFooterStory,
  type TextDocNoteKind,
  type TextDocPageNumberPreset,
} from "@virgultum/content/text-doc/notes-ops";
import {
  linkSectionHeaderFooterStory,
  listDocumentSections,
  resolveEffectiveHeaderFooterStoryId,
  type TextDocHeaderFooterKind,
  type TextDocHeaderFooterSlot,
} from "@virgultum/content/text-doc/section-ops";
import {
  type MouseEvent as ReactMouseEvent,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import { focusWordStoryBlock } from "../node-renderers/table-view";
import {
  getResolvedTypingAttrsAt,
  paragraphAlignedText,
} from "../selection-ops";
import type { TextDocInsertGroupProps } from "./index";

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function resolveInsertionPointInStory(
  session: TextDocSession,
  storyId: string,
  preferLastParagraph: boolean,
): { storyId: string; blockId: string; offset: number } | null {
  const sel = session.selection;
  if (sel && sel.storyId === storyId) {
    if (sel.kind === "text") {
      const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
      return {
        storyId,
        blockId: ordered.end.blockId,
        offset: ordered.end.offset,
      };
    }
    if (sel.kind === "object") {
      return {
        storyId,
        blockId: sel.blockId,
        offset: sel.offset + 1,
      };
    }
  }

  const paras = listOrderedStoryBlocks(session.ydoc, storyId).filter(
    (block): block is TextDocParaBlock => block.kind === "para",
  );
  if (paras.length > 0) {
    const target = preferLastParagraph ? paras[paras.length - 1] : paras[0];
    return {
      storyId,
      blockId: target.blockId,
      offset: paragraphAlignedText(session, storyId, target.blockId).length,
    };
  }

  const nested = findFirstParagraphInStoryTree(session.ydoc, storyId);
  if (!nested) return null;
  return {
    storyId: nested.storyId,
    blockId: nested.blockId,
    offset: paragraphAlignedText(session, nested.storyId, nested.blockId)
      .length,
  };
}

/**
 * Insert -> Header & Footer / Page Number / Footnotes & Endnotes ribbon groups
 * (`WD-09a`), backed by `section-ops` and `notes-ops`.
 */
export function TextDocInsertNotesGroup({
  session,
  activeStoryId,
  activeSectionIndex,
  readonly,
  onActivateStory,
  onActivateBand,
}: TextDocInsertGroupProps) {
  const t = useI18n();
  const [docTick, setDocTick] = useState(0);
  const [openMenu, setOpenMenu] = useState<
    "header" | "footer" | "pageNum" | null
  >(null);

  useEffect(() => {
    setDocTick((v) => v + 1);
    const unsub = session.subscribe(() => {
      setDocTick((v) => v + 1);
    });
    return () => {
      unsub();
      setOpenMenu(null);
    };
  }, [session]);

  const disabled = readonly || session.readonly;

  const {
    safeSectionIndex,
    config,
    hasOwnHeader,
    hasOwnFooter,
    hasAnyHeader,
    hasAnyFooter,
    canInsertNote,
    inHeaderOrFooter,
  } = useMemo(() => {
    void docTick;
    const sections = listDocumentSections(session.ydoc);
    const clampedIdx =
      sections.length > 0
        ? Math.max(0, Math.min(activeSectionIndex, sections.length - 1))
        : 0;
    const hfConfig = getHeaderFooterConfig(session.ydoc, clampedIdx);
    const ownHeader = Boolean(
      hfConfig &&
      (hfConfig.headers.default.ownStoryId ||
        hfConfig.headers.first.ownStoryId ||
        hfConfig.headers.even.ownStoryId),
    );
    const ownFooter = Boolean(
      hfConfig &&
      (hfConfig.footers.default.ownStoryId ||
        hfConfig.footers.first.ownStoryId ||
        hfConfig.footers.even.ownStoryId),
    );
    const anyHeader = Boolean(
      hfConfig &&
      (hfConfig.headers.default.effectiveStoryId ||
        (hfConfig.titlePage && hfConfig.headers.first.effectiveStoryId) ||
        (hfConfig.evenOddHeaders && hfConfig.headers.even.effectiveStoryId)),
    );
    const anyFooter = Boolean(
      hfConfig &&
      (hfConfig.footers.default.effectiveStoryId ||
        (hfConfig.titlePage && hfConfig.footers.first.effectiveStoryId) ||
        (hfConfig.evenOddHeaders && hfConfig.footers.even.effectiveStoryId)),
    );
    return {
      safeSectionIndex: clampedIdx,
      config: hfConfig,
      hasOwnHeader: ownHeader,
      hasOwnFooter: ownFooter,
      hasAnyHeader: anyHeader,
      hasAnyFooter: anyFooter,
      canInsertNote: !isDisallowedNoteAnchorStory(session.ydoc, activeStoryId),
      inHeaderOrFooter: isStoryInsideHeaderOrFooter(
        session.ydoc,
        activeStoryId,
      ),
    };
  }, [activeSectionIndex, activeStoryId, docTick, session]);

  const openBand = useCallback(
    (kind: TextDocHeaderFooterKind, slot: TextDocHeaderFooterSlot) => {
      setOpenMenu(null);
      const existing = resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        safeSectionIndex,
        kind,
        slot,
      );
      if (existing) {
        onActivateBand?.({
          storyId: existing,
          sectionIndex: safeSectionIndex,
          kind,
          slot,
        });
        const firstPara = findFirstParagraphInStoryTree(session.ydoc, existing);
        if (firstPara) {
          requestAnimationFrame(() =>
            focusWordStoryBlock(session, firstPara.storyId, firstPara.blockId),
          );
        }
        return;
      }
      if (disabled) return;
      const createdStoryId = linkSectionHeaderFooterStory(
        session.ydoc,
        safeSectionIndex,
        kind,
        slot,
        {},
        session.localOrigin,
      );
      onActivateBand?.({
        storyId: createdStoryId,
        sectionIndex: safeSectionIndex,
        kind,
        slot,
      });
      const firstPara = findFirstParagraphInStoryTree(
        session.ydoc,
        createdStoryId,
      );
      if (firstPara) {
        requestAnimationFrame(() =>
          focusWordStoryBlock(session, firstPara.storyId, firstPara.blockId),
        );
      }
    },
    [disabled, onActivateBand, safeSectionIndex, session],
  );

  const removeBand = useCallback(
    (kind: TextDocHeaderFooterKind) => {
      setOpenMenu(null);
      if (disabled) return;
      removeSectionHeaderFooterStory(
        session.ydoc,
        safeSectionIndex,
        kind,
        undefined,
        session.localOrigin,
      );
    },
    [disabled, safeSectionIndex, session],
  );

  const handleInsertPageNumber = useCallback(
    (
      placement: "top" | "bottom" | "current",
      preset: TextDocPageNumberPreset,
    ) => {
      setOpenMenu(null);
      if (disabled) return;

      if (placement === "current" && inHeaderOrFooter) {
        const point = resolveInsertionPointInStory(
          session,
          activeStoryId,
          false,
        );
        if (!point) return;
        const attrs = getResolvedTypingAttrsAt(
          session,
          point.storyId,
          point.blockId,
          point.offset,
        );
        const result = insertPageNumberPreset(
          session.ydoc,
          point.storyId,
          point.blockId,
          point.offset,
          preset,
          { attrs, origin: session.localOrigin },
        );
        session.setSelection({
          kind: "text",
          storyId: point.storyId,
          anchor: { blockId: point.blockId, offset: result.nextOffset },
          focus: { blockId: point.blockId, offset: result.nextOffset },
        });
        requestAnimationFrame(() =>
          focusWordStoryBlock(
            session,
            point.storyId,
            point.blockId,
            result.nextOffset,
          ),
        );
        return;
      }

      const kind: TextDocHeaderFooterKind =
        placement === "top" ? "header" : "footer";
      let targetStoryId = resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        safeSectionIndex,
        kind,
        "default",
      );
      if (!targetStoryId) {
        targetStoryId = linkSectionHeaderFooterStory(
          session.ydoc,
          safeSectionIndex,
          kind,
          "default",
          {},
          session.localOrigin,
        );
      }

      const point = resolveInsertionPointInStory(session, targetStoryId, false);
      if (!point) return;
      const attrs = getResolvedTypingAttrsAt(
        session,
        point.storyId,
        point.blockId,
        point.offset,
      );
      const result = insertPageNumberPreset(
        session.ydoc,
        point.storyId,
        point.blockId,
        point.offset,
        preset,
        { attrs, origin: session.localOrigin },
      );
      onActivateBand?.(
        {
          storyId: targetStoryId,
          sectionIndex: safeSectionIndex,
          kind,
          slot: "default",
        },
        point.storyId,
      );
      session.setSelection({
        kind: "text",
        storyId: point.storyId,
        anchor: { blockId: point.blockId, offset: result.nextOffset },
        focus: { blockId: point.blockId, offset: result.nextOffset },
      });
      requestAnimationFrame(() =>
        focusWordStoryBlock(
          session,
          point.storyId,
          point.blockId,
          result.nextOffset,
        ),
      );
    },
    [
      activeStoryId,
      disabled,
      inHeaderOrFooter,
      onActivateBand,
      safeSectionIndex,
      session,
    ],
  );

  const handleInsertNote = useCallback(
    (noteKind: TextDocNoteKind) => {
      if (disabled || !canInsertNote) return;
      const anchorStoryId = activeStoryId || BODY_STORY_ID;
      const point = resolveInsertionPointInStory(session, anchorStoryId, true);
      if (!point) return;

      let inserted;
      try {
        inserted = insertWordNote(
          session.ydoc,
          point.storyId,
          point.blockId,
          point.offset,
          noteKind,
          { origin: session.localOrigin },
        );
      } catch {
        return;
      }

      session.setSelection({
        kind: "text",
        storyId: inserted.storyId,
        anchor: { blockId: inserted.noteBlockId, offset: 0 },
        focus: { blockId: inserted.noteBlockId, offset: 0 },
      });
      onActivateStory?.(inserted.storyId);
    },
    [activeStoryId, canInsertNote, disabled, onActivateStory, session],
  );

  return (
    <>
      <ToolbarRibbonGroup
        label={t["com.myoxus.text-doc.ribbon.tab.header-footer"]()}
      >
        <Group gap="2xs" wrap="nowrap">
          <Menu
            rootOptions={{
              open: openMenu === "header",
              onOpenChange: (next) => setOpenMenu(next ? "header" : null),
              returnFocus: false,
            }}
            items={
              <>
                <MenuItem
                  data-testid="text-doc-insert-header-default"
                  disabled={
                    disabled && !config?.headers.default.effectiveStoryId
                  }
                  onSelect={() => openBand("header", "default")}
                >
                  {t["com.myoxus.text-doc.hf.edit-header"]()}
                </MenuItem>
                {config?.titlePage ? (
                  <MenuItem
                    data-testid="text-doc-insert-header-first"
                    disabled={
                      disabled && !config.headers.first.effectiveStoryId
                    }
                    onSelect={() => openBand("header", "first")}
                  >
                    {t["com.myoxus.text-doc.hf.edit-first-header"]()}
                  </MenuItem>
                ) : null}
                {config?.evenOddHeaders ? (
                  <MenuItem
                    data-testid="text-doc-insert-header-even"
                    disabled={disabled && !config.headers.even.effectiveStoryId}
                    onSelect={() => openBand("header", "even")}
                  >
                    {t["com.myoxus.text-doc.hf.edit-even-header"]()}
                  </MenuItem>
                ) : null}
                {!disabled && hasOwnHeader ? (
                  <>
                    <MenuSeparator />
                    <MenuItem
                      type="danger"
                      data-testid="text-doc-insert-header-remove"
                      onSelect={() => removeBand("header")}
                    >
                      {t["com.myoxus.text-doc.hf.remove-header"]()}
                    </MenuItem>
                  </>
                ) : null}
              </>
            }
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<AlignTopIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled && !hasAnyHeader}
              data-testid="text-doc-insert-header-menu"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.text-doc.hf.header"]()}
            </Button>
          </Menu>

          <Menu
            rootOptions={{
              open: openMenu === "footer",
              onOpenChange: (next) => setOpenMenu(next ? "footer" : null),
              returnFocus: false,
            }}
            items={
              <>
                <MenuItem
                  data-testid="text-doc-insert-footer-default"
                  disabled={
                    disabled && !config?.footers.default.effectiveStoryId
                  }
                  onSelect={() => openBand("footer", "default")}
                >
                  {t["com.myoxus.text-doc.hf.edit-footer"]()}
                </MenuItem>
                {config?.titlePage ? (
                  <MenuItem
                    data-testid="text-doc-insert-footer-first"
                    disabled={
                      disabled && !config.footers.first.effectiveStoryId
                    }
                    onSelect={() => openBand("footer", "first")}
                  >
                    {t["com.myoxus.text-doc.hf.edit-first-footer"]()}
                  </MenuItem>
                ) : null}
                {config?.evenOddHeaders ? (
                  <MenuItem
                    data-testid="text-doc-insert-footer-even"
                    disabled={disabled && !config.footers.even.effectiveStoryId}
                    onSelect={() => openBand("footer", "even")}
                  >
                    {t["com.myoxus.text-doc.hf.edit-even-footer"]()}
                  </MenuItem>
                ) : null}
                {!disabled && hasOwnFooter ? (
                  <>
                    <MenuSeparator />
                    <MenuItem
                      type="danger"
                      data-testid="text-doc-insert-footer-remove"
                      onSelect={() => removeBand("footer")}
                    >
                      {t["com.myoxus.text-doc.hf.remove-footer"]()}
                    </MenuItem>
                  </>
                ) : null}
              </>
            }
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<AlignBottomIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled && !hasAnyFooter}
              data-testid="text-doc-insert-footer-menu"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.text-doc.hf.footer"]()}
            </Button>
          </Menu>
        </Group>

        <Group gap="2xs" wrap="nowrap">
          <Menu
            rootOptions={{
              open: openMenu === "pageNum",
              onOpenChange: (next) => setOpenMenu(next ? "pageNum" : null),
              returnFocus: false,
            }}
            items={
              <>
                <MenuItem
                  data-testid="text-doc-insert-page-num-top-page"
                  onSelect={() => handleInsertPageNumber("top", "page")}
                >
                  {t["com.myoxus.text-doc.hf.page-num.top-simple"]()}
                </MenuItem>
                <MenuItem
                  data-testid="text-doc-insert-page-num-top-total"
                  onSelect={() => handleInsertPageNumber("top", "pageOfTotal")}
                >
                  {t["com.myoxus.text-doc.hf.page-num.top-total"]()}
                </MenuItem>
                <MenuSeparator />
                <MenuItem
                  data-testid="text-doc-insert-page-num-bottom-page"
                  onSelect={() => handleInsertPageNumber("bottom", "page")}
                >
                  {t["com.myoxus.text-doc.hf.page-num.bottom-simple"]()}
                </MenuItem>
                <MenuItem
                  data-testid="text-doc-insert-page-num-bottom-total"
                  onSelect={() =>
                    handleInsertPageNumber("bottom", "pageOfTotal")
                  }
                >
                  {t["com.myoxus.text-doc.hf.page-num.bottom-total"]()}
                </MenuItem>
                {inHeaderOrFooter ? (
                  <>
                    <MenuSeparator />
                    <MenuItem
                      data-testid="text-doc-insert-page-num-current-page"
                      onSelect={() => handleInsertPageNumber("current", "page")}
                    >
                      {t["com.myoxus.text-doc.hf.page-num.current-simple"]()}
                    </MenuItem>
                    <MenuItem
                      data-testid="text-doc-insert-page-num-current-total"
                      onSelect={() =>
                        handleInsertPageNumber("current", "pageOfTotal")
                      }
                    >
                      {t["com.myoxus.text-doc.hf.page-num.current-total"]()}
                    </MenuItem>
                  </>
                ) : null}
              </>
            }
          >
            <Button
              size="compact"
              variant="plain"
              prefix={<HashIcon />}
              suffix={<ChevronDownIcon />}
              disabled={disabled}
              data-testid="text-doc-insert-page-number-menu"
              onMouseDown={keepEditorFocus}
            >
              {t["com.myoxus.text-doc.hf.page-number"]()}
            </Button>
          </Menu>
        </Group>
      </ToolbarRibbonGroup>

      <ToolbarRibbonGroup label={t["com.myoxus.text-doc.notes.footnotes"]()}>
        <Group gap="2xs" wrap="nowrap">
          <Button
            size="compact"
            variant="plain"
            prefix={<NumberedListIcon />}
            disabled={disabled || !canInsertNote}
            data-testid="text-doc-insert-footnote-btn"
            onMouseDown={keepEditorFocus}
            onClick={() => handleInsertNote("footnote")}
          >
            {t["com.myoxus.text-doc.notes.insert-footnote"]()}
          </Button>
        </Group>
        <Group gap="2xs" wrap="nowrap">
          <Button
            size="compact"
            variant="plain"
            prefix={<BookmarkIcon />}
            disabled={disabled || !canInsertNote}
            data-testid="text-doc-insert-endnote-btn"
            onMouseDown={keepEditorFocus}
            onClick={() => handleInsertNote("endnote")}
          >
            {t["com.myoxus.text-doc.notes.insert-endnote"]()}
          </Button>
        </Group>
      </ToolbarRibbonGroup>
    </>
  );
}
