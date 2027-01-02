// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import {
  AlignBottomIcon,
  AlignTopIcon,
  ChevronDownIcon,
  ChevronLeftIcon,
  ChevronRightIcon,
  CloseIcon,
  HashIcon,
  LinkIcon,
  Settings2Icon,
  UnlinkIcon,
} from "@myoxus/icons/react";
import {
  Button,
  Checkbox,
  Group,
  Input,
  Menu,
  MenuItem,
  MyoxusText,
  Popover,
  PopoverContent,
  PopoverTarget,
  Select,
  Stack,
  ToolbarRibbonGroup,
  ToolbarRibbonRow,
  ToolbarScrollGroup,
} from "@myoxus/ui-facade";
import {
  normalizeTextSelectionOrder,
  type TextDocSession,
} from "@virgultum/content/text-doc";
import {
  findFirstParagraphInStoryTree,
  getHeaderFooterConfig,
  insertPageNumberPreset,
  isStoryDescendantOf,
  setDifferentFirstPage,
  setDifferentOddAndEvenPages,
  setHeaderFooterLinkToPrevious,
  updateSectionPageNumbering,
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

import { focusWordStoryBlock } from "./node-renderers/table-view";
import type { TextDocActiveHeaderFooterBand } from "./section-sheet";
import {
  getResolvedTypingAttrsAt,
  paragraphAlignedText,
} from "./selection-ops";

export interface TextDocHeaderFooterContextRibbonProps {
  readonly session: TextDocSession;
  readonly activeStoryId?: string;
  readonly activeBand: TextDocActiveHeaderFooterBand | null;
  readonly readonly: boolean;
  readonly onActivateBand?: (
    band: TextDocActiveHeaderFooterBand,
    storyId?: string,
  ) => void;
  readonly onCloseHeaderFooter?: () => void;
}

const PAGE_NUM_FORMAT_OPTIONS = [
  { value: "decimal", label: "1, 2, 3, …" },
  { value: "lowerRoman", label: "i, ii, iii, …" },
  { value: "upperRoman", label: "I, II, III, …" },
  { value: "lowerLetter", label: "a, b, c, …" },
  { value: "upperLetter", label: "A, B, C, …" },
] as const;

const MAX_PAGE_NUM_START = 32_767;
const NON_NEG_INT_RE = /^\d+$/;

function keepEditorFocus(event: ReactMouseEvent<HTMLElement>) {
  event.preventDefault();
}

function slotDisplayLabel(
  t: ReturnType<typeof useI18n>,
  slot: TextDocHeaderFooterSlot,
): string {
  if (slot === "first") return t["common.first-page"]();
  if (slot === "even") return t["com.myoxus.text-doc.hf.slot.even"]();
  return t["com.myoxus.sidebar.common.default"]();
}

/**
 * Contextual 2-row Header & Footer Ribbon (`WD-09a`) providing section/band/slot
 * navigation, Different First Page, Different Odd & Even, Link to Previous,
 * `PAGE`/`NUMPAGES` presets, and `NumFormat`/restart page numbering controls.
 */
export function TextDocHeaderFooterContextRibbon({
  session,
  activeStoryId,
  activeBand,
  readonly,
  onActivateBand,
  onCloseHeaderFooter,
}: TextDocHeaderFooterContextRibbonProps) {
  const t = useI18n();
  const [docTick, setDocTick] = useState(0);
  const [slotMenuOpen, setSlotMenuOpen] = useState(false);
  const [formatPopoverOpen, setFormatPopoverOpen] = useState(false);
  const [draftFormat, setDraftFormat] = useState("decimal");
  const [draftContinue, setDraftContinue] = useState(true);
  const [draftStart, setDraftStart] = useState("1");

  useEffect(() => {
    setDocTick((v) => v + 1);
    const unsub = session.subscribe(() => {
      setDocTick((v) => v + 1);
    });
    return () => {
      unsub();
      setSlotMenuOpen(false);
      setFormatPopoverOpen(false);
    };
  }, [session]);

  const disabled = readonly || session.readonly;
  const currentSlot: TextDocHeaderFooterSlot = activeBand?.slot ?? "default";

  const { sections, config, slotState } = useMemo(() => {
    void docTick;
    const secs = listDocumentSections(session.ydoc);
    if (!activeBand) {
      return { sections: secs, config: null, slotState: null };
    }
    const cfg = getHeaderFooterConfig(session.ydoc, activeBand.sectionIndex);
    const state = cfg
      ? activeBand.kind === "header"
        ? cfg.headers[currentSlot]
        : cfg.footers[currentSlot]
      : null;
    return { sections: secs, config: cfg, slotState: state };
  }, [activeBand, currentSlot, docTick, session.ydoc]);

  const focusBandFirstPara = useCallback(
    (storyId: string) => {
      const firstPara = findFirstParagraphInStoryTree(session.ydoc, storyId);
      if (firstPara) {
        requestAnimationFrame(() =>
          focusWordStoryBlock(session, firstPara.storyId, firstPara.blockId),
        );
      }
    },
    [session],
  );

  const activateOrCreateBand = useCallback(
    (
      sectionIndex: number,
      kind: TextDocHeaderFooterKind,
      slot: TextDocHeaderFooterSlot,
    ) => {
      setSlotMenuOpen(false);
      const existing = resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        sectionIndex,
        kind,
        slot,
      );
      if (existing) {
        onActivateBand?.({ storyId: existing, sectionIndex, kind, slot });
        focusBandFirstPara(existing);
        return;
      }
      if (disabled) return;
      const created = linkSectionHeaderFooterStory(
        session.ydoc,
        sectionIndex,
        kind,
        slot,
        {},
        session.localOrigin,
      );
      onActivateBand?.({ storyId: created, sectionIndex, kind, slot });
      focusBandFirstPara(created);
    },
    [disabled, focusBandFirstPara, onActivateBand, session],
  );

  const handleToggleDifferentFirst = useCallback(
    (checked: boolean) => {
      if (disabled || !activeBand) return;
      setDifferentFirstPage(
        session.ydoc,
        activeBand.sectionIndex,
        checked,
        session.localOrigin,
      );
      if (!checked && currentSlot === "first") {
        const fallback = resolveEffectiveHeaderFooterStoryId(
          session.ydoc,
          activeBand.sectionIndex,
          activeBand.kind,
          "default",
        );
        if (fallback) {
          onActivateBand?.({
            storyId: fallback,
            sectionIndex: activeBand.sectionIndex,
            kind: activeBand.kind,
            slot: "default",
          });
          focusBandFirstPara(fallback);
        } else {
          onCloseHeaderFooter?.();
        }
      }
    },
    [
      activeBand,
      currentSlot,
      disabled,
      focusBandFirstPara,
      onActivateBand,
      onCloseHeaderFooter,
      session,
    ],
  );

  const handleToggleOddEven = useCallback(
    (checked: boolean) => {
      if (disabled || !activeBand) return;
      setDifferentOddAndEvenPages(session.ydoc, checked, session.localOrigin);
      if (!checked && currentSlot === "even") {
        const fallback = resolveEffectiveHeaderFooterStoryId(
          session.ydoc,
          activeBand.sectionIndex,
          activeBand.kind,
          "default",
        );
        if (fallback) {
          onActivateBand?.({
            storyId: fallback,
            sectionIndex: activeBand.sectionIndex,
            kind: activeBand.kind,
            slot: "default",
          });
          focusBandFirstPara(fallback);
        } else {
          onCloseHeaderFooter?.();
        }
      }
    },
    [
      activeBand,
      currentSlot,
      disabled,
      focusBandFirstPara,
      onActivateBand,
      onCloseHeaderFooter,
      session,
    ],
  );

  const handleToggleLinkToPrevious = useCallback(() => {
    if (
      disabled ||
      !activeBand ||
      !slotState ||
      activeBand.sectionIndex === 0
    ) {
      return;
    }
    const nextLinked = !slotState.linkedToPrevious;
    const nextStoryId = setHeaderFooterLinkToPrevious(
      session.ydoc,
      activeBand.sectionIndex,
      activeBand.kind,
      currentSlot,
      nextLinked,
      session.localOrigin,
    );
    if (nextStoryId) {
      onActivateBand?.({
        storyId: nextStoryId,
        sectionIndex: activeBand.sectionIndex,
        kind: activeBand.kind,
        slot: currentSlot,
      });
      focusBandFirstPara(nextStoryId);
    } else {
      onCloseHeaderFooter?.();
    }
  }, [
    activeBand,
    currentSlot,
    disabled,
    focusBandFirstPara,
    onActivateBand,
    onCloseHeaderFooter,
    session,
    slotState,
  ]);

  const handleStepSection = useCallback(
    (delta: -1 | 1) => {
      if (!activeBand) return;
      const targetIndex = activeBand.sectionIndex + delta;
      const targetSection = sections[targetIndex];
      if (!targetSection) return;
      const targetSlot: TextDocHeaderFooterSlot =
        currentSlot === "first" && !targetSection.props.titlePage
          ? "default"
          : currentSlot;
      activateOrCreateBand(targetIndex, activeBand.kind, targetSlot);
    },
    [activateOrCreateBand, activeBand, currentSlot, sections],
  );

  const handleInsertPreset = useCallback(
    (preset: TextDocPageNumberPreset) => {
      if (disabled || !activeBand) return;
      const sel = session.selection;
      const preferredStoryId =
        activeStoryId &&
        isStoryDescendantOf(session.ydoc, activeStoryId, activeBand.storyId)
          ? activeStoryId
          : activeBand.storyId;

      let targetStoryId = preferredStoryId;
      let targetBlockId: string | null = null;
      let targetOffset = 0;

      if (
        sel &&
        isStoryDescendantOf(session.ydoc, sel.storyId, activeBand.storyId)
      ) {
        if (sel.kind === "text") {
          const ordered = normalizeTextSelectionOrder(session.ydoc, sel);
          targetStoryId = sel.storyId;
          targetBlockId = ordered.end.blockId;
          targetOffset = ordered.end.offset;
        } else if (sel.kind === "object") {
          targetStoryId = sel.storyId;
          targetBlockId = sel.blockId;
          targetOffset = sel.offset + 1;
        }
      }

      if (!targetBlockId) {
        const firstPara =
          findFirstParagraphInStoryTree(session.ydoc, targetStoryId) ??
          findFirstParagraphInStoryTree(session.ydoc, activeBand.storyId);
        if (!firstPara) return;
        targetStoryId = firstPara.storyId;
        targetBlockId = firstPara.blockId;
        targetOffset = paragraphAlignedText(
          session,
          targetStoryId,
          targetBlockId,
        ).length;
      }

      const attrs = getResolvedTypingAttrsAt(
        session,
        targetStoryId,
        targetBlockId,
        targetOffset,
      );
      const res = insertPageNumberPreset(
        session.ydoc,
        targetStoryId,
        targetBlockId,
        targetOffset,
        preset,
        { attrs, origin: session.localOrigin },
      );
      session.setSelection({
        kind: "text",
        storyId: targetStoryId,
        anchor: { blockId: targetBlockId, offset: res.nextOffset },
        focus: { blockId: targetBlockId, offset: res.nextOffset },
      });
      requestAnimationFrame(() =>
        focusWordStoryBlock(
          session,
          targetStoryId,
          targetBlockId,
          res.nextOffset,
        ),
      );
    },
    [activeBand, activeStoryId, disabled, session],
  );

  const handleOpenFormatPopover = useCallback(
    (nextOpen: boolean) => {
      if (nextOpen && config) {
        setDraftFormat(config.pageNumFormat || "decimal");
        setDraftContinue(config.pageNumStart === null);
        setDraftStart(
          config.pageNumStart !== null ? String(config.pageNumStart) : "1",
        );
      }
      setFormatPopoverOpen(nextOpen);
    },
    [config],
  );

  const trimmedStart = draftStart.trim();
  const parsedStart = NON_NEG_INT_RE.test(trimmedStart)
    ? Number.parseInt(trimmedStart, 10)
    : Number.NaN;
  const startValid =
    draftContinue ||
    (Number.isInteger(parsedStart) &&
      parsedStart >= 0 &&
      parsedStart <= MAX_PAGE_NUM_START);

  const handleApplyPageNumberFormat = useCallback(() => {
    if (disabled || !activeBand || !startValid) return;
    updateSectionPageNumbering(
      session.ydoc,
      activeBand.sectionIndex,
      {
        format: draftFormat,
        start: draftContinue ? null : parsedStart,
      },
      session.localOrigin,
    );
    setFormatPopoverOpen(false);
  }, [
    activeBand,
    disabled,
    draftContinue,
    draftFormat,
    parsedStart,
    session,
    startValid,
  ]);

  const formatSelectOptions = useMemo(() => {
    const exists = PAGE_NUM_FORMAT_OPTIONS.some(
      (opt) => opt.value === draftFormat,
    );
    return exists
      ? [...PAGE_NUM_FORMAT_OPTIONS]
      : [
          ...PAGE_NUM_FORMAT_OPTIONS,
          { value: draftFormat, label: draftFormat },
        ];
  }, [draftFormat]);

  if (!activeBand || !config || !slotState) {
    return null;
  }

  const oppositeKind: TextDocHeaderFooterKind =
    activeBand.kind === "header" ? "footer" : "header";
  const oppositeEffective = resolveEffectiveHeaderFooterStoryId(
    session.ydoc,
    activeBand.sectionIndex,
    oppositeKind,
    currentSlot,
  );
  const canSwitchKind = !disabled || oppositeEffective !== null;

  const prevSectionIndex = activeBand.sectionIndex - 1;
  const nextSectionIndex = activeBand.sectionIndex + 1;
  const hasPrevSection = prevSectionIndex >= 0;
  const hasNextSection = nextSectionIndex < sections.length;

  const prevSectionSlot: TextDocHeaderFooterSlot =
    hasPrevSection &&
    currentSlot === "first" &&
    !sections[prevSectionIndex]?.props.titlePage
      ? "default"
      : currentSlot;
  const nextSectionSlot: TextDocHeaderFooterSlot =
    hasNextSection &&
    currentSlot === "first" &&
    !sections[nextSectionIndex]?.props.titlePage
      ? "default"
      : currentSlot;

  const canGoPrevSection =
    hasPrevSection &&
    (!disabled ||
      resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        prevSectionIndex,
        activeBand.kind,
        prevSectionSlot,
      ) !== null);
  const canGoNextSection =
    hasNextSection &&
    (!disabled ||
      resolveEffectiveHeaderFooterStoryId(
        session.ydoc,
        nextSectionIndex,
        activeBand.kind,
        nextSectionSlot,
      ) !== null);

  return (
    <ToolbarRibbonRow band="primary">
      <ToolbarScrollGroup>
        <ToolbarRibbonGroup label={t["com.myoxus.cmdk.category.navigation"]()}>
          <Group gap="2xs" wrap="nowrap">
            <Button
              size="compact"
              variant="plain"
              prefix={
                oppositeKind === "footer" ? (
                  <AlignBottomIcon />
                ) : (
                  <AlignTopIcon />
                )
              }
              disabled={!canSwitchKind}
              data-testid="text-doc-hf-switch-kind"
              onMouseDown={keepEditorFocus}
              onClick={() =>
                activateOrCreateBand(
                  activeBand.sectionIndex,
                  oppositeKind,
                  currentSlot,
                )
              }
            >
              {oppositeKind === "footer"
                ? t["com.myoxus.text-doc.hf.go-to-footer"]()
                : t["com.myoxus.text-doc.hf.go-to-header"]()}
            </Button>

            <Menu
              rootOptions={{
                open: slotMenuOpen,
                onOpenChange: setSlotMenuOpen,
                returnFocus: false,
              }}
              items={
                <>
                  <MenuItem
                    checked={currentSlot === "default"}
                    data-testid="text-doc-hf-slot-default"
                    disabled={
                      disabled &&
                      resolveEffectiveHeaderFooterStoryId(
                        session.ydoc,
                        activeBand.sectionIndex,
                        activeBand.kind,
                        "default",
                      ) === null
                    }
                    onSelect={() =>
                      activateOrCreateBand(
                        activeBand.sectionIndex,
                        activeBand.kind,
                        "default",
                      )
                    }
                  >
                    {t["com.myoxus.sidebar.common.default"]()}
                  </MenuItem>
                  <MenuItem
                    checked={currentSlot === "first"}
                    data-testid="text-doc-hf-slot-first"
                    disabled={
                      !config.titlePage ||
                      (disabled &&
                        resolveEffectiveHeaderFooterStoryId(
                          session.ydoc,
                          activeBand.sectionIndex,
                          activeBand.kind,
                          "first",
                        ) === null)
                    }
                    onSelect={() =>
                      activateOrCreateBand(
                        activeBand.sectionIndex,
                        activeBand.kind,
                        "first",
                      )
                    }
                  >
                    {t["common.first-page"]()}
                  </MenuItem>
                  <MenuItem
                    checked={currentSlot === "even"}
                    data-testid="text-doc-hf-slot-even"
                    disabled={
                      !config.evenOddHeaders ||
                      (disabled &&
                        resolveEffectiveHeaderFooterStoryId(
                          session.ydoc,
                          activeBand.sectionIndex,
                          activeBand.kind,
                          "even",
                        ) === null)
                    }
                    onSelect={() =>
                      activateOrCreateBand(
                        activeBand.sectionIndex,
                        activeBand.kind,
                        "even",
                      )
                    }
                  >
                    {t["com.myoxus.text-doc.hf.slot.even"]()}
                  </MenuItem>
                </>
              }
            >
              <Button
                size="compact"
                variant="secondary"
                suffix={<ChevronDownIcon />}
                aria-label={`${t["com.myoxus.text-doc.hf.slot-menu-label"]()} · ${slotDisplayLabel(t, currentSlot)}`}
                data-testid="text-doc-hf-slot-menu"
                onMouseDown={keepEditorFocus}
              >
                {slotDisplayLabel(t, currentSlot)}
              </Button>
            </Menu>
          </Group>

          <Group gap="2xs" wrap="nowrap">
            <Button
              size="compact"
              variant="plain"
              prefix={<ChevronLeftIcon />}
              disabled={!canGoPrevSection}
              data-testid="text-doc-hf-prev-section"
              onMouseDown={keepEditorFocus}
              onClick={() => handleStepSection(-1)}
            >
              {t["com.myoxus.text-doc.hf.prev-section"]()}
            </Button>
            <Button
              size="compact"
              variant="plain"
              suffix={<ChevronRightIcon />}
              disabled={!canGoNextSection}
              data-testid="text-doc-hf-next-section"
              onMouseDown={keepEditorFocus}
              onClick={() => handleStepSection(1)}
            >
              {t["com.myoxus.text-doc.hf.next-section"]()}
            </Button>
          </Group>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup label={t["com.myoxus.text-doc.hf.options"]()}>
          <Group gap="sm" align="center" wrap="nowrap">
            <Checkbox
              size="xs"
              checked={config.titlePage}
              disabled={disabled}
              label={t["com.myoxus.text-doc.hf.different-first-page"]()}
              data-testid="text-doc-hf-different-first"
              onChange={(_ev, checked) => handleToggleDifferentFirst(checked)}
            />
            <Button
              size="compact"
              variant={slotState.linkedToPrevious ? "primary" : "secondary"}
              prefix={
                slotState.linkedToPrevious ? <LinkIcon /> : <UnlinkIcon />
              }
              aria-pressed={slotState.linkedToPrevious}
              disabled={disabled || activeBand.sectionIndex === 0}
              data-testid="text-doc-hf-link-previous"
              onMouseDown={keepEditorFocus}
              onClick={handleToggleLinkToPrevious}
            >
              {t["com.myoxus.text-doc.hf.link-to-previous"]()}
            </Button>
          </Group>
          <Group gap="sm" align="center" wrap="nowrap">
            <Checkbox
              size="xs"
              checked={config.evenOddHeaders}
              disabled={disabled}
              label={t["com.myoxus.text-doc.hf.different-odd-even"]()}
              data-testid="text-doc-hf-even-odd"
              onChange={(_ev, checked) => handleToggleOddEven(checked)}
            />
          </Group>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup label={t["com.myoxus.text-doc.hf.page-number"]()}>
          <Group gap="2xs" wrap="nowrap">
            <Button
              size="compact"
              variant="plain"
              prefix={<HashIcon />}
              disabled={disabled}
              data-testid="text-doc-hf-insert-page"
              onMouseDown={keepEditorFocus}
              onClick={() => handleInsertPreset("page")}
            >
              {t["com.myoxus.text-doc.hf.page-num.preset-page"]()}
            </Button>
            <Button
              size="compact"
              variant="plain"
              disabled={disabled}
              data-testid="text-doc-hf-insert-page-of-total"
              onMouseDown={keepEditorFocus}
              onClick={() => handleInsertPreset("pageOfTotal")}
            >
              {t["com.myoxus.text-doc.hf.page-num.preset-total"]()}
            </Button>
          </Group>

          <Group gap="2xs" wrap="nowrap">
            <Popover
              open={formatPopoverOpen}
              returnFocus={false}
              onOpenChange={handleOpenFormatPopover}
            >
              <PopoverTarget>
                <Button
                  size="compact"
                  variant="secondary"
                  prefix={<Settings2Icon />}
                  disabled={disabled}
                  data-testid="text-doc-hf-page-num-format-btn"
                  onMouseDown={keepEditorFocus}
                  onClick={() => handleOpenFormatPopover(!formatPopoverOpen)}
                >
                  {t["com.myoxus.text-doc.hf.page-num.format-btn"]()}
                </Button>
              </PopoverTarget>
              <PopoverContent
                className="text-doc-hf-popover"
                data-testid="text-doc-hf-page-num-format-popover"
              >
                <Stack gap="sm">
                  <MyoxusText typographySlot="label-compact">
                    {t["com.myoxus.text-doc.hf.page-num.format-btn"]()}
                  </MyoxusText>
                  <Select
                    label={t["com.myoxus.editor.context-menu.format"]()}
                    value={draftFormat}
                    block
                    disabled={disabled}
                    data={formatSelectOptions}
                    data-testid="text-doc-hf-page-num-format-select"
                    onChange={(val) => {
                      if (val) setDraftFormat(val);
                    }}
                  />
                  <Checkbox
                    checked={draftContinue}
                    disabled={disabled}
                    label={t["com.myoxus.text-doc.hf.page-num.continue"]()}
                    data-testid="text-doc-hf-page-num-continue"
                    onChange={(_ev, checked) => setDraftContinue(checked)}
                  />
                  {!draftContinue ? (
                    <Input
                      label={t[
                        "com.myoxus.text-doc.layout.line-numbers.start-at"
                      ]()}
                      value={draftStart}
                      disabled={disabled}
                      className="text-doc-hf-num-input"
                      data-testid="text-doc-hf-page-num-start-input"
                      onChange={(val) => setDraftStart(val)}
                      onEnter={handleApplyPageNumberFormat}
                    />
                  ) : null}
                  <Group justify="flex-end" gap="xs">
                    <Button
                      size="compact"
                      variant="primary"
                      disabled={disabled || !startValid}
                      data-testid="text-doc-hf-page-num-format-apply"
                      onClick={handleApplyPageNumberFormat}
                    >
                      {t["Apply"]()}
                    </Button>
                  </Group>
                </Stack>
              </PopoverContent>
            </Popover>
          </Group>
        </ToolbarRibbonGroup>

        <ToolbarRibbonGroup label={t["com.myoxus.peek-view-controls.close"]()}>
          <Button
            size="compact"
            variant="secondary"
            prefix={<CloseIcon />}
            data-testid="text-doc-hf-ribbon-close"
            onClick={() => onCloseHeaderFooter?.()}
          >
            {t["com.myoxus.text-doc.canvas.close-hf"]()}
          </Button>
        </ToolbarRibbonGroup>
      </ToolbarScrollGroup>
    </ToolbarRibbonRow>
  );
}
