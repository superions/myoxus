// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocumentCustomPropertyValueType } from "@myoxus/graphql";
import { useI18n } from "@myoxus/i18n";
import { DeleteIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  Box,
  Button,
  Checkbox,
  Collapse,
  DisclosureCardIndicator,
  DisclosureCardTrigger,
  Divider,
  Group,
  IconButton,
  MyoxusText,
  MyoxusTextInput,
  NumberInput,
  RemovableBadge,
  Stack,
  notify,
} from "@myoxus/ui-facade";
import { useCallback, useEffect, useId, useMemo, useState } from "react";

import { WorkspaceService } from "../workspace/services/workspace";
import {
  type DocumentCustomPropertyItem,
  DocumentCustomPropertiesService,
  normalizeAliasList,
} from "./service";

const EMPTY_ALIASES: readonly string[] = [];
const EMPTY_PROPERTIES: readonly DocumentCustomPropertyItem[] = [];

export interface DocumentPropertiesPanelProps {
  readonly docId: string;
  readonly readonly?: boolean;
  readonly shared?: boolean;
}

/**
 * Compact stacked row for a single imported document property inside the
 * narrow Document Information sidecard. Preserves zero horizontal overflow
 * while letting users inspect, fix, or remove imported Obsidian/OKF entries.
 */
function ImportedPropertyRow({
  property,
  index,
  readonly,
  saving,
  typeLabel,
  onUpdate,
  onDelete,
}: {
  property: DocumentCustomPropertyItem;
  index: number;
  readonly: boolean;
  saving: boolean;
  typeLabel: string;
  onUpdate: (index: number, next: DocumentCustomPropertyItem) => void;
  onDelete: (index: number) => void;
}) {
  const t = useI18n();
  const [textDraft, setTextDraft] = useState(property.textValue ?? "");
  const [dateDraft, setDateDraft] = useState(property.dateValue ?? "");
  const [numberDraft, setNumberDraft] = useState<string | number>(
    property.numberValue ?? "",
  );
  const [listInput, setListInput] = useState("");

  useEffect(() => {
    setTextDraft(property.textValue ?? "");
  }, [property.textValue]);

  useEffect(() => {
    setDateDraft(property.dateValue ?? "");
  }, [property.dateValue]);

  useEffect(() => {
    setNumberDraft(property.numberValue ?? "");
  }, [property.numberValue]);

  const commitText = () => {
    if (textDraft !== (property.textValue ?? "")) {
      onUpdate(index, { ...property, textValue: textDraft });
    }
  };

  const commitDate = (nextDate: string) => {
    setDateDraft(nextDate);
    if (nextDate !== (property.dateValue ?? "")) {
      onUpdate(index, { ...property, dateValue: nextDate });
    }
  };

  const commitNumber = () => {
    const numeric =
      typeof numberDraft === "number"
        ? numberDraft
        : numberDraft.trim() === ""
          ? 0
          : Number(numberDraft);
    if (!Number.isFinite(numeric)) {
      setNumberDraft(property.numberValue ?? 0);
      return;
    }
    if (numeric !== (property.numberValue ?? 0)) {
      onUpdate(index, { ...property, numberValue: numeric });
    }
  };

  const addListItem = () => {
    const trimmed = listInput.trim();
    if (!trimmed) return;
    const current = property.listValues ?? [];
    if (!current.includes(trimmed)) {
      onUpdate(index, { ...property, listValues: [...current, trimmed] });
    }
    setListInput("");
  };

  const removeListItem = (itemIndex: number) => {
    const current = property.listValues ?? [];
    onUpdate(index, {
      ...property,
      listValues: current.filter((_, idx) => idx !== itemIndex),
    });
  };

  const renderValueControl = () => {
    switch (property.valueType) {
      case DocumentCustomPropertyValueType.Text:
        return readonly ? (
          <MyoxusText typographySlot="body-small">
            {property.textValue || "—"}
          </MyoxusText>
        ) : (
          <MyoxusTextInput
            aria-label={t["com.myoxus.document-properties.value-label"]({
              key: property.key,
            })}
            block
            disabled={saving}
            placeholder={t[
              "com.myoxus.document-properties.value-placeholder"
            ]()}
            value={textDraft}
            onChange={setTextDraft}
            onBlur={commitText}
            onEnter={commitText}
            data-testid={`document-property-value-${property.key}`}
          />
        );

      case DocumentCustomPropertyValueType.Number:
        return readonly ? (
          <MyoxusText typographySlot="body-small">
            {property.numberValue ?? 0}
          </MyoxusText>
        ) : (
          <NumberInput
            aria-label={t["com.myoxus.document-properties.value-label"]({
              key: property.key,
            })}
            disabled={saving}
            value={numberDraft}
            onChange={setNumberDraft}
            onBlur={commitNumber}
            data-testid={`document-property-value-${property.key}`}
          />
        );

      case DocumentCustomPropertyValueType.Checkbox:
        return (
          <Checkbox
            aria-label={property.key}
            checked={Boolean(property.boolValue)}
            disabled={readonly || saving}
            onChange={(_, checked) =>
              onUpdate(index, { ...property, boolValue: checked })
            }
            data-testid={`document-property-value-${property.key}`}
          />
        );

      case DocumentCustomPropertyValueType.Date:
        return readonly ? (
          <MyoxusText typographySlot="body-small">
            {property.dateValue || "—"}
          </MyoxusText>
        ) : (
          <MyoxusTextInput
            aria-label={t["com.myoxus.document-properties.value-label"]({
              key: property.key,
            })}
            block
            disabled={saving}
            type="date"
            value={dateDraft}
            onChange={commitDate}
            data-testid={`document-property-value-${property.key}`}
          />
        );

      case DocumentCustomPropertyValueType.List: {
        const items = property.listValues ?? [];
        return (
          <Stack miw={0}>
            {items.length > 0 ? (
              <BadgeList>
                {items.map((item, itemIdx) => (
                  <BadgeListItem key={`${item}-${itemIdx}`}>
                    <RemovableBadge
                      tone="neutral"
                      removeLabel={
                        readonly ? undefined : t["com.myoxus.common.remove"]()
                      }
                      onRemove={
                        readonly || saving
                          ? undefined
                          : () => removeListItem(itemIdx)
                      }
                    >
                      {item}
                    </RemovableBadge>
                  </BadgeListItem>
                ))}
              </BadgeList>
            ) : readonly ? (
              <MyoxusText tone="secondary" typographySlot="body-small">
                —
              </MyoxusText>
            ) : null}
            {!readonly ? (
              <Group wrap="nowrap">
                <Box miw={0} flex={1}>
                  <MyoxusTextInput
                    aria-label={t[
                      "com.myoxus.document-properties.list-item-placeholder"
                    ]()}
                    block
                    disabled={saving}
                    placeholder={t[
                      "com.myoxus.document-properties.list-item-placeholder"
                    ]()}
                    value={listInput}
                    onChange={setListInput}
                    onEnter={addListItem}
                    data-testid={`document-property-list-input-${property.key}`}
                  />
                </Box>
                <Button
                  type="button"
                  variant="secondary"
                  disabled={saving || !listInput.trim()}
                  onClick={addListItem}
                >
                  {t["com.myoxus.common.add"]()}
                </Button>
              </Group>
            ) : null}
          </Stack>
        );
      }
    }
  };

  return (
    <Stack miw={0} data-testid={`document-property-row-${property.key}`}>
      <Group justify="space-between" align="center" wrap="nowrap">
        <Group miw={0} flex={1} wrap="nowrap">
          <MyoxusText tone="secondary" typographySlot="body-strong" truncate>
            {property.key}
          </MyoxusText>
          <Badge tone="neutral">{typeLabel}</Badge>
        </Group>
        {!readonly ? (
          <IconButton
            size="sm"
            icon={<DeleteIcon />}
            disabled={saving}
            aria-label={t["com.myoxus.document-properties.delete-property"]({
              key: property.key,
            })}
            tooltip={t["com.myoxus.document-properties.delete-property"]({
              key: property.key,
            })}
            onClick={() => onDelete(index)}
            data-testid={`document-property-delete-${property.key}`}
          />
        ) : null}
      </Group>
      <Box miw={0}>{renderValueControl()}</Box>
    </Stack>
  );
}

/**
 * Document Information sidecard section owning server-authoritative document
 * aliases and — only when a document carries imported frontmatter properties
 * (`docs.meta.obsidian.properties`) — a collapsible section to inspect, adjust,
 * or remove those imported entries without introducing a parallel metadata
 * authoring system.
 */
export function DocumentPropertiesPanel({
  docId,
  readonly = false,
  shared = false,
}: DocumentPropertiesPanelProps) {
  const t = useI18n();
  const importedContentId = useId();
  const workspace = useServiceOptional(WorkspaceService)?.workspace;
  const service = useServiceOptional(DocumentCustomPropertiesService);

  const isEligible =
    Boolean(service) && !shared && workspace?.flavour !== "local";

  const lifecycleState$ = useMemo(
    () => (service ? service.watchLifecycleState$(docId) : null),
    [docId, service],
  );
  const lifecycleState = useLiveData(lifecycleState$);

  const record$ = useMemo(
    () => (service ? service.watchDoc$(docId) : null),
    [docId, service],
  );
  const record = useLiveData(record$);

  const [importedExpanded, setImportedExpanded] = useState(false);
  const [saving, setSaving] = useState(false);
  const [aliasInput, setAliasInput] = useState("");

  useEffect(() => {
    setImportedExpanded(false);
    setAliasInput("");
  }, [docId]);

  useEffect(() => {
    if (!isEligible || !service) return;
    if (lifecycleState && lifecycleState !== "available") return;
    void service.loadDoc(docId).catch(() => {
      // Non-blocking: aliases stay hidden if user lacks read permission.
    });
  }, [docId, isEligible, lifecycleState, service]);

  const aliases = record?.aliases ?? EMPTY_ALIASES;
  const properties = record?.properties ?? EMPTY_PROPERTIES;

  const typeLabels = useMemo<Record<DocumentCustomPropertyValueType, string>>(
    () => ({
      [DocumentCustomPropertyValueType.Text]:
        t["com.myoxus.document-properties.type.text"](),
      [DocumentCustomPropertyValueType.Number]:
        t["com.myoxus.document-properties.type.number"](),
      [DocumentCustomPropertyValueType.Checkbox]:
        t["com.myoxus.document-properties.type.checkbox"](),
      [DocumentCustomPropertyValueType.Date]:
        t["com.myoxus.document-properties.type.date"](),
      [DocumentCustomPropertyValueType.List]:
        t["com.myoxus.document-properties.type.list"](),
    }),
    [t],
  );

  const persist = useCallback(
    async (
      nextAliases: readonly string[],
      nextProperties: readonly DocumentCustomPropertyItem[],
    ) => {
      if (!service || readonly) return;
      setSaving(true);
      try {
        await service.saveDoc(docId, nextAliases, nextProperties);
      } catch {
        notify.error({
          title: t["com.myoxus.common.operation-failed"](),
        });
      } finally {
        setSaving(false);
      }
    },
    [docId, readonly, service, t],
  );

  const handleAddAlias = useCallback(() => {
    const trimmed = aliasInput.trim();
    if (!trimmed) return;
    const next = normalizeAliasList([...aliases, trimmed]);
    setAliasInput("");
    if (next.length !== aliases.length) {
      void persist(next, properties);
    }
  }, [aliasInput, aliases, persist, properties]);

  const handleRemoveAlias = useCallback(
    (aliasToRemove: string) => {
      const next = aliases.filter((a) => a !== aliasToRemove);
      void persist(next, properties);
    },
    [aliases, persist, properties],
  );

  const handleUpdateProperty = useCallback(
    (index: number, updated: DocumentCustomPropertyItem) => {
      const next = properties.map((item, idx) =>
        idx === index ? updated : item,
      );
      void persist(aliases, next);
    },
    [aliases, persist, properties],
  );

  const handleDeleteProperty = useCallback(
    (index: number) => {
      const next = properties.filter((_, idx) => idx !== index);
      void persist(aliases, next);
    },
    [aliases, persist, properties],
  );

  if (!isEligible) return null;

  const isEmpty = aliases.length === 0 && properties.length === 0;
  if (isEmpty && readonly) return null;

  return (
    <Stack miw={0} data-testid="document-properties-panel">
      <Divider />
      <Stack miw={0} data-testid="document-properties-aliases-section">
        <Group justify="space-between" align="center" wrap="nowrap">
          <MyoxusText tone="secondary" typographySlot="body-strong">
            {t["com.myoxus.document-properties.aliases-label"]()}
          </MyoxusText>
          {aliases.length > 0 ? (
            <Badge tone="info" data-testid="document-properties-alias-count">
              {aliases.length === 1
                ? t["com.myoxus.document-properties.aliases-count-one"]()
                : t["com.myoxus.document-properties.aliases-count"]({
                    count: String(aliases.length),
                  })}
            </Badge>
          ) : null}
        </Group>

        {aliases.length > 0 ? (
          <BadgeList>
            {aliases.map((alias) => (
              <BadgeListItem key={alias}>
                <RemovableBadge
                  tone="info"
                  removeLabel={
                    readonly ? undefined : t["com.myoxus.common.remove"]()
                  }
                  onRemove={
                    readonly || saving
                      ? undefined
                      : () => handleRemoveAlias(alias)
                  }
                  data-testid={`document-property-alias-${alias}`}
                >
                  {alias}
                </RemovableBadge>
              </BadgeListItem>
            ))}
          </BadgeList>
        ) : readonly ? (
          <MyoxusText tone="secondary" typographySlot="body-small">
            {t["com.myoxus.document-metadata.value.not-set"]()}
          </MyoxusText>
        ) : null}

        {!readonly ? (
          <Group align="center" wrap="nowrap">
            <Box miw={0} flex={1}>
              <MyoxusTextInput
                aria-label={t[
                  "com.myoxus.document-properties.alias-placeholder"
                ]()}
                block
                disabled={saving}
                placeholder={t[
                  "com.myoxus.document-properties.alias-placeholder"
                ]()}
                value={aliasInput}
                onChange={setAliasInput}
                onEnter={handleAddAlias}
                data-testid="document-properties-alias-input"
              />
            </Box>
            <Button
              size="large"
              type="button"
              variant="secondary"
              disabled={saving || !aliasInput.trim()}
              onClick={handleAddAlias}
              data-testid="document-properties-alias-add"
            >
              {t["com.myoxus.common.add"]()}
            </Button>
          </Group>
        ) : null}
      </Stack>

      {properties.length > 0 ? (
        <>
          <Divider />
          <Stack miw={0} data-testid="document-imported-properties-section">
            <DisclosureCardTrigger
              fullWidth
              expanded={importedExpanded}
              aria-expanded={importedExpanded}
              aria-controls={importedContentId}
              onClick={() => setImportedExpanded((prev) => !prev)}
              data-testid="document-properties-toggle"
            >
              <DisclosureCardIndicator expanded={importedExpanded} />
              <MyoxusText tone="secondary" typographySlot="body-strong">
                {t["com.myoxus.document-properties.imported-title"]()}
              </MyoxusText>
              <Badge
                tone="neutral"
                data-testid="document-properties-prop-count"
              >
                {properties.length === 1
                  ? t["com.myoxus.document-properties.properties-count-one"]()
                  : t["com.myoxus.document-properties.properties-count"]({
                      count: String(properties.length),
                    })}
              </Badge>
            </DisclosureCardTrigger>

            <Collapse expanded={importedExpanded}>
              <Stack
                id={importedContentId}
                miw={0}
                data-testid="document-properties-list"
              >
                {properties.map((property, idx) => (
                  <ImportedPropertyRow
                    key={`${property.key}-${idx}`}
                    property={property}
                    index={idx}
                    readonly={readonly}
                    saving={saving}
                    typeLabel={typeLabels[property.valueType]}
                    onUpdate={handleUpdateProperty}
                    onDelete={handleDeleteProperty}
                  />
                ))}
              </Stack>
            </Collapse>
          </Stack>
        </>
      ) : null}
    </Stack>
  );
}
