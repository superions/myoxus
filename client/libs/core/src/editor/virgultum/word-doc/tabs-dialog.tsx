// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { useI18n } from "@myoxus/i18n";
import { DeleteIcon, PlusIcon } from "@myoxus/icons/react";
import {
  Button,
  Divider,
  Group,
  IconButton,
  Input,
  Modal,
  MyoxusText,
  Select,
  Stack,
} from "@myoxus/ui-facade";
import type {
  WordDocSession,
  WordDocTabStop,
} from "@virgultum/content/word-doc";
import {
  getWordDocStyleSheet,
  resolveEffectiveParaProps,
} from "@virgultum/content/word-doc/styles-ops";
import { useCallback, useEffect, useMemo, useState } from "react";

import { resolveWordSelection } from "./selection-ops";

const PT_PER_CM = 72 / 2.54;
const PT_PER_IN = 72;
const MAX_TAB_POS_PT = 1584;

type EditableTabAlign = "left" | "center" | "right" | "decimal" | "bar";
type EditableTabLeader = "none" | "dot" | "hyphen" | "underscore" | "middleDot";

export interface WordDocTabsDialogProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly session: WordDocSession;
  readonly activeStoryId: string;
  readonly readonly: boolean;
  readonly onRestoreEditorFocus?: () => void;
}

/**
 * Keyboard-accessible Paragraph Tabs dialog giving full keyboard parity with
 * the horizontal Ruler: inspect, add, select to edit alignment/leader in-place,
 * clear single stop (including inherited style stops via OOXML `align: "clear"`),
 * or clear all tab stops across the active paragraph(s).
 */
export function WordDocTabsDialog({
  open,
  onOpenChange,
  session,
  activeStoryId,
  readonly,
  onRestoreEditorFocus,
}: WordDocTabsDialogProps) {
  const t = useI18n();
  const disabled = readonly || session.readonly;
  const useInches = t.language.toLowerCase().startsWith("en-us");
  const ptPerUnit = useInches ? PT_PER_IN : PT_PER_CM;
  const unitLabel = useInches ? "in" : "cm";

  const numberFormatter = useMemo(
    () =>
      new Intl.NumberFormat(t.language, {
        minimumFractionDigits: 2,
        maximumFractionDigits: 2,
      }),
    [t.language],
  );

  const [draftTabs, setDraftTabs] = useState<WordDocTabStop[]>([]);
  const [editingPosPt, setEditingPosPt] = useState<number | null>(null);
  const [posInput, setPosInput] = useState("");
  const [align, setAlign] = useState<EditableTabAlign>("left");
  const [leader, setLeader] = useState<EditableTabLeader>("none");
  const [inputError, setInputError] = useState<string | null>(null);

  const formatUnit = useCallback(
    (pt: number) => numberFormatter.format(pt / ptPerUnit),
    [numberFormatter, ptPerUnit],
  );

  const closeAndRestoreFocus = useCallback(() => {
    onOpenChange(false);
    if (onRestoreEditorFocus) {
      requestAnimationFrame(() => onRestoreEditorFocus());
    }
  }, [onOpenChange, onRestoreEditorFocus]);

  // Hydrate draft tab list whenever the modal opens.
  useEffect(() => {
    if (!open) return;
    const { storyId, paragraphs } = resolveWordSelection(
      session,
      activeStoryId,
    );
    const first = paragraphs[0];
    if (!first) {
      setDraftTabs([]);
      setEditingPosPt(null);
      return;
    }
    const blk = session.getBlock(storyId, first.blockId);
    if (!blk || blk.kind !== "para") {
      setDraftTabs([]);
      setEditingPosPt(null);
      return;
    }
    const sheet = getWordDocStyleSheet(session.ydoc);
    const effectiveResolved = resolveEffectiveParaProps(
      sheet,
      blk.props,
    ).resolved;
    setDraftTabs(
      effectiveResolved.tabs
        .filter((tab) => tab.align !== "clear")
        .map((tab) => ({ ...tab })),
    );
    setEditingPosPt(null);
    setPosInput("");
    setAlign("left");
    setLeader("none");
    setInputError(null);
  }, [activeStoryId, open, session]);

  const alignOptions = useMemo(
    () => [
      { value: "left", label: t["com.myoxus.editor.toolbar.align-left"]() },
      { value: "center", label: t["com.myoxus.editor.toolbar.align-center"]() },
      { value: "right", label: t["com.myoxus.editor.toolbar.align-right"]() },
      {
        value: "decimal",
        label: t["com.myoxus.word-doc.tabs.align-decimal"](),
      },
      { value: "bar", label: t["com.myoxus.word-doc.tabs.align-bar"]() },
    ],
    [t],
  );

  const leaderOptions = useMemo(
    () => [
      { value: "none", label: t["com.myoxus.word-doc.tabs.leader-none"]() },
      { value: "dot", label: t["com.myoxus.word-doc.tabs.leader-dot"]() },
      { value: "hyphen", label: t["com.myoxus.word-doc.tabs.leader-hyphen"]() },
      {
        value: "underscore",
        label: t["com.myoxus.word-doc.tabs.leader-underscore"](),
      },
      {
        value: "middleDot",
        label: t["com.myoxus.word-doc.tabs.leader-middle-dot"](),
      },
    ],
    [t],
  );

  const handleSelectRow = useCallback(
    (tab: WordDocTabStop) => {
      setEditingPosPt(tab.pos);
      setPosInput(formatUnit(tab.pos));
      setAlign(
        tab.align && tab.align !== "clear"
          ? (tab.align as EditableTabAlign)
          : "left",
      );
      setLeader((tab.leader as EditableTabLeader | undefined) ?? "none");
      setInputError(null);
    },
    [formatUnit],
  );

  const handleAddOrUpdate = useCallback(() => {
    if (disabled) return;
    let posPt: number;
    if (editingPosPt !== null && posInput.trim() === formatUnit(editingPosPt)) {
      posPt = editingPosPt;
    } else {
      const normalized = posInput.trim().replace(",", ".");
      const numeric = Number(normalized);
      if (!Number.isFinite(numeric) || numeric <= 0) {
        setInputError(t["com.myoxus.word-doc.tabs.invalid-position"]());
        return;
      }
      posPt = Math.round(numeric * ptPerUnit * 10) / 10;
    }
    if (posPt <= 0 || posPt > MAX_TAB_POS_PT) {
      setInputError(t["com.myoxus.word-doc.tabs.invalid-position"]());
      return;
    }
    setInputError(null);
    setDraftTabs((prev) => {
      const filtered = prev.filter((item) => {
        if (editingPosPt !== null && Math.abs(item.pos - editingPosPt) < 0.05) {
          return false;
        }
        return Math.abs(item.pos - posPt) >= 0.5;
      });
      const next: WordDocTabStop = { pos: posPt, align, leader };
      return [...filtered, next].sort((a, b) => a.pos - b.pos);
    });
    setEditingPosPt(null);
    setPosInput("");
  }, [
    align,
    disabled,
    editingPosPt,
    formatUnit,
    leader,
    posInput,
    ptPerUnit,
    t,
  ]);

  const handleRemove = useCallback((pos: number) => {
    setDraftTabs((prev) =>
      prev.filter((item) => Math.abs(item.pos - pos) >= 0.05),
    );
    setEditingPosPt((prev) =>
      prev !== null && Math.abs(prev - pos) < 0.05 ? null : prev,
    );
  }, []);

  const handleClearAll = useCallback(() => {
    setDraftTabs([]);
    setEditingPosPt(null);
  }, []);

  const handleSave = useCallback(() => {
    if (disabled) {
      closeAndRestoreFocus();
      return;
    }
    const { storyId, paragraphs } = resolveWordSelection(
      session,
      activeStoryId,
    );
    if (paragraphs.length > 0) {
      const sheet = getWordDocStyleSheet(session.ydoc);
      session.transactLocal(() => {
        for (const para of paragraphs) {
          const existing = session.getBlock(storyId, para.blockId);
          if (!existing || existing.kind !== "para") continue;
          const inheritedForPara = resolveEffectiveParaProps(sheet, {
            ...existing.props,
            tabs: undefined,
          })
            .resolved.tabs.filter((tab) => tab.align !== "clear")
            .map((tab) => tab.pos);
          const clearDirectives: WordDocTabStop[] = inheritedForPara
            .filter(
              (inheritedPos) =>
                !draftTabs.some(
                  (tItem) => Math.abs(tItem.pos - inheritedPos) < 0.5,
                ),
            )
            .map((pos) => ({ pos, align: "clear" as const }));
          const persistedTabs: WordDocTabStop[] = [
            ...clearDirectives,
            ...draftTabs.map((tab) => ({ ...tab })),
          ].sort((a, b) => a.pos - b.pos);
          session.setParagraphProps(storyId, para.blockId, {
            tabs: persistedTabs.length > 0 ? persistedTabs : null,
          });
        }
      });
    }
    closeAndRestoreFocus();
  }, [activeStoryId, closeAndRestoreFocus, disabled, draftTabs, session]);

  return (
    <Modal
      open={open}
      onOpenChange={(next) => {
        if (!next) closeAndRestoreFocus();
        else onOpenChange(true);
      }}
      returnFocus={false}
      title={t["com.myoxus.word-doc.tabs.title"]()}
      contentOptions={{ "data-testid": "word-doc-tabs-dialog" }}
    >
      <Stack gap="md">
        <Group align="flex-end" gap="xs" wrap="wrap">
          <Input
            label={t["com.myoxus.word-doc.tabs.position-label"]({
              unit: unitLabel,
            })}
            placeholder={useInches ? formatUnit(108) : formatUnit(99.21)}
            value={posInput}
            disabled={disabled}
            data-testid="word-doc-tabs-position-input"
            onChange={(value) => {
              setPosInput(value);
              if (
                editingPosPt !== null &&
                value.trim() !== formatUnit(editingPosPt)
              ) {
                setEditingPosPt(null);
              }
              if (inputError) setInputError(null);
            }}
            onEnter={handleAddOrUpdate}
          />
          <Select
            label={t["com.myoxus.editor.toolbar.alignment"]()}
            value={align}
            disabled={disabled}
            data={alignOptions}
            data-testid="word-doc-tabs-align-select"
            onChange={(val) => {
              if (val) setAlign(val as EditableTabAlign);
            }}
          />
          <Select
            label={t["com.myoxus.word-doc.tabs.leader-label"]()}
            value={leader}
            disabled={disabled}
            data={leaderOptions}
            data-testid="word-doc-tabs-leader-select"
            onChange={(val) => {
              if (val) setLeader(val as EditableTabLeader);
            }}
          />
          <Button
            size="sm"
            variant="secondary"
            prefix={<PlusIcon />}
            disabled={disabled || !posInput.trim()}
            data-testid="word-doc-tabs-add"
            onClick={handleAddOrUpdate}
          >
            {t["com.myoxus.word-doc.tabs.set"]()}
          </Button>
        </Group>

        {inputError ? (
          <MyoxusText tone="danger" typographySlot="caption">
            {inputError}
          </MyoxusText>
        ) : null}

        <Divider />

        <Stack gap="xs" data-testid="word-doc-tabs-list">
          {draftTabs.length === 0 ? (
            <MyoxusText tone="secondary" typographySlot="body-small">
              {t["com.myoxus.word-doc.tabs.empty"]()}
            </MyoxusText>
          ) : (
            draftTabs.map((tab, idx) => {
              const alignText =
                alignOptions.find((o) => o.value === (tab.align ?? "left"))
                  ?.label ?? alignOptions[0]!.label;
              const leaderText =
                leaderOptions.find((o) => o.value === (tab.leader ?? "none"))
                  ?.label ?? leaderOptions[0]!.label;
              const isSelected =
                editingPosPt !== null &&
                Math.abs(editingPosPt - tab.pos) < 0.05;
              return (
                <Group
                  key={`${tab.pos}-${idx}`}
                  justify="space-between"
                  align="center"
                  gap="xs"
                  data-testid={`word-doc-tab-row-${Math.round(tab.pos)}`}
                >
                  <Button
                    size="compact"
                    variant={isSelected ? "secondary" : "plain"}
                    disabled={disabled}
                    onClick={() => handleSelectRow(tab)}
                  >
                    {`${formatUnit(tab.pos)} ${unitLabel} · ${alignText} · ${leaderText}`}
                  </Button>
                  <IconButton
                    size="xs"
                    variant="plain"
                    disabled={disabled}
                    aria-label={t["Delete"]()}
                    tooltip={t["Delete"]()}
                    onClick={() => handleRemove(tab.pos)}
                  >
                    <DeleteIcon />
                  </IconButton>
                </Group>
              );
            })
          )}
        </Stack>

        <Group justify="space-between" align="center" gap="xs">
          <Button
            size="sm"
            variant="plain"
            disabled={disabled || draftTabs.length === 0}
            data-testid="word-doc-tabs-clear-all"
            onClick={handleClearAll}
          >
            {t["com.myoxus.word-doc.tabs.clear-all"]()}
          </Button>
          <Group gap="xs">
            <Button
              size="sm"
              variant="secondary"
              onClick={closeAndRestoreFocus}
            >
              {t["Cancel"]()}
            </Button>
            <Button
              size="sm"
              variant="primary"
              disabled={disabled}
              data-testid="word-doc-tabs-save"
              onClick={handleSave}
            >
              {t["Save"]()}
            </Button>
          </Group>
        </Group>
      </Stack>
    </Modal>
  );
}
