// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EditorService } from "@myoxus/core/modules/editor";
import {
  DEFAULT_FIND_OPTIONS,
  type FindMatch,
  type FindMode,
  FindReplaceService,
  MAX_FIND_MATCHES,
} from "@myoxus/core/modules/find-replace";
import type { FindReplaceController } from "@myoxus/core/modules/find-replace/shortcuts";
import { ViewService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  ArrowDownSmallIcon,
  ArrowUpSmallIcon,
  CloseIcon,
  ReplaceIcon,
  SelectionIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Alert,
  Box,
  Button,
  Collapse,
  Divider,
  Flex,
  Group,
  IconButton,
  MyoxusText,
  MyoxusTextInput,
  notify,
  Stack,
  Tooltip,
} from "@myoxus/ui-facade";
import {
  type CompositionEvent,
  type KeyboardEvent,
  useCallback,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { FindReplaceMatchList } from "./match-list";

const EMPTY_FIND_MATCHES: readonly FindMatch[] = [];
const DEFAULT_FOCUS_REQUEST = { target: "find" as const, seq: 0 };

export interface FindReplacePanelProps {
  readonly readonly: boolean;
  readonly isJournal: boolean;
  readonly controller?: FindReplaceController;
}

function restoreEditorFocus(editor: EditorService["editor"]) {
  const origin = editor.nativeOrigin$.value;
  const editable = origin?.querySelector<HTMLElement>(
    "[data-page-body], [contenteditable='true']",
  );
  if (editable) {
    editable.focus({ preventScroll: true });
    return;
  }
  const host = editor.editorContainer$.value?.host;
  if (host && typeof host.focus === "function") {
    host.focus({ preventScroll: true });
  }
}

export function FindReplacePanel({
  readonly,
  isJournal,
  controller,
}: FindReplacePanelProps) {
  const t = useI18n();
  const serviceFindReplace = useServiceOptional(FindReplaceService);
  const findReplace: FindReplaceController | undefined =
    controller ?? serviceFindReplace;
  const editor = useServiceOptional(EditorService)?.editor;
  const view = useServiceOptional(ViewService)?.view;

  const query = useLiveData(findReplace?.query$) ?? "";
  const replacement = useLiveData(findReplace?.replacement$) ?? "";
  const options = useLiveData(findReplace?.options$) ?? DEFAULT_FIND_OPTIONS;
  const hasSelection = useLiveData(findReplace?.hasSelection$) ?? false;
  const matches = useLiveData(findReplace?.matches$) ?? EMPTY_FIND_MATCHES;
  const capped = useLiveData(findReplace?.capped$) ?? false;
  const activeIndex = useLiveData(findReplace?.activeIndex$) ?? -1;
  const otherModeMatchCount =
    useLiveData(findReplace?.otherModeMatchCount$) ?? 0;
  const regexError = useLiveData(findReplace?.regexError$) ?? null;
  const replaceExpanded = useLiveData(findReplace?.replaceExpanded$) ?? false;
  const readonlyNotice = useLiveData(findReplace?.readonlyNotice$) ?? false;
  const focusRequest =
    useLiveData(findReplace?.focusRequest$) ?? DEFAULT_FOCUS_REQUEST;
  const mode = useLiveData(findReplace?.mode$ ?? editor?.mode$);

  const findInputRef = useRef<HTMLInputElement>(null);
  const replaceInputRef = useRef<HTMLInputElement>(null);
  const composingRef = useRef(false);
  const initialIsJournalRef = useRef(isJournal);
  const lastFocusSeqRef = useRef<number | null>(null);
  // Hold an explicit local draft ONLY while an IME composition is active so
  // external query updates (Ctrl+F prefill, search handoff, Clear) reflect
  // synchronously on the first render before the focus/select effect runs.
  const [compositionDraft, setCompositionDraft] = useState<string | null>(null);
  const displayedQuery = compositionDraft ?? query;

  // Activate on mount and deactivate on unmount (collapse/hide) so highlights
  // and Yjs transaction listeners have zero overhead when closed.
  useEffect(() => {
    if (!findReplace) return;
    findReplace.activate({ isJournal: initialIsJournalRef.current });
    return () => {
      findReplace.deactivate();
    };
  }, [findReplace]);

  useEffect(() => {
    findReplace?.syncContext({ isJournal });
  }, [findReplace, isJournal]);

  // Collapse Replace automatically if the document transitions to read-only.
  useEffect(() => {
    if (readonly && replaceExpanded && findReplace) {
      findReplace.setReplaceExpanded(false);
    }
  }, [findReplace, readonly, replaceExpanded]);

  // Honor initial open and explicit focus requests (shortcuts / command palette)
  // without stealing focus on incidental prop updates (e.g. Replace toggle or readonly change).
  useEffect(() => {
    if (
      lastFocusSeqRef.current !== null &&
      lastFocusSeqRef.current === focusRequest.seq
    ) {
      return;
    }
    lastFocusSeqRef.current = focusRequest.seq;
    const targetInput =
      focusRequest.target === "replace" && !readonly && replaceExpanded
        ? replaceInputRef.current
        : findInputRef.current;
    if (!targetInput) return;
    targetInput.focus({ preventScroll: true });
    if (targetInput.value.length > 0) {
      targetInput.select();
    }
  }, [focusRequest.seq, focusRequest.target, readonly, replaceExpanded]);

  const numberFormatter = useMemo(
    () => new Intl.NumberFormat(t.language),
    [t.language],
  );

  const matchCountLabel = useMemo(() => {
    if (!query || regexError) return "";
    if (matches.length === 0) return numberFormatter.format(0);
    const current = numberFormatter.format(Math.max(activeIndex, 0) + 1);
    const total = numberFormatter.format(matches.length);
    return capped ? `${current} / ${total}+` : `${current} / ${total}`;
  }, [activeIndex, capped, matches.length, numberFormatter, query, regexError]);

  const handleFindChange = useCallback(
    (nextValue: string) => {
      if (composingRef.current) {
        setCompositionDraft(nextValue);
        return;
      }
      setCompositionDraft(null);
      findReplace?.setQuery(nextValue, { jump: true });
    },
    [findReplace],
  );

  const handleCompositionStart = useCallback(() => {
    composingRef.current = true;
    setCompositionDraft(findInputRef.current?.value ?? query);
  }, [query]);

  const handleCompositionEnd = useCallback(
    (event: CompositionEvent<HTMLInputElement>) => {
      composingRef.current = false;
      const value = event.currentTarget.value;
      setCompositionDraft(null);
      findReplace?.setQuery(value, { jump: true });
    },
    [findReplace],
  );

  const handleClear = useCallback(() => {
    composingRef.current = false;
    setCompositionDraft(null);
    findReplace?.setQuery("");
    findInputRef.current?.focus();
  }, [findReplace]);

  const handleEscape = useCallback(() => {
    if (
      view?.hasTransientToolOverride?.("find-replace") ||
      view?.isTransientTool?.("find-replace")
    ) {
      view.dismissTransientTool("find-replace");
    } else {
      findInputRef.current?.blur();
      replaceInputRef.current?.blur();
    }
    if (findReplace?.restoreFocus) {
      findReplace.restoreFocus();
    } else if (editor) {
      restoreEditorFocus(editor);
    }
  }, [editor, findReplace, view]);

  const handleReplaceActive = useCallback(() => {
    if (readonly || !findReplace) return;
    const summary = findReplace.replaceActive();
    if (summary.skippedProtectedCount > 0 && summary.replacedCount === 0) {
      notify({
        title: t["com.myoxus.find-replace.toast.replaced-skipped"]({
          replaced: numberFormatter.format(summary.replacedCount),
          skipped: numberFormatter.format(summary.skippedProtectedCount),
        }),
      });
    }
  }, [findReplace, numberFormatter, readonly, t]);

  const handleReplaceAll = useCallback(() => {
    if (readonly || !findReplace) return;
    const summary = findReplace.replaceAll();
    if (summary.replacedCount === 0 && summary.skippedProtectedCount === 0) {
      return;
    }
    if (summary.skippedProtectedCount > 0) {
      notify({
        title: t["com.myoxus.find-replace.toast.replaced-skipped"]({
          replaced: numberFormatter.format(summary.replacedCount),
          skipped: numberFormatter.format(summary.skippedProtectedCount),
        }),
      });
      return;
    }
    notify.success({
      title:
        summary.replacedCount === 1
          ? t["com.myoxus.find-replace.toast.replaced_one"]({
              count: numberFormatter.format(summary.replacedCount),
            })
          : t["com.myoxus.find-replace.toast.replaced_other"]({
              count: numberFormatter.format(summary.replacedCount),
            }),
    });
  }, [findReplace, numberFormatter, readonly, t]);

  const handleFindKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.nativeEvent.isComposing || composingRef.current) return;
      if (event.key === "Enter") {
        event.preventDefault();
        if (event.shiftKey) {
          findReplace?.previous();
        } else {
          findReplace?.next();
        }
      }
    },
    [findReplace],
  );

  const handleReplaceKeyDown = useCallback(
    (event: KeyboardEvent<HTMLInputElement>) => {
      if (event.nativeEvent.isComposing) return;
      if (event.key === "Enter") {
        event.preventDefault();
        if (event.shiftKey) {
          findReplace?.previous();
        } else {
          handleReplaceActive();
        }
      }
    },
    [findReplace, handleReplaceActive],
  );

  const handlePanelKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (event.nativeEvent.isComposing || composingRef.current) return;
      if (event.key === "Escape") {
        event.preventDefault();
        event.stopPropagation();
        handleEscape();
      }
    },
    [handleEscape],
  );

  const handleSelectMatch = useCallback(
    (index: number) => {
      findReplace?.selectIndex(index, { jump: true });
    },
    [findReplace],
  );

  const otherMode: FindMode | null =
    mode === "page" ? "edgeless" : mode === "edgeless" ? "page" : null;
  const otherModeLabel =
    otherMode === "page"
      ? t["Page"]()
      : otherMode === "edgeless"
        ? t["Edgeless"]()
        : "";
  const switchToMode =
    findReplace?.setMode ??
    (editor ? (next: FindMode) => editor.setMode(next) : undefined);

  if (!findReplace) {
    return null;
  }
  const selectionDisabled = !hasSelection && !options.inSelection;
  const activeMatch = activeIndex >= 0 ? (matches[activeIndex] ?? null) : null;
  const canReplaceActive =
    !readonly && Boolean(activeMatch && !activeMatch.protected);
  const canReplaceAll =
    !readonly && !capped && matches.some((match) => !match.protected);
  const showMatchList = matches.length > 0 && !regexError;
  const showNoMatches = Boolean(query) && !regexError && matches.length === 0;

  return (
    <Flex
      direction="column"
      flex={1}
      mih={0}
      miw={0}
      data-myoxus-ui-role="find-replace-panel"
      data-testid="find-replace-panel"
      onKeyDown={handlePanelKeyDown}
    >
      <Stack flex="0 0 auto" pt="xs">
        <MyoxusTextInput
          ref={findInputRef}
          block
          value={displayedQuery}
          onChange={handleFindChange}
          onCompositionStart={handleCompositionStart}
          onCompositionEnd={handleCompositionEnd}
          onKeyDown={handleFindKeyDown}
          placeholder={t["com.myoxus.find-replace.find-placeholder"]()}
          aria-label={t["com.myoxus.find-replace.find-placeholder"]()}
          status={regexError ? "error" : "default"}
          data-testid="find-replace-find-input"
          endFix={
            displayedQuery ? (
              <IconButton
                size="small"
                variant="plain"
                aria-label={t["com.myoxus.find-replace.clear-find"]()}
                tooltip={t["com.myoxus.find-replace.clear-find"]()}
                onClick={handleClear}
                data-testid="find-replace-clear"
              >
                <CloseIcon />
              </IconButton>
            ) : undefined
          }
        />

        <Group justify="space-between" wrap="nowrap">
          <MyoxusText
            typographySlot="body-small"
            tone="secondary"
            aria-live="polite"
            data-testid="find-replace-count"
          >
            {matchCountLabel}
          </MyoxusText>
          <Group wrap="nowrap">
            <IconButton
              size="small"
              variant="plain"
              disabled={matches.length === 0}
              aria-label={t["com.myoxus.find-replace.previous-match"]()}
              tooltip={t["com.myoxus.find-replace.previous-match"]()}
              onClick={() => findReplace.previous()}
              data-testid="find-replace-prev"
            >
              <ArrowUpSmallIcon />
            </IconButton>
            <IconButton
              size="small"
              variant="plain"
              disabled={matches.length === 0}
              aria-label={t["com.myoxus.find-replace.next-match"]()}
              tooltip={t["com.myoxus.find-replace.next-match"]()}
              onClick={() => findReplace.next()}
              data-testid="find-replace-next"
            >
              <ArrowDownSmallIcon />
            </IconButton>
            {!readonly ? (
              <IconButton
                size="small"
                variant={replaceExpanded ? "soft" : "plain"}
                aria-pressed={replaceExpanded}
                aria-label={t["com.myoxus.find-replace.toggle-replace"]()}
                tooltip={t["com.myoxus.find-replace.toggle-replace"]()}
                onClick={() => {
                  const nextExpanded = !replaceExpanded;
                  findReplace.setReplaceExpanded(nextExpanded);
                  if (nextExpanded) {
                    requestAnimationFrame(() => {
                      replaceInputRef.current?.focus({ preventScroll: true });
                    });
                  }
                }}
                data-testid="find-replace-toggle-replace"
              >
                <ReplaceIcon />
              </IconButton>
            ) : null}
          </Group>
        </Group>

        <Group wrap="nowrap">
          <IconButton
            size="small"
            variant={options.matchCase ? "soft" : "plain"}
            aria-pressed={options.matchCase}
            aria-label={`${t["com.myoxus.find-replace.option.match-case"]()} · Aa`}
            tooltip={t["com.myoxus.find-replace.option.match-case"]()}
            onClick={() => findReplace.toggleOption("matchCase")}
            data-testid="find-replace-opt-case"
          >
            Aa
          </IconButton>
          <IconButton
            size="small"
            variant={options.wholeWord ? "soft" : "plain"}
            aria-pressed={options.wholeWord}
            aria-label={`${t["com.myoxus.find-replace.option.whole-word"]()} · ab`}
            tooltip={t["com.myoxus.find-replace.option.whole-word"]()}
            onClick={() => findReplace.toggleOption("wholeWord")}
            data-testid="find-replace-opt-word"
          >
            ab
          </IconButton>
          <IconButton
            size="small"
            variant={options.useRegex ? "soft" : "plain"}
            aria-pressed={options.useRegex}
            aria-label={t["com.myoxus.find-replace.option.regex"]()}
            tooltip={t["com.myoxus.find-replace.option.regex"]()}
            onClick={() => findReplace.toggleOption("useRegex")}
            data-testid="find-replace-opt-regex"
          >
            .*
          </IconButton>
          <Tooltip
            content={
              selectionDisabled
                ? t["com.myoxus.find-replace.option.in-selection-empty"]()
                : t["com.myoxus.find-replace.option.in-selection"]()
            }
          >
            <span>
              <IconButton
                size="small"
                variant={options.inSelection ? "soft" : "plain"}
                aria-pressed={options.inSelection}
                aria-label={t["com.myoxus.find-replace.option.in-selection"]()}
                disabled={selectionDisabled}
                onMouseDown={(event) => event.preventDefault()}
                onClick={() => findReplace.toggleOption("inSelection")}
                data-testid="find-replace-opt-selection"
              >
                <SelectionIcon />
              </IconButton>
            </span>
          </Tooltip>
        </Group>

        {regexError ? (
          <Alert
            color="myoxusError"
            role="alert"
            variant="light"
            data-testid="find-replace-regex-error"
          >
            {t["com.myoxus.find-replace.invalid-regex"]()}
          </Alert>
        ) : null}

        {capped ? (
          <Alert
            color="myoxusWarning"
            role="status"
            variant="light"
            data-testid="find-replace-capped-warning"
          >
            {t["com.myoxus.find-replace.capped-warning"]({
              limit: numberFormatter.format(MAX_FIND_MATCHES),
            })}
          </Alert>
        ) : null}

        {readonly && readonlyNotice ? (
          <Alert
            color="myoxus"
            role="status"
            variant="light"
            data-testid="find-replace-readonly-notice"
          >
            {t["com.myoxus.find-replace.readonly-notice"]()}
          </Alert>
        ) : null}

        {otherMode !== null && otherModeMatchCount > 0 && !regexError ? (
          <Group
            justify="space-between"
            wrap="nowrap"
            data-testid="find-replace-other-mode-hint"
          >
            <MyoxusText typographySlot="body-small" tone="secondary">
              {otherModeMatchCount === 1
                ? t["com.myoxus.find-replace.other-mode-hint_one"]({
                    count: numberFormatter.format(otherModeMatchCount),
                    mode: otherModeLabel,
                  })
                : t["com.myoxus.find-replace.other-mode-hint_other"]({
                    count: numberFormatter.format(otherModeMatchCount),
                    mode: otherModeLabel,
                  })}
            </MyoxusText>
            {switchToMode ? (
              <Button
                variant="plain"
                onClick={() => switchToMode(otherMode)}
                data-testid="find-replace-switch-mode"
              >
                {t["com.myoxus.find-replace.switch-mode"]({
                  mode: otherModeLabel,
                })}
              </Button>
            ) : null}
          </Group>
        ) : null}

        {!readonly ? (
          <Collapse expanded={replaceExpanded}>
            <Stack pt="xs" data-testid="find-replace-replace-section">
              <MyoxusTextInput
                ref={replaceInputRef}
                block
                value={replacement}
                onChange={(nextValue) => findReplace.setReplacement(nextValue)}
                onKeyDown={handleReplaceKeyDown}
                placeholder={t["com.myoxus.find-replace.replace-placeholder"]()}
                aria-label={t["com.myoxus.find-replace.replace-placeholder"]()}
                data-testid="find-replace-replace-input"
              />
              <Group justify="space-between" wrap="nowrap">
                <Tooltip
                  content={
                    options.useRegex
                      ? t[
                          "com.myoxus.find-replace.option.preserve-case-disabled-regex"
                        ]()
                      : t["com.myoxus.find-replace.option.preserve-case"]()
                  }
                >
                  <span>
                    <IconButton
                      size="small"
                      variant={
                        options.preserveCase && !options.useRegex
                          ? "soft"
                          : "plain"
                      }
                      aria-pressed={options.preserveCase && !options.useRegex}
                      aria-label={`${t[
                        "com.myoxus.find-replace.option.preserve-case"
                      ]()} · AB`}
                      disabled={options.useRegex}
                      onClick={() => findReplace.toggleOption("preserveCase")}
                      data-testid="find-replace-opt-preserve-case"
                    >
                      AB
                    </IconButton>
                  </span>
                </Tooltip>
                <Group wrap="nowrap">
                  <Button
                    variant="secondary"
                    disabled={!canReplaceActive}
                    onClick={handleReplaceActive}
                    data-testid="find-replace-replace-btn"
                  >
                    {t["com.myoxus.find-replace.replace"]()}
                  </Button>
                  <Button
                    variant="primary"
                    disabled={!canReplaceAll}
                    onClick={handleReplaceAll}
                    data-testid="find-replace-replace-all-btn"
                  >
                    {t["com.myoxus.find-replace.replace-all"]()}
                  </Button>
                </Group>
              </Group>
            </Stack>
          </Collapse>
        ) : null}
      </Stack>

      {showNoMatches ? (
        <>
          <Divider space="sm" />
          <Box py="sm" data-testid="find-replace-no-matches">
            <MyoxusText
              typographySlot="body-small"
              tone="secondary"
              ta="center"
            >
              {t["com.myoxus.find-replace.matches.no-matches"]()}
            </MyoxusText>
          </Box>
        </>
      ) : null}

      {showMatchList ? (
        <>
          <Divider space="sm" />
          <FindReplaceMatchList
            query={query}
            matches={matches}
            activeIndex={activeIndex}
            capped={capped}
            numberFormatter={numberFormatter}
            onSelectMatch={handleSelectMatch}
          />
        </>
      ) : null}
    </Flex>
  );
}
