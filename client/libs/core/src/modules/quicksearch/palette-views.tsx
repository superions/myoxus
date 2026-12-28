// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { UserFriendlyError } from "@myoxus/error";
import { type I18nString, i18nTime, isI18nString, useI18n } from "@myoxus/i18n";
import { SearchIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import { cssVar } from "@myoxus/theme";
import {
  Alert,
  Box,
  Button,
  CommandCombobox,
  createSpotlight,
  Divider,
  Group,
  Input,
  Kbd,
  MyoxusLoader,
  MyoxusText,
  Scrollable,
  SearchInput,
  SpotlightAction,
  SpotlightActionsGroup,
  SpotlightActionsList,
  SpotlightEmpty,
  SpotlightFooter,
  SpotlightRoot,
  Stack,
  ThemeIcon,
  useCommandCombobox,
} from "@myoxus/ui-facade";
import {
  isValidElement,
  type KeyboardEvent,
  type MouseEvent,
  type MutableRefObject,
  type ReactNode,
  useCallback,
  useEffect,
  useId,
  useMemo,
  useReducer,
  useRef,
  useState,
} from "react";
import { useLocation } from "react-router";

import { formatBindingTokens } from "../../commands/keybindings";
import type {
  QuickSearchGroup,
  QuickSearchGroupSection,
  QuickSearchItem,
  QuickSearchOpenTarget,
  QuickSearchSourceState,
} from "./contracts";
import { QuickSearchService } from "./engine";
import { HighlightText } from "./highlight";
import { parseQuickSearchPrefix } from "./sources";

const EMPTY_GROUPS: readonly QuickSearchGroupSection[] = [];

const DANGER_COMMAND_IDS = new Set([
  "editor:page-move-to-trash",
  "editor:edgeless-move-to-trash",
  "command:editor:page-move-to-trash",
  "command:editor:edgeless-move-to-trash",
]);

function isDangerItem(item: QuickSearchItem): boolean {
  return DANGER_COMMAND_IDS.has(item.id);
}

const resolveI18nText = (t: ReturnType<typeof useI18n>, value?: I18nString) =>
  value ? t.t(value) : "";

function renderIcon(icon: QuickSearchItem["icon"]): ReactNode {
  if (!icon) return null;
  if (typeof icon === "function") {
    const Icon = icon;
    return <Icon />;
  }
  return isValidElement(icon) ? icon : icon;
}

function resolveOpenTarget(event: {
  metaKey?: boolean;
  ctrlKey?: boolean;
  shiftKey?: boolean;
}): QuickSearchOpenTarget {
  if (event.metaKey || event.ctrlKey) return "split";
  if (event.shiftKey) return "peek";
  return "active";
}

function formatShortcutKeys(binding: string): string[] {
  return formatBindingTokens(binding);
}

function PaletteItemContent({
  item,
  query,
  wrapLabels,
}: {
  readonly item: QuickSearchItem;
  readonly query?: string;
  readonly wrapLabels?: boolean;
}) {
  const t = useI18n();
  const title = isI18nString(item.label)
    ? t.t(item.label)
    : t.t(item.label.title);
  const subTitle =
    !isI18nString(item.label) && item.label.subTitle
      ? t.t(item.label.subTitle)
      : undefined;
  const formattedTime =
    item.timestamp !== undefined && !Number.isNaN(item.timestamp)
      ? i18nTime(item.timestamp, { absolute: { accuracy: "minute" } })
      : undefined;
  const keys = item.keyBinding ? formatShortcutKeys(item.keyBinding) : [];
  const danger = isDangerItem(item);
  const iconNode = renderIcon(item.icon);
  const parsedQuery = query ? parseQuickSearchPrefix(query) : null;
  const highlightQuery =
    item.source === "creation" ? undefined : parsedQuery?.term || undefined;

  return (
    <Group
      justify="space-between"
      wrap="nowrap"
      gap="sm"
      w="100%"
      align="center"
    >
      <Group gap="sm" wrap="nowrap" flex={1} miw={0} align="center">
        {iconNode ? (
          <ThemeIcon
            variant="transparent"
            size="md"
            color={danger ? "myoxusError" : undefined}
            aria-hidden="true"
          >
            {iconNode}
          </ThemeIcon>
        ) : null}
        <Stack
          gap={0}
          flex={1}
          miw={0}
          data-testid="cmdk-label"
          data-value={item.id}
        >
          <MyoxusText
            typographySlot="body"
            tone={danger ? "danger" : "primary"}
            truncate={wrapLabels ? undefined : "end"}
          >
            <HighlightText text={title} highlight={highlightQuery} />
          </MyoxusText>
          {subTitle ? (
            <MyoxusText
              typographySlot="body-small"
              tone="secondary"
              truncate={wrapLabels ? undefined : "end"}
            >
              <HighlightText text={subTitle} highlight={highlightQuery} />
            </MyoxusText>
          ) : null}
        </Stack>
      </Group>
      {formattedTime ? (
        <Box flex="0 0 auto">
          <MyoxusText typographySlot="caption" tone="secondary">
            {formattedTime}
          </MyoxusText>
        </Box>
      ) : null}
      {keys.length > 0 ? (
        <Group gap="0.25rem" wrap="nowrap">
          {keys.map((key, idx) => (
            <Kbd key={`${key}-${idx}`} size="xs">
              {key}
            </Kbd>
          ))}
        </Group>
      ) : null}
    </Group>
  );
}

function SourceStateFeedback({
  state,
  hasItems,
}: {
  readonly state?: QuickSearchSourceState;
  readonly hasItems: boolean;
}) {
  const t = useI18n();
  if (!state) return null;
  return (
    <>
      {state.loading && !hasItems ? (
        <Group gap="xs" px="sm" py="xs">
          <MyoxusLoader size="xs" />
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.loading"]()}
          </MyoxusText>
        </Group>
      ) : null}
      {state.error ? (
        <Group justify="space-between" gap="xs" px="sm" py="xs">
          <MyoxusText typographySlot="body-small" tone="secondary">
            {t["com.myoxus.common.operation-failed"]()}
          </MyoxusText>
          {state.retry ? (
            <Button size="default" variant="plain" onClick={state.retry}>
              {t["com.myoxus.error.retry"]()}
            </Button>
          ) : null}
        </Group>
      ) : null}
    </>
  );
}

function QuickSearchShortcutHints() {
  const t = useI18n();
  const isMac = Boolean(
    (globalThis as { environment?: { isMacOs?: boolean } }).environment
      ?.isMacOs,
  );
  const modKey = isMac ? "⌘" : "Ctrl";
  const shiftKey = isMac ? "⇧" : "Shift";

  return (
    <Group wrap="wrap" align="center" data-testid="quick-search-shortcut-hints">
      <Group wrap="nowrap" align="center">
        <Kbd size="xs">{modKey}</Kbd>
        <Kbd size="xs">↵</Kbd>
        <MyoxusText typographySlot="caption" tone="secondary">
          {t["com.myoxus.cmdk.hint.split"]()}
        </MyoxusText>
      </Group>
      <Group wrap="nowrap" align="center">
        <Kbd size="xs">{shiftKey}</Kbd>
        <Kbd size="xs">↵</Kbd>
        <MyoxusText typographySlot="caption" tone="secondary">
          {t["com.myoxus.cmdk.hint.peek"]()}
        </MyoxusText>
      </Group>
      <Group wrap="nowrap" align="center">
        <Kbd size="xs">&gt;</Kbd>
        <MyoxusText typographySlot="caption" tone="secondary">
          {t["com.myoxus.command-center.commands"]()}
        </MyoxusText>
      </Group>
      <Group wrap="nowrap" align="center">
        <Kbd size="xs">#</Kbd>
        <MyoxusText typographySlot="caption" tone="secondary">
          {t["Tags"]()}
        </MyoxusText>
      </Group>
    </Group>
  );
}

function OpenSearchResultsButton({
  query,
  onOpenPage,
}: {
  readonly query: string;
  readonly onOpenPage?: (q: string) => void;
}) {
  const t = useI18n();
  const parsed = parseQuickSearchPrefix(query);
  if (!onOpenPage || parsed.mode !== "all" || !parsed.term) return null;
  return (
    <Button variant="secondary" onClick={() => onOpenPage(parsed.term)}>
      {t["com.myoxus.search.results.open"]()}
    </Button>
  );
}

export function buildGroupSections(
  items: readonly QuickSearchItem[],
  sourceStates: readonly QuickSearchSourceState[],
): QuickSearchGroupSection[] {
  const buckets = new Map<
    string,
    {
      group?: QuickSearchGroup;
      items: QuickSearchItem[];
      state?: QuickSearchSourceState;
    }
  >();
  for (const item of items) {
    const key = item.group?.id ?? "__ungrouped__";
    const bucket = buckets.get(key) ?? { group: item.group, items: [] };
    bucket.items.push(item);
    buckets.set(key, bucket);
  }
  for (const state of sourceStates) {
    const key = state.group?.id ?? "__ungrouped__";
    const bucket = buckets.get(key) ?? { group: state.group, items: [] };
    bucket.state = state;
    buckets.set(key, bucket);
  }
  const sections = Array.from(buckets.values());
  for (const section of sections) {
    section.items.sort((a, b) => (b.score ?? 0) - (a.score ?? 0));
  }
  return sections.sort((a, b) => {
    const groupDelta = (b.group?.score ?? 0) - (a.group?.score ?? 0);
    if (groupDelta !== 0) return groupDelta;
    return (b.items[0]?.score ?? 0) - (a.items[0]?.score ?? 0);
  });
}

function getEnabledItems(
  sections: readonly QuickSearchGroupSection[],
): QuickSearchItem[] {
  return sections.flatMap((section) =>
    section.items.filter((item) => !item.disabled),
  );
}

/**
 * Creating from query text requires an explicit pointer or keyboard selection
 * so Enter never silently creates a document on zero hits or while async search
 * sources are still settling.
 */
function firstSearchResult(
  sections: readonly QuickSearchGroupSection[],
): QuickSearchItem | undefined {
  return getEnabledItems(sections).find(
    (item) => item.source !== "creation" && item.group?.id !== "creation",
  );
}

type SelectionState = {
  readonly groups: readonly QuickSearchGroupSection[];
  readonly selectedId: string | null;
};

type SelectionAction =
  | { readonly type: "select"; readonly payload: string | null }
  | { readonly type: "reset-select" }
  | {
      readonly type: "update-groups";
      readonly payload: readonly QuickSearchGroupSection[];
    };

function selectionReducer(
  state: SelectionState,
  action: SelectionAction,
): SelectionState {
  if (action.type === "select") {
    return state.selectedId === action.payload
      ? state
      : { ...state, selectedId: action.payload };
  }
  if (action.type === "reset-select") {
    const nextId = firstSearchResult(state.groups)?.id ?? null;
    return state.selectedId === nextId
      ? state
      : {
          ...state,
          selectedId: nextId,
        };
  }
  if (action.payload === state.groups) {
    return state;
  }
  const prevFirstId = firstSearchResult(state.groups)?.id ?? null;
  const nextFirstId = firstSearchResult(action.payload)?.id ?? null;
  if (state.selectedId === prevFirstId) {
    return { groups: action.payload, selectedId: nextFirstId };
  }
  const stillExists =
    state.selectedId !== null &&
    getEnabledItems(action.payload).some(
      (item) => item.id === state.selectedId,
    );
  if (stillExists) {
    return { groups: action.payload, selectedId: state.selectedId };
  }
  return { groups: action.payload, selectedId: nextFirstId };
}

function usePaletteSelection({
  groups,
  onSubmit,
}: {
  readonly groups: readonly QuickSearchGroupSection[];
  readonly onSubmit?: (
    item: QuickSearchItem,
    openTarget?: QuickSearchOpenTarget,
  ) => void;
}) {
  const [state, dispatch] = useReducer(selectionReducer, groups, (initial) => ({
    groups: initial,
    selectedId: firstSearchResult(initial)?.id ?? null,
  }));
  const selectedItemRef = useRef<HTMLElement | null>(null);
  const listRef = useRef<HTMLDivElement | null>(null);

  useEffect(() => {
    dispatch({ type: "update-groups", payload: groups });
  }, [groups]);

  const currentEnabled = useMemo(() => getEnabledItems(groups), [groups]);
  const activeId =
    state.selectedId !== null &&
    currentEnabled.some((item) => item.id === state.selectedId)
      ? state.selectedId
      : (firstSearchResult(groups)?.id ?? null);

  useEffect(() => {
    selectedItemRef.current?.scrollIntoView({ block: "nearest" });
  }, [activeId]);

  const resetSelection = useCallback(() => {
    dispatch({ type: "reset-select" });
    requestAnimationFrame(() => {
      if (!listRef.current) return;
      const viewport =
        listRef.current.querySelector<HTMLElement>(
          ".mantine-ScrollArea-viewport",
        ) ?? listRef.current;
      viewport.scrollTop = 0;
    });
  }, []);

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      const target = event.target as HTMLElement | null;
      if (target?.closest("button:not([role='option'])")) {
        return;
      }
      if (
        (event.key === "ArrowDown" || event.key === "ArrowUp") &&
        currentEnabled.length > 0
      ) {
        event.preventDefault();
        const idx = activeId
          ? currentEnabled.findIndex((i) => i.id === activeId)
          : -1;
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const next =
          idx === -1
            ? delta > 0
              ? 0
              : currentEnabled.length - 1
            : (idx + delta + currentEnabled.length) % currentEnabled.length;
        dispatch({ type: "select", payload: currentEnabled[next].id });
      } else if (
        (event.key === "Home" || event.key === "End") &&
        currentEnabled.length > 0
      ) {
        event.preventDefault();
        dispatch({
          type: "select",
          payload:
            currentEnabled[event.key === "Home" ? 0 : currentEnabled.length - 1]
              .id,
        });
      } else if (event.key === "Enter") {
        // Never submit an item that is absent from the current search results.
        const active =
          currentEnabled.find((item) => item.id === activeId) ??
          firstSearchResult(groups);
        if (!active) return;
        event.preventDefault();
        const target = resolveOpenTarget(event);
        if (target === "active") {
          onSubmit?.(active);
        } else {
          onSubmit?.(active, target);
        }
      }
    },
    [activeId, currentEnabled, groups, onSubmit],
  );

  const handleHover = useCallback((item: QuickSearchItem) => {
    if (!item.disabled) dispatch({ type: "select", payload: item.id });
  }, []);

  return {
    activeId,
    handleKeyDown,
    handleHover,
    resetSelection,
    selectedItemRef,
    listRef,
  };
}

function PaletteSections({
  sections,
  activeId,
  query,
  loading,
  wrapLabels,
  mode,
  selectedItemRef,
  onHover,
  onSelect,
}: {
  readonly sections: readonly QuickSearchGroupSection[];
  readonly activeId: string | null;
  readonly query?: string;
  readonly loading?: boolean;
  readonly wrapLabels?: boolean;
  readonly mode: "inline" | "spotlight";
  readonly selectedItemRef: MutableRefObject<HTMLElement | null>;
  readonly onHover: (item: QuickSearchItem) => void;
  readonly onSelect?: (
    item: QuickSearchItem,
    openTarget?: QuickSearchOpenTarget,
  ) => void;
}) {
  const t = useI18n();
  const visible = sections.filter(
    (s) =>
      s.items.length > 0 ||
      Boolean(s.state?.loading) ||
      Boolean(s.state?.error),
  );

  if (visible.length === 0) {
    if (loading) return null;
    const emptyText = t["com.myoxus.cmdk.no-results"]();
    return mode === "spotlight" ? (
      <SpotlightEmpty>{emptyText}</SpotlightEmpty>
    ) : (
      <Box py="md" px="sm">
        <MyoxusText typographySlot="body-small" tone="secondary" ta="center">
          {emptyText}
        </MyoxusText>
      </Box>
    );
  }

  return (
    <>
      {visible.map((section, idx) => {
        const groupLabel = resolveI18nText(t, section.group?.label);
        const key = section.group?.id ?? `section-${idx}`;
        const rows = (
          <>
            {mode !== "spotlight" ? (
              <SourceStateFeedback
                state={section.state}
                hasItems={section.items.length > 0}
              />
            ) : null}
            {section.items.map((item) => {
              const isSelected = !item.disabled && activeId === item.id;
              const danger = isDangerItem(item);
              const setSelectedRef = (node: HTMLElement | null) => {
                if (isSelected) selectedItemRef.current = node;
              };
              return mode === "spotlight" ? (
                <SpotlightAction
                  key={item.id}
                  id={item.id}
                  ref={setSelectedRef}
                  role="option"
                  tabIndex={-1}
                  data-action={undefined}
                  aria-selected={isSelected}
                  aria-disabled={item.disabled || undefined}
                  data-selected={isSelected ? "true" : undefined}
                  disabled={item.disabled}
                  bg={
                    isSelected
                      ? danger
                        ? cssVar("backgroundErrorColor")
                        : "var(--mantine-primary-color-light)"
                      : undefined
                  }
                  c={
                    isSelected
                      ? danger
                        ? cssVar("errorColor")
                        : cssVar("textPrimaryColor")
                      : undefined
                  }
                  onMouseEnter={() => onHover(item)}
                  onClick={(event: MouseEvent<HTMLElement>) => {
                    if (item.disabled) return;
                    const target = resolveOpenTarget(event);
                    if (target === "active") onSelect?.(item);
                    else onSelect?.(item, target);
                  }}
                >
                  <PaletteItemContent
                    item={item}
                    query={query}
                    wrapLabels={wrapLabels}
                  />
                </SpotlightAction>
              ) : (
                <CommandCombobox.Option
                  key={item.id}
                  id={item.id}
                  ref={setSelectedRef}
                  value={item.id}
                  tabIndex={-1}
                  active={isSelected}
                  disabled={item.disabled}
                  aria-selected={isSelected}
                  data-selected={isSelected ? "true" : undefined}
                  bg={
                    isSelected
                      ? danger
                        ? cssVar("backgroundErrorColor")
                        : "var(--mantine-primary-color-light)"
                      : undefined
                  }
                  c={
                    isSelected
                      ? danger
                        ? cssVar("errorColor")
                        : cssVar("textPrimaryColor")
                      : undefined
                  }
                  onMouseEnter={() => onHover(item)}
                  onClick={(event: MouseEvent<HTMLElement>) => {
                    if (item.disabled) return;
                    const target = resolveOpenTarget(event);
                    if (target === "active") onSelect?.(item);
                    else onSelect?.(item, target);
                  }}
                >
                  <PaletteItemContent
                    item={item}
                    query={query}
                    wrapLabels={wrapLabels}
                  />
                </CommandCombobox.Option>
              );
            })}
          </>
        );

        if (mode === "spotlight") {
          return groupLabel ? (
            <SpotlightActionsGroup
              key={key}
              label={groupLabel}
              role="group"
              aria-label={groupLabel}
            >
              {rows}
            </SpotlightActionsGroup>
          ) : (
            <Box key={key}>{rows}</Box>
          );
        }
        return (
          <Box key={key} role="group" aria-label={groupLabel || undefined}>
            {groupLabel ? (
              <MyoxusText
                typographySlot="label-compact"
                tone="secondary"
                px="xs"
                py="0.25rem"
              >
                {groupLabel}
              </MyoxusText>
            ) : null}
            {rows}
          </Box>
        );
      })}
    </>
  );
}

export interface CMDKProps {
  readonly query?: string;
  readonly onQueryChange?: (query: string) => void;
  readonly placeholder?: I18nString;
  readonly label?: I18nString;
  readonly groups?: readonly QuickSearchGroupSection[];
  readonly loading?: boolean;
  readonly error?: I18nString;
  readonly wrapLabels?: boolean;
  readonly onSubmit?: (
    item: QuickSearchItem,
    openTarget?: QuickSearchOpenTarget,
  ) => void;
  readonly onOpenPage?: (query: string) => void;
  readonly children?: ReactNode;
}

/** Inline CommandCombobox palette for modal pickers such as template variables. */
export function CMDK({
  query = "",
  onQueryChange,
  placeholder,
  label,
  groups = EMPTY_GROUPS,
  loading = false,
  error,
  wrapLabels = false,
  onSubmit,
  onOpenPage,
  children,
}: CMDKProps) {
  const t = useI18n();
  const listId = useId();
  const combobox = useCommandCombobox();
  const {
    activeId,
    handleKeyDown,
    handleHover,
    resetSelection,
    selectedItemRef,
    listRef,
  } = usePaletteSelection({
    groups,
    onSubmit,
  });
  const placeholderText = resolveI18nText(t, placeholder);
  const labelText = resolveI18nText(t, label);
  const errorText = resolveI18nText(t, error);

  return (
    <Box
      data-testid="cmdk-quick-search"
      role="combobox"
      aria-controls={listId}
      aria-expanded="true"
      aria-haspopup="listbox"
      onKeyDown={handleKeyDown}
    >
      <CommandCombobox store={combobox}>
        <Stack gap="xs">
          {labelText ? (
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {labelText}
            </MyoxusText>
          ) : null}
          <SearchInput
            type="text"
            data-autofocus
            autoFocus
            value={query}
            placeholder={placeholderText}
            aria-autocomplete="list"
            aria-controls={listId}
            aria-activedescendant={activeId ?? undefined}
            rightSection={loading ? <MyoxusLoader size="xs" /> : undefined}
            onChange={(nextValue) => {
              resetSelection();
              onQueryChange?.(nextValue);
            }}
          />
          {errorText ? (
            <Alert color="myoxusError" role="alert" variant="light">
              <MyoxusText typographySlot="body-small">{errorText}</MyoxusText>
            </Alert>
          ) : null}
          <Scrollable.Viewport ref={listRef} autosize maxHeight="50vh">
            <Box
              id={listId}
              role="listbox"
              aria-label={labelText || placeholderText}
            >
              <Stack gap="xs">
                <PaletteSections
                  mode="inline"
                  sections={groups}
                  activeId={activeId}
                  query={query}
                  loading={loading}
                  wrapLabels={wrapLabels}
                  selectedItemRef={selectedItemRef}
                  onHover={handleHover}
                  onSelect={onSubmit}
                />
              </Stack>
            </Box>
          </Scrollable.Viewport>
          {children}
          {onOpenPage && query.trim() ? (
            <>
              <Divider />
              <OpenSearchResultsButton query={query} onOpenPage={onOpenPage} />
            </>
          ) : null}
        </Stack>
      </CommandCombobox>
    </Box>
  );
}

export interface QuickSearchModalProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly children?: ReactNode;
}

/** Spotlight-backed modal shell with localized dialog label and overlay/Escape dismissal. */
export function QuickSearchModal({
  open,
  onOpenChange,
  children,
}: QuickSearchModalProps) {
  const t = useI18n();
  const openRef = useRef(open);
  openRef.current = open;
  const [[store, actions]] = useState(() => {
    const tuple = createSpotlight();
    if (open) tuple[1].open();
    return tuple;
  });

  useEffect(() => {
    if (open) actions.open();
    else actions.close();
  }, [actions, open]);

  useEffect(() => {
    if (!open) return;
    const onDocumentKeyDown = (event: globalThis.KeyboardEvent) => {
      if (event.key === "Escape" && openRef.current) onOpenChange(false);
    };
    document.addEventListener("keydown", onDocumentKeyDown);
    return () => document.removeEventListener("keydown", onDocumentKeyDown);
  }, [open, onOpenChange]);

  const quickSearchLabel =
    typeof t["com.myoxus.keyboardShortcuts.quickSearch"] === "function"
      ? t["com.myoxus.keyboardShortcuts.quickSearch"]()
      : t.t({ i18nKey: "com.myoxus.keyboardShortcuts.quickSearch" });

  return (
    <SpotlightRoot
      store={store}
      shortcut={null}
      clearQueryOnClose={false}
      closeOnActionTrigger={false}
      scrollable
      maxHeight="min(36rem, calc(100dvh - 8rem))"
      trapFocus
      returnFocus
      keepMounted={false}
      onSpotlightClose={() => {
        if (openRef.current) onOpenChange(false);
      }}
      aria-label={quickSearchLabel}
      overlayProps={
        {
          "data-myoxus-ui-role": "command-palette-overlay",
          onClick: () => {
            if (openRef.current) onOpenChange(false);
          },
        } as Record<string, unknown>
      }
    >
      {children}
    </SpotlightRoot>
  );
}

/** Global Cmd/Ctrl+K command palette composed natively from Mantine 9 Spotlight primitives. */
export function QuickSearchContainer() {
  const t = useI18n();
  const location = useLocation();
  const listId = useId();
  const quickSearch = useService(QuickSearchService).quickSearch;
  const open = useLiveData(quickSearch.show$);
  const query = useLiveData(quickSearch.query$);
  const options = useLiveData(quickSearch.options$);
  const items = useLiveData(quickSearch.items$);
  const loading = useLiveData(quickSearch.isLoading$);
  const sourceStates = useLiveData(quickSearch.sourceStates$);
  const error = useLiveData(quickSearch.error$);

  const routeKey = `${location.pathname}${location.search}`;
  const prevRouteRef = useRef(routeKey);
  useEffect(() => {
    // Quick Search is global chrome; dismiss it on route transitions so an opened
    // result cannot unmount underneath a lingering overlay.
    if (prevRouteRef.current !== routeKey) {
      prevRouteRef.current = routeKey;
      quickSearch.hide();
    }
  }, [routeKey, quickSearch]);

  const sections = useMemo(
    () => buildGroupSections(items, sourceStates),
    [items, sourceStates],
  );
  const optionSections = useMemo(
    () => sections.filter((section) => section.items.length > 0),
    [sections],
  );
  const statusSections = useMemo(
    () =>
      sections.filter(
        (section) =>
          (Boolean(section.state?.loading) && section.items.length === 0) ||
          Boolean(section.state?.error),
      ),
    [sections],
  );
  const hasOptions = optionSections.length > 0;
  const {
    activeId,
    handleKeyDown,
    handleHover,
    resetSelection,
    selectedItemRef,
    listRef,
  } = usePaletteSelection({
    groups: sections,
    onSubmit: (item, openTarget) => quickSearch.submit(item, openTarget),
  });
  const placeholderText = resolveI18nText(
    t,
    options.placeholder ?? { i18nKey: "com.myoxus.cmdk.placeholder" },
  );
  const labelText = resolveI18nText(t, options.label);
  const errorMessage = error ? UserFriendlyError.fromAny(error).message : null;

  return (
    <QuickSearchModal
      open={open}
      onOpenChange={(nextOpen) => !nextOpen && quickSearch.hide()}
    >
      <Stack
        data-testid="cmdk-quick-search"
        role="combobox"
        aria-controls={hasOptions ? listId : undefined}
        aria-expanded={hasOptions}
        aria-haspopup="listbox"
        flex={1}
        gap={0}
        mah="min(36rem, calc(100dvh - 8rem))"
        mih={0}
        style={{ overflow: "hidden" }}
        onKeyDown={handleKeyDown}
      >
        <Box px="sm" py="xs">
          <Input
            data-autofocus
            variant="unstyled"
            noBorder
            block
            size="large"
            value={query}
            placeholder={placeholderText}
            aria-label={placeholderText}
            aria-autocomplete="list"
            aria-controls={hasOptions ? listId : undefined}
            aria-activedescendant={activeId ?? undefined}
            preFix={<SearchIcon aria-hidden="true" />}
            endFix={loading ? <MyoxusLoader size="xs" /> : undefined}
            onChange={(nextValue) => {
              resetSelection();
              quickSearch.setQuery(nextValue);
            }}
          />
        </Box>
        <Divider space="none" />
        {labelText ? (
          <Box px="md" pt="xs">
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {labelText}
            </MyoxusText>
          </Box>
        ) : null}
        {errorMessage ? (
          <Box px="md" pt="xs">
            <Alert color="myoxusError" role="alert" variant="light">
              <MyoxusText typographySlot="body-small">
                {errorMessage}
              </MyoxusText>
            </Alert>
          </Box>
        ) : null}
        {/* Place role="listbox" inside SpotlightActionsList's scroll viewport so
            Firefox's keyboard-focusable ScrollArea viewport and loading/empty
            status rows never sit inside an ARIA listbox (WCAG aria-required-children). */}
        <SpotlightActionsList ref={listRef} flex={1} mih={0}>
          {hasOptions ? (
            <Box
              id={listId}
              role="listbox"
              aria-label={labelText || placeholderText}
            >
              <PaletteSections
                mode="spotlight"
                sections={optionSections}
                activeId={activeId}
                query={query}
                loading={loading}
                selectedItemRef={selectedItemRef}
                onHover={handleHover}
                onSelect={(item, openTarget) =>
                  quickSearch.submit(item, openTarget)
                }
              />
            </Box>
          ) : !loading && statusSections.length === 0 ? (
            <SpotlightEmpty>{t["com.myoxus.cmdk.no-results"]()}</SpotlightEmpty>
          ) : null}
          {statusSections.map((section, idx) => {
            const groupLabel = resolveI18nText(t, section.group?.label);
            const feedback = (
              <SourceStateFeedback
                key={section.group?.id ?? `status-${idx}`}
                state={section.state}
                hasItems={section.items.length > 0}
              />
            );
            return groupLabel ? (
              <SpotlightActionsGroup
                key={section.group?.id ?? `status-${idx}`}
                label={groupLabel}
              >
                {feedback}
              </SpotlightActionsGroup>
            ) : (
              feedback
            );
          })}
        </SpotlightActionsList>
        <SpotlightFooter>
          <Group justify="space-between" align="center" wrap="wrap" w="100%">
            <QuickSearchShortcutHints />
            {options.onOpenPage ? (
              <OpenSearchResultsButton
                query={query}
                onOpenPage={options.onOpenPage}
              />
            ) : null}
          </Group>
        </SpotlightFooter>
      </Stack>
    </QuickSearchModal>
  );
}
