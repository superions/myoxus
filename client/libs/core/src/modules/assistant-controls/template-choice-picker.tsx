// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { ServerPagePreview } from "@myoxus/core/components/page-list/server-page-preview";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocumentMetadataCacheService } from "@myoxus/core/modules/document-metadata/services/document-metadata-cache";
import {
  formatTemplateDisplayTitle,
  TemplateDocService,
  type TemplateSourceOrigin,
  TemplateSuggestionSurface,
} from "@myoxus/core/modules/template-doc";
import type { TemplateSuggestionMenuItem } from "@myoxus/core/modules/template-doc/services/template-doc";
import {
  templateInputKind,
  templateInputLabel,
} from "@myoxus/core/modules/template-doc/services/template-inputs";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import {
  CalendarProtocolTemplateSourceKind,
  TemplateLibraryKind,
} from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import {
  Box,
  Card,
  FormSelect,
  Group,
  Input,
  MyoxusText,
  SettingsNotice,
  Skeleton,
  Stack,
  Switch,
} from "@myoxus/ui-facade";
import {
  LocalizedDateInput,
  LocalizedDateTimeInput,
} from "@myoxus/ui-facade/dates";
import { useEffect, useMemo, useRef, useState } from "react";

export interface TemplateChoiceSelection {
  sourceKind: CalendarProtocolTemplateSourceKind;
  revisionId: string | null;
  docExternalId: string | null;
  templateId: string;
  slug?: string | null;
  title: string;
  category: string | null;
  origin: TemplateSourceOrigin;
}

export interface TemplateChoicePickerProps {
  /** Preferred category filter (e.g. `"meeting"`, `"review"`, `"decision"`). */
  defaultCategory?: string | null;
  /** Allow toggling "Show all workspace templates" beyond `defaultCategory`. */
  allowAllToggle?: boolean;
  /**
   * When `false` (e.g. recurring advance protocol schedules), templates
   * requiring manual `input.*` prompts (or unverifiable sources) are blocked.
   */
  allowManualInputs?: boolean;
  value: TemplateChoiceSelection | null;
  onChange: (next: TemplateChoiceSelection | null) => void;
  extraInputValues?: Readonly<Record<string, string>>;
  onExtraInputValuesChange?: (next: Record<string, string>) => void;
  /** Reports required `input.*` token names discovered on the active selection. */
  onRequiredInputsChange?: (info: {
    inputNames: readonly string[];
    blocked: boolean;
    loading: boolean;
  }) => void;
  /** Preferred slug/id substring when auto-selecting an initial default. */
  preferredTemplateHint?: string;
  /** Automatically pick a preferred default when `value` is initially `null`. */
  autoSelectDefault?: boolean;
  showPreview?: boolean;
  disabled?: boolean;
  label?: string;
  testId?: string;
}

function selectionKey(
  item: Pick<
    TemplateChoiceSelection,
    "sourceKind" | "revisionId" | "docExternalId"
  >,
): string {
  return item.sourceKind ===
    CalendarProtocolTemplateSourceKind.REGISTRY_REVISION
    ? `rev:${item.revisionId ?? ""}`
    : `doc:${item.docExternalId ?? ""}`;
}

function toChoiceSelection(
  item: TemplateSuggestionMenuItem,
  fallbackUntitled: string,
): TemplateChoiceSelection | null {
  if (!item.available) return null;
  const title = formatTemplateDisplayTitle(item.title) || fallbackUntitled;
  // Detached workspace copies were customized locally; instantiate the
  // workspace document itself rather than the upstream registry revision.
  const isDetached =
    item.instanceState?.trim().toLowerCase() === "detached" &&
    Boolean(item.templateDocId);
  if (
    !isDetached &&
    item.sourceRevisionId &&
    (item.origin === "builtin" || item.origin === "imported")
  ) {
    return {
      sourceKind: CalendarProtocolTemplateSourceKind.REGISTRY_REVISION,
      revisionId: item.sourceRevisionId,
      docExternalId: item.templateDocId,
      templateId: item.templateId,
      slug: item.slug ?? null,
      title,
      category: item.category,
      origin: item.origin,
    };
  }
  if (item.templateDocId) {
    return {
      sourceKind: CalendarProtocolTemplateSourceKind.WORKSPACE_DOC,
      revisionId: null,
      docExternalId: item.templateDocId,
      templateId: item.templateId,
      slug: item.slug ?? null,
      title,
      category: item.category,
      origin: item.origin,
    };
  }
  return null;
}

function matchesPreferredTemplate(
  item: TemplateChoiceSelection,
  hint: string,
): boolean {
  const normalizedHint = hint.trim().toLowerCase();
  if (!normalizedHint) return false;
  const normalizedSlug = item.slug?.trim().toLowerCase() ?? "";
  if (
    normalizedSlug === normalizedHint ||
    normalizedSlug.includes(normalizedHint)
  ) {
    return true;
  }
  if (item.templateId.toLowerCase().includes(normalizedHint)) return true;
  return item.title.toLowerCase().includes(normalizedHint);
}

/**
 * Reusable cross-assistant workspace document template picker.
 *
 * Loads built-in and custom templates via `TemplateDocService`, filters by
 * optional semantic `defaultCategory` with an optional "Show all templates"
 * switch, renders a sanitized live `DocumentExcerptPreview` (via
 * `ServerPagePreview`), and inspects optional `input.*` tokens fail-closed.
 */
export function TemplateChoicePicker({
  defaultCategory = null,
  allowAllToggle = true,
  allowManualInputs = true,
  value,
  onChange,
  extraInputValues = {},
  onExtraInputValuesChange,
  onRequiredInputsChange,
  preferredTemplateHint = "meeting-agenda",
  autoSelectDefault = true,
  showPreview = true,
  disabled = false,
  label,
  testId = "template-choice-picker",
}: TemplateChoicePickerProps) {
  const t = useI18n();
  const templateDocService = useService(TemplateDocService);
  const docsService = useService(DocsService);
  const metadataCache = useServiceOptional(DocumentMetadataCacheService);
  const metadataState = useLiveData(
    useMemo(
      () => (metadataCache ? metadataCache.watchIndexState() : null),
      [metadataCache],
    ),
  );
  const workspace = useService(WorkspaceService).workspace;
  const [showAll, setShowAll] = useState(!defaultCategory);
  const [loading, setLoading] = useState(true);
  const [loadError, setLoadError] = useState(false);
  const [items, setItems] = useState<TemplateChoiceSelection[]>([]);
  const [inputNames, setInputNames] = useState<string[]>([]);
  const [inspectingInputs, setInspectingInputs] = useState(false);
  const [inspectionFailed, setInspectionFailed] = useState(false);
  const inputCacheRef = useRef<Map<string, string[]>>(new Map());
  const localDocs = useLiveData(
    useMemo(() => templateDocService.templateDocs$(), [templateDocService]),
  );

  // Observe selected doc record hydration so inspection retries cleanly if
  // `docs.list` had not yet loaded the materialized template doc. When a saved
  // `REGISTRY_REVISION` schedule omits `docExternalId`, resolve it from loaded
  // catalog items so input inspection still runs accurately.
  const matchedCatalogItem = useMemo(
    () =>
      value
        ? (items.find((item) => selectionKey(item) === selectionKey(value)) ??
          null)
        : null,
    [items, value],
  );
  const selectedDocId =
    value?.docExternalId ?? matchedCatalogItem?.docExternalId ?? null;
  const selectedDocRecord = useLiveData(
    useMemo(
      () => (selectedDocId ? docsService.list.doc$(selectedDocId) : null),
      [docsService, selectedDocId],
    ),
  );
  const selectedDocHydrated = Boolean(selectedDocRecord);

  useEffect(() => {
    let active = true;
    const untitled = t["Untitled"]();

    if (workspace.flavour === "local") {
      const mapped: TemplateChoiceSelection[] = localDocs
        .map((doc) => ({
          sourceKind: CalendarProtocolTemplateSourceKind.WORKSPACE_DOC,
          revisionId: null,
          docExternalId: doc.id,
          templateId: doc.id,
          title: formatTemplateDisplayTitle(doc.title$.value ?? "") || untitled,
          category: null,
          origin: "custom" as const,
        }))
        .sort((a, b) => a.title.localeCompare(b.title));
      setItems(mapped);
      setLoading(false);
      setLoadError(false);
      return;
    }

    setLoading(true);
    setLoadError(false);
    void templateDocService
      .loadTemplateSuggestions({
        surface: TemplateSuggestionSurface.Library,
        categoryFilter: { exclude: ["onboarding", "building-block"] },
        locale: t.language,
        first: 200,
        library: { kind: TemplateLibraryKind.Document },
      })
      .then((state) => {
        if (!active) return;
        if (state.status === "error") {
          setLoadError(true);
          setItems([]);
          return;
        }
        const seen = new Set<string>();
        const choices: TemplateChoiceSelection[] = [];
        for (const item of state.items) {
          if (
            item.category === "building-block" ||
            item.category === "building-blocks" ||
            item.category === "guide" ||
            item.editorKind === "word_document"
          ) {
            continue;
          }
          const isRegistryBacked =
            item.origin === "builtin" || item.origin === "imported";
          if (!isRegistryBacked && item.templateDocId) {
            const docConfirmed =
              docsService.list.doc$(item.templateDocId).value
                ?.confirmedEditorKind$?.value ?? null;
            const resolved =
              docConfirmed ??
              templateDocService.resolveConfirmedDocEditorKind(
                item.templateDocId,
              );
            if (resolved !== "standard") {
              continue;
            }
          }
          const choice = toChoiceSelection(item, untitled);
          if (!choice) continue;
          const key = selectionKey(choice);
          if (seen.has(key)) continue;
          seen.add(key);
          choices.push(choice);
        }
        setItems(choices);
      })
      .catch(() => {
        if (!active) return;
        setLoadError(true);
        setItems([]);
      })
      .finally(() => {
        if (active) setLoading(false);
      });

    return () => {
      active = false;
    };
  }, [
    docsService,
    localDocs,
    metadataState?.generation,
    metadataState?.phase,
    t,
    templateDocService,
    workspace.flavour,
  ]);

  const filteredItems = useMemo(() => {
    if (showAll || !defaultCategory) return items;
    const normalized = defaultCategory.trim().toLowerCase();
    const matching = items.filter(
      (item) => item.category?.trim().toLowerCase() === normalized,
    );
    return matching.length > 0 ? matching : items;
  }, [defaultCategory, items, showAll]);

  // Auto-select the preferred default template once options arrive if unset.
  useEffect(() => {
    if (!autoSelectDefault || loading || value || filteredItems.length === 0)
      return;
    const preferred =
      filteredItems.find(
        (item) =>
          item.sourceKind ===
            CalendarProtocolTemplateSourceKind.REGISTRY_REVISION &&
          matchesPreferredTemplate(item, preferredTemplateHint),
      ) ??
      filteredItems.find((item) =>
        matchesPreferredTemplate(item, preferredTemplateHint),
      ) ??
      filteredItems.find(
        (item) =>
          item.sourceKind ===
          CalendarProtocolTemplateSourceKind.REGISTRY_REVISION,
      ) ??
      filteredItems[0];
    if (preferred) {
      onChange(preferred);
    }
  }, [
    autoSelectDefault,
    filteredItems,
    loading,
    onChange,
    preferredTemplateHint,
    value,
  ]);

  // Keep current value visible if it lives outside the default category.
  useEffect(() => {
    if (!value || showAll || filteredItems.length === 0) return;
    const activeKey = selectionKey(value);
    if (
      !filteredItems.some((item) => selectionKey(item) === activeKey) &&
      items.some((item) => selectionKey(item) === activeKey)
    ) {
      setShowAll(true);
    }
  }, [filteredItems, items, showAll, value]);

  // Inspect optional manual `input.*` tokens for the selected template doc.
  // Resets previous state immediately on template change and fails closed for
  // automated advance schedules (`allowManualInputs === false`).
  useEffect(() => {
    setInputNames([]);
    setInspectionFailed(false);

    if (!selectedDocId) {
      setInspectingInputs(false);
      return;
    }

    const cached = inputCacheRef.current.get(selectedDocId);
    if (cached) {
      setInputNames(cached);
      setInspectingInputs(false);
      return;
    }

    const controller = new AbortController();
    setInspectingInputs(true);
    void docsService
      .readJournalTemplateInputs(selectedDocId, controller.signal)
      .then((names) => {
        if (controller.signal.aborted) return;
        inputCacheRef.current.set(selectedDocId, names);
        setInputNames(names);
        setInspectionFailed(false);
      })
      .catch(() => {
        if (controller.signal.aborted) return;
        setInputNames([]);
        // Built-in Registry revisions without local doc hydration remain safe
        // when backed by a Registry revision ID; workspace docs must fail closed.
        const isWorkspaceDocOnly =
          value?.sourceKind ===
          CalendarProtocolTemplateSourceKind.WORKSPACE_DOC;
        setInspectionFailed(isWorkspaceDocOnly);
      })
      .finally(() => {
        if (!controller.signal.aborted) setInspectingInputs(false);
      });

    return () => {
      controller.abort();
    };
  }, [docsService, selectedDocHydrated, selectedDocId, value?.sourceKind]);

  const manualInputsBlocked = !allowManualInputs && inputNames.length > 0;
  const inspectFailedBlocked = !allowManualInputs && inspectionFailed;
  const blocked = manualInputsBlocked || inspectFailedBlocked;

  const onRequiredInputsChangeRef = useRef(onRequiredInputsChange);
  onRequiredInputsChangeRef.current = onRequiredInputsChange;

  useEffect(() => {
    onRequiredInputsChangeRef.current?.({
      inputNames,
      blocked,
      loading: inspectingInputs,
    });
  }, [blocked, inputNames, inspectingInputs]);

  const selectData = useMemo(() => {
    const options = filteredItems.map((item) => ({
      value: selectionKey(item),
      label: item.title,
    }));
    if (value) {
      const currentKey = selectionKey(value);
      if (!options.some((opt) => opt.value === currentKey)) {
        options.unshift({
          value: currentKey,
          label:
            value.title.trim() ||
            t["com.myoxus.assistant-controls.template.saved-revision"](),
        });
      }
    }
    return options;
  }, [filteredItems, t, value]);

  const selectedKey = value ? selectionKey(value) : "";

  return (
    <Stack
      gap="sm"
      data-testid={testId}
      data-myoxus-ui-role="template-choice-picker"
    >
      <Group justify="space-between" align="flex-end" gap="sm" wrap="wrap">
        <Box flex={1} miw="14rem">
          {loading ? (
            <Skeleton height="2.25rem" />
          ) : (
            <FormSelect
              label={
                label ?? t["com.myoxus.assistant-controls.template.label"]()
              }
              placeholder={t[
                "com.myoxus.assistant-controls.template.placeholder"
              ]()}
              searchable
              disabled={disabled || selectData.length === 0}
              value={selectedKey || null}
              data={selectData}
              onChange={(nextKey) => {
                if (!nextKey) return;
                if (value && selectionKey(value) === nextKey) return;
                const found =
                  filteredItems.find(
                    (item) => selectionKey(item) === nextKey,
                  ) ??
                  items.find((item) => selectionKey(item) === nextKey) ??
                  null;
                onChange(found);
              }}
              data-testid={`${testId}-select`}
            />
          )}
        </Box>
        {allowAllToggle && defaultCategory ? (
          <Switch
            checked={showAll}
            disabled={disabled || loading}
            onChange={(checked) => setShowAll(checked)}
            testId={`${testId}-show-all`}
          >
            {t["com.myoxus.assistant-controls.template.show-all"]()}
          </Switch>
        ) : null}
      </Group>

      {loadError ? (
        <SettingsNotice tone="error" role="alert">
          {t["com.myoxus.assistant-controls.template.load-error"]()}
        </SettingsNotice>
      ) : !loading && selectData.length === 0 ? (
        <MyoxusText tone="secondary" typographySlot="body-small">
          {t["com.myoxus.assistant-controls.template.empty"]()}
        </MyoxusText>
      ) : null}

      {manualInputsBlocked ? (
        <SettingsNotice
          tone="warning"
          role="alert"
          data-testid={`${testId}-manual-inputs-blocked`}
        >
          {t["com.myoxus.assistant-controls.template.manual-inputs-blocked"]()}
        </SettingsNotice>
      ) : inspectFailedBlocked ? (
        <SettingsNotice
          tone="warning"
          role="alert"
          data-testid={`${testId}-inspect-error`}
        >
          {t["com.myoxus.assistant-controls.template.inspect-error"]()}
        </SettingsNotice>
      ) : null}

      {allowManualInputs && inputNames.length > 0 ? (
        <Stack
          gap="xs"
          data-testid={`${testId}-extra-inputs`}
          data-myoxus-ui-role="template-extra-inputs"
        >
          <MyoxusText typographySlot="dense-label">
            {t["com.myoxus.assistant-controls.template.manual-inputs-title"]()}
          </MyoxusText>
          {inputNames.map((name) => {
            const kind = templateInputKind(name) ?? "text";
            const fieldLabel = templateInputLabel(name);
            const currentValue = extraInputValues[name] ?? "";
            const updateValue = (nextVal: string) => {
              onExtraInputValuesChange?.({
                ...extraInputValues,
                [name]: nextVal,
              });
            };

            if (kind === "date") {
              return (
                <LocalizedDateInput
                  key={name}
                  label={fieldLabel}
                  locale={t.language}
                  value={currentValue || null}
                  disabled={disabled}
                  onChange={(nextVal) => updateValue(nextVal ?? "")}
                />
              );
            }
            if (kind === "datetime") {
              return (
                <LocalizedDateTimeInput
                  key={name}
                  label={fieldLabel}
                  locale={t.language}
                  value={currentValue || null}
                  disabled={disabled}
                  onChange={(nextVal) => updateValue(nextVal ?? "")}
                />
              );
            }
            return (
              <Input
                key={name}
                label={fieldLabel}
                value={currentValue}
                disabled={disabled}
                onChange={updateValue}
              />
            );
          })}
        </Stack>
      ) : null}

      {showPreview && selectedDocId ? (
        <Stack gap="xs" data-testid={`${testId}-preview`}>
          <MyoxusText tone="secondary" typographySlot="label-compact">
            {t["com.myoxus.assistant-controls.template.preview"]()}
          </MyoxusText>
          <Card padding="sm">
            <Box mah="11rem" style={{ overflow: "hidden" }}>
              <ServerPagePreview
                pageId={selectedDocId}
                sanitizeTemplatePlaceholders
              />
            </Box>
          </Card>
        </Stack>
      ) : null}
    </Stack>
  );
}
