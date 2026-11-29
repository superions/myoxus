// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { type I18nString, i18nTime, isI18nString, useI18n } from "@myoxus/i18n";
import { SearchIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import {
  Alert,
  Box,
  Button,
  CommandCombobox,
  createSpotlight,
  Divider,
  Group,
  Kbd,
  MyoxusLoader,
  MyoxusText,
  SearchInput,
  SpotlightAction,
  SpotlightActionsGroup,
  SpotlightActionsList,
  SpotlightEmpty,
  SpotlightFooter,
  SpotlightRoot,
  SpotlightSearch,
  Stack,
  useCommandCombobox,
} from "@myoxus/ui-facade";
import {
  isValidElement,
  type KeyboardEvent,
  type ReactNode,
  useCallback,
  useEffect,
  useMemo,
  useState,
} from "react";

import type {
  QuickSearchGroup,
  QuickSearchGroupSection,
  QuickSearchItem,
  QuickSearchSourceState,
} from "./contracts";
import { QuickSearchService } from "./engine";
import { HighlightText } from "./highlight";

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

function formatShortcutKeys(binding: string): string[] {
  const isMac = Boolean(
    (globalThis as { environment?: { isMacOs?: boolean } }).environment
      ?.isMacOs,
  );
  return binding
    .split("+")
    .map((p) => p.trim())
    .filter(Boolean)
    .map((token) => {
      if (token === "$mod") return isMac ? "⌘" : "Ctrl";
      if (token === "Shift") return isMac ? "⇧" : "Shift";
      if (token === "Alt") return isMac ? "⌥" : "Alt";
      if (
        (token.startsWith("Key") && token.length === 4) ||
        (token.startsWith("Digit") && token.length === 6)
      ) {
        return token.slice(-1);
      }
      return token;
    });
}

function PaletteItemContent({
  item,
  selected,
  wrapLabels,
}: {
  readonly item: QuickSearchItem;
  readonly selected?: boolean;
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

  return (
    <Group
      justify="space-between"
      wrap="nowrap"
      gap="sm"
      w="100%"
      align="center"
    >
      <Group gap="sm" wrap="nowrap" flex={1} miw={0} align="center">
        {renderIcon(item.icon)}
        <Stack gap={0} flex={1} miw={0}>
          {selected ? (
            <Box
              component="span"
              c="inherit"
              fz="sm"
              fw={500}
              style={
                wrapLabels
                  ? undefined
                  : {
                      overflow: "hidden",
                      textOverflow: "ellipsis",
                      whiteSpace: "nowrap",
                    }
              }
            >
              <HighlightText text={title} />
            </Box>
          ) : (
            <MyoxusText
              typographySlot="body"
              truncate={wrapLabels ? undefined : "end"}
            >
              <HighlightText text={title} />
            </MyoxusText>
          )}
          {subTitle ? (
            selected ? (
              <Box
                component="span"
                c="inherit"
                fz="xs"
                style={{
                  opacity: 0.85,
                  ...(wrapLabels
                    ? {}
                    : {
                        overflow: "hidden",
                        textOverflow: "ellipsis",
                        whiteSpace: "nowrap",
                      }),
                }}
              >
                <HighlightText text={subTitle} />
              </Box>
            ) : (
              <MyoxusText
                typographySlot="body-small"
                tone="secondary"
                truncate={wrapLabels ? undefined : "end"}
              >
                <HighlightText text={subTitle} />
              </MyoxusText>
            )
          ) : null}
        </Stack>
      </Group>
      {formattedTime ? (
        <Box style={{ flexShrink: 0, opacity: selected ? 0.85 : 1 }}>
          {selected ? (
            <Box component="span" c="inherit" fz="xs">
              {formattedTime}
            </Box>
          ) : (
            <MyoxusText typographySlot="caption" tone="secondary">
              {formattedTime}
            </MyoxusText>
          )}
        </Box>
      ) : null}
      {keys.length > 0 ? (
        <Group gap={4} wrap="nowrap">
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

function OpenSearchResultsButton({
  query,
  onOpenPage,
}: {
  readonly query: string;
  readonly onOpenPage?: (q: string) => void;
}) {
  const t = useI18n();
  const trimmed = query.trim();
  if (!onOpenPage || !trimmed) return null;
  return (
    <Group justify="flex-end">
      <Button variant="secondary" onClick={() => onOpenPage(trimmed)}>
        {t["com.myoxus.search.results.open"]()}
      </Button>
    </Group>
  );
}

function buildGroupSections(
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
  return Array.from(buckets.values()).sort(
    (a, b) => (b.group?.score ?? 0) - (a.group?.score ?? 0),
  );
}

function usePaletteSelection({
  groups,
  query,
  loading,
  onSubmit,
}: {
  readonly groups: readonly QuickSearchGroupSection[];
  readonly query: string;
  readonly loading?: boolean;
  readonly onSubmit?: (item: QuickSearchItem) => void;
}) {
  const enabledItems = useMemo(
    () =>
      groups.flatMap((section) =>
        section.items.filter((item) => !item.disabled),
      ),
    [groups],
  );
  const waitingForSearch =
    (Boolean(loading) || groups.some((s) => Boolean(s.state?.loading))) &&
    enabledItems.every(
      (item) => item.source === "creation" || item.group?.id === "creation",
    );

  const defaultActiveId = waitingForSearch
    ? null
    : (enabledItems[0]?.id ?? null);
  const [selectedId, setSelectedId] = useState<string | null>(defaultActiveId);

  useEffect(() => {
    setSelectedId(defaultActiveId);
  }, [query, defaultActiveId]);

  const activeId =
    selectedId !== null && enabledItems.some((item) => item.id === selectedId)
      ? selectedId
      : defaultActiveId;

  const resetSelection = useCallback(
    () => setSelectedId(defaultActiveId),
    [defaultActiveId],
  );

  const handleKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      const target = event.target as HTMLElement | null;
      const inExternalButton =
        target?.tagName === "BUTTON" && !target.closest('[role="listbox"]');
      if (
        (event.key === "ArrowDown" || event.key === "ArrowUp") &&
        enabledItems.length > 0
      ) {
        event.preventDefault();
        const idx = activeId
          ? enabledItems.findIndex((i) => i.id === activeId)
          : -1;
        const delta = event.key === "ArrowDown" ? 1 : -1;
        const next =
          idx === -1
            ? delta > 0
              ? 0
              : enabledItems.length - 1
            : (idx + delta + enabledItems.length) % enabledItems.length;
        setSelectedId(enabledItems[next].id);
      } else if (
        (event.key === "Home" || event.key === "End") &&
        enabledItems.length > 0
      ) {
        event.preventDefault();
        setSelectedId(
          enabledItems[event.key === "Home" ? 0 : enabledItems.length - 1].id,
        );
      } else if (event.key === "Enter" && !inExternalButton) {
        const active = enabledItems.find((item) => item.id === activeId);
        if (!active) return;
        event.preventDefault();
        onSubmit?.(active);
      }
    },
    [activeId, enabledItems, onSubmit],
  );

  const handleHover = useCallback((item: QuickSearchItem) => {
    if (!item.disabled) setSelectedId(item.id);
  }, []);

  return { activeId, handleKeyDown, handleHover, resetSelection };
}

function PaletteSections({
  sections,
  activeId,
  loading,
  wrapLabels,
  mode,
  onHover,
  onSelect,
}: {
  readonly sections: readonly QuickSearchGroupSection[];
  readonly activeId: string | null;
  readonly loading?: boolean;
  readonly wrapLabels?: boolean;
  readonly mode: "inline" | "spotlight";
  readonly onHover: (item: QuickSearchItem) => void;
  readonly onSelect?: (item: QuickSearchItem) => void;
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
            <SourceStateFeedback
              state={section.state}
              hasItems={section.items.length > 0}
            />
            {section.items.map((item) => {
              const isSelected = !item.disabled && activeId === item.id;
              return mode === "spotlight" ? (
                <SpotlightAction
                  key={item.id}
                  role="option"
                  aria-selected={isSelected}
                  aria-disabled={item.disabled || undefined}
                  data-selected={isSelected || undefined}
                  disabled={item.disabled}
                  onMouseEnter={() => onHover(item)}
                  onClick={() => !item.disabled && onSelect?.(item)}
                >
                  <PaletteItemContent
                    item={item}
                    selected={isSelected}
                    wrapLabels={wrapLabels}
                  />
                </SpotlightAction>
              ) : (
                <CommandCombobox.Option
                  key={item.id}
                  value={item.id}
                  active={isSelected}
                  disabled={item.disabled}
                  aria-selected={isSelected}
                  onMouseEnter={() => onHover(item)}
                  onClick={() => !item.disabled && onSelect?.(item)}
                >
                  <PaletteItemContent item={item} wrapLabels={wrapLabels} />
                </CommandCombobox.Option>
              );
            })}
          </>
        );

        if (mode === "spotlight") {
          return groupLabel ? (
            <SpotlightActionsGroup key={key} label={groupLabel}>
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
                py={4}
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
  readonly onSubmit?: (item: QuickSearchItem) => void;
  readonly onOpenPage?: (query: string) => void;
  readonly children?: ReactNode;
}

/** Inline CommandCombobox palette for modal pickers such as template variables. */
export function CMDK({
  query = "",
  onQueryChange,
  placeholder,
  label,
  groups = [],
  loading = false,
  error,
  wrapLabels = false,
  onSubmit,
  onOpenPage,
  children,
}: CMDKProps) {
  const t = useI18n();
  const combobox = useCommandCombobox();
  const { activeId, handleKeyDown, handleHover, resetSelection } =
    usePaletteSelection({
      groups,
      query,
      loading,
      onSubmit,
    });
  const placeholderText = resolveI18nText(t, placeholder);
  const labelText = resolveI18nText(t, label);
  const errorText = resolveI18nText(t, error);

  return (
    <Box data-testid="cmdk-quick-search" onKeyDown={handleKeyDown}>
      <CommandCombobox store={combobox}>
        <Stack gap="xs">
          {labelText ? (
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {labelText}
            </MyoxusText>
          ) : null}
          <SearchInput
            autoFocus
            value={query}
            placeholder={placeholderText}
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
          <Box mah="50vh" style={{ overflowY: "auto" }}>
            <Box role="listbox" aria-label={labelText || placeholderText}>
              <Stack gap="xs">
                <PaletteSections
                  mode="inline"
                  sections={groups}
                  activeId={activeId}
                  loading={loading}
                  wrapLabels={wrapLabels}
                  onHover={handleHover}
                  onSelect={onSubmit}
                />
              </Stack>
            </Box>
          </Box>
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
      if (event.key === "Escape") onOpenChange(false);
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
      scrollable
      maxHeight={520}
      onSpotlightClose={() => onOpenChange(false)}
      aria-label={quickSearchLabel}
      overlayProps={
        {
          "data-myoxus-ui-role": "command-palette-overlay",
          onClick: () => onOpenChange(false),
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
  const quickSearch = useService(QuickSearchService).quickSearch;
  const open = useLiveData(quickSearch.show$);
  const query = useLiveData(quickSearch.query$);
  const options = useLiveData(quickSearch.options$);
  const items = useLiveData(quickSearch.items$);
  const loading = useLiveData(quickSearch.isLoading$);
  const sourceStates = useLiveData(quickSearch.sourceStates$);

  const sections = useMemo(
    () => buildGroupSections(items, sourceStates),
    [items, sourceStates],
  );
  const { activeId, handleKeyDown, handleHover, resetSelection } =
    usePaletteSelection({
      groups: sections,
      query,
      loading,
      onSubmit: (item) => quickSearch.submit(item),
    });
  const placeholderText = resolveI18nText(
    t,
    options.placeholder ?? { i18nKey: "com.myoxus.cmdk.placeholder" },
  );
  const labelText = resolveI18nText(t, options.label);

  return (
    <QuickSearchModal
      open={open}
      onOpenChange={(nextOpen) => !nextOpen && quickSearch.hide()}
    >
      <Box
        data-testid="cmdk-quick-search"
        onKeyDown={handleKeyDown}
        style={{
          display: "flex",
          flexDirection: "column",
          maxHeight: "70vh",
          overflow: "hidden",
        }}
      >
        <SpotlightSearch
          value={query}
          placeholder={placeholderText}
          leftSection={<SearchIcon />}
          rightSection={loading ? <MyoxusLoader size="xs" /> : undefined}
          onChange={(event) => {
            resetSelection();
            quickSearch.setQuery(event.currentTarget.value);
          }}
        />
        {labelText ? (
          <Box px="md" pt="xs">
            <MyoxusText typographySlot="label-compact" tone="secondary">
              {labelText}
            </MyoxusText>
          </Box>
        ) : null}
        <SpotlightActionsList
          role="listbox"
          aria-label={labelText || placeholderText}
          style={{ flex: 1, minHeight: 0 }}
        >
          <PaletteSections
            mode="spotlight"
            sections={sections}
            activeId={activeId}
            loading={loading}
            onHover={handleHover}
            onSelect={(item) => quickSearch.submit(item)}
          />
        </SpotlightActionsList>
        {options.onOpenPage && query.trim() ? (
          <SpotlightFooter>
            <OpenSearchResultsButton
              query={query}
              onOpenPage={options.onOpenPage}
            />
          </SpotlightFooter>
        ) : null}
      </Box>
    </QuickSearchModal>
  );
}
