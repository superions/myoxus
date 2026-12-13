// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { AddFilterMenu, Filters } from "@myoxus/core/components/filter";
import {
  CollectionRulesService,
  type FilterParams,
} from "@myoxus/core/modules/collection-rules";
import { DocsService } from "@myoxus/core/modules/doc";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { type Tag, TagService } from "@myoxus/core/modules/tag";
import { i18nTime, Trans, useI18n } from "@myoxus/i18n";
import { FilterIcon } from "@myoxus/icons/react";
import { useLiveData, useService, useServiceOptional } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { type ReactNode, useEffect, useRef, useState } from "react";

import { SelectorShell } from "./selector-shell";

const ACTIVE_FILTER: FilterParams = {
  type: "system",
  key: "trash",
  method: "is",
  value: "false",
};

const NON_EMPTY_JOURNAL_FILTER: FilterParams = {
  type: "system",
  key: "empty-journal",
  method: "is",
  value: "false",
};

const CONTENT_DOC_KIND_FILTER: FilterParams = {
  type: "system",
  key: "docKind",
  method: "is",
  value: "content",
};

const MAX_INLINE_TAGS = 4;

function DocTagChip({ tag }: { tag: Tag }) {
  const t = useI18n();
  const name = useLiveData(tag.value$) || t["Untitled"]();
  const color = useLiveData(tag.color$);
  return (
    <UI.BadgeListItem>
      <UI.Badge
        prefix={
          <UI.ColorSwatch
            tagColorRole={color}
            shape="circle"
            size="var(--mantine-spacing-xs)"
          />
        }
      >
        {name}
      </UI.Badge>
    </UI.BadgeListItem>
  );
}

function DocRow(p: { id: string; on: boolean; toggle: (id: string) => void }) {
  const t = useI18n();
  const meta = useService(DocDisplayMetaService);
  const docsSvc = useServiceOptional(DocsService);
  const tagSvc = useServiceOptional(TagService);
  const title = useLiveData(meta.title$(p.id)) || t["Untitled"]();
  const Icon = useLiveData(meta.icon$(p.id));
  const doc = useLiveData(docsSvc?.list.doc$(p.id));
  const docMeta = useLiveData(doc?.meta$);
  const tags = useLiveData(tagSvc?.tagList.tagsByPageId$(p.id)) ?? [];

  const timestamp = docMeta?.updatedDate ?? docMeta?.createDate;
  const visibleTags =
    tags.length > MAX_INLINE_TAGS ? tags.slice(0, MAX_INLINE_TAGS - 1) : tags;
  const overflowCount = tags.length - visibleTags.length;

  return (
    <UI.SurfaceListItem
      component="label"
      alignItems="center"
      density="compact"
      fullWidth
      interactive
      layout="row"
      selected={p.on}
      data-testid={`select-page-row-${p.id}`}
    >
      <UI.Checkbox
        size="xs"
        checked={p.on}
        onChange={() => p.toggle(p.id)}
        aria-label={title}
      />
      <UI.SurfaceListItemIcon size="md">
        <Icon />
      </UI.SurfaceListItemIcon>
      <UI.SurfaceListItemMain grow>
        <UI.SurfaceListText kind="title">{title}</UI.SurfaceListText>
      </UI.SurfaceListItemMain>
      {visibleTags.length > 0 ? (
        <UI.SurfaceListMeta layout="row-group">
          <UI.BadgeList>
            {visibleTags.map((tag) => (
              <DocTagChip key={tag.id} tag={tag} />
            ))}
            {overflowCount > 0 ? (
              <UI.BadgeListItem>
                <UI.Badge>{`+${overflowCount}`}</UI.Badge>
              </UI.BadgeListItem>
            ) : null}
          </UI.BadgeList>
        </UI.SurfaceListMeta>
      ) : null}
      {timestamp != null ? (
        <UI.SurfaceListMeta layout="inline" title={i18nTime(timestamp)}>
          <UI.MyoxusText
            component="span"
            tone="secondary"
            typographySlot="body-small"
            truncate
          >
            {i18nTime(timestamp, { relative: true })}
          </UI.MyoxusText>
        </UI.SurfaceListMeta>
      ) : null}
    </UI.SurfaceListItem>
  );
}

export interface WorkspaceDocPickerProps {
  initialIds?: readonly string[];
  multiSelect?: boolean;
  requiredFilters?: readonly FilterParams[];
  confirmLabel?: ReactNode;
  onChange?: (ids: string[]) => void;
  onConfirm?: (ids: string[]) => void;
  onCancel?: () => void;
}

/** Filterable workspace document selector shared by `DocSelectorDialog` and `CollectionEditorDialog`. */
export function WorkspaceDocPicker(p: WorkspaceDocPickerProps) {
  const t = useI18n();
  const rulesSvc = useService(CollectionRulesService);
  const multi = p.multiSelect ?? true;
  const { initialIds, onChange } = p;
  const [query, setQuery] = useState("");
  const [rules, setRules] = useState<FilterParams[]>([]);
  const [ids, setIds] = useState<string[]>([]);
  const [picked, setPicked] = useState<string[]>(() =>
    (initialIds ?? []).slice(0, multi ? undefined : 1),
  );
  const normalizedInitial = (initialIds ?? []).slice(0, multi ? undefined : 1);
  const initialKey = JSON.stringify(normalizedInitial);
  const prevInitialKeyRef = useRef(initialKey);

  useEffect(() => {
    if (prevInitialKeyRef.current !== initialKey) {
      prevInitialKeyRef.current = initialKey;
      setPicked(normalizedInitial);
    }
  }, [initialKey, normalizedInitial]);

  useEffect(() => {
    const trimmed = query.trim();
    const searchFilter: FilterParams[] = trimmed
      ? [{ type: "system", key: "title", method: "match", value: trimmed }]
      : [];
    const primaryFilters: FilterParams[] = rules.length
      ? [...rules, ...searchFilter]
      : [ACTIVE_FILTER, ...searchFilter];
    const extraFilters: FilterParams[] = [
      ...(p.requiredFilters ?? []),
      ACTIVE_FILTER,
      NON_EMPTY_JOURNAL_FILTER,
      CONTENT_DOC_KIND_FILTER,
    ];
    const sub = rulesSvc
      .watch({
        filters: primaryFilters,
        extraFilters,
        orderBy: { type: "system", key: "updatedAt", desc: true },
      })
      .subscribe({
        next: (r) =>
          setIds(Array.from(new Set(r.groups.flatMap((g) => g.items)))),
        error: () => setIds([]),
      });
    return () => sub.unsubscribe();
  }, [query, p.requiredFilters, rules, rulesSvc]);

  const toggle = (id: string) => {
    const next = picked.includes(id)
      ? picked.filter((x) => x !== id)
      : multi
        ? [...picked, id]
        : [id];
    setPicked(next);
    onChange?.(next);
  };

  const handleReset = () => {
    setPicked([]);
    onChange?.([]);
  };

  const toolbar = (
    <UI.Menu
      items={<AddFilterMenu onAdd={(r) => setRules((v) => [...v, r])} />}
    >
      <UI.IconButton
        icon={<FilterIcon />}
        aria-label={t["com.myoxus.filter"]()}
      />
    </UI.Menu>
  );

  return (
    <SelectorShell
      placeholder={t["com.myoxus.editCollection.search.placeholder"]()}
      count={picked.length}
      empty={!ids.length}
      emptyTitle={t["com.myoxus.selectPage.empty"]()}
      emptyDesc={
        query && (
          <Trans
            i18nKey="com.myoxus.selectPage.empty.tips"
            values={{ search: query }}
            components={{ 1: <strong /> }}
          />
        )
      }
      subHeader={
        rules.length > 0 && <Filters filters={rules} onChange={setRules} />
      }
      toolbar={toolbar}
      confirmLabel={p.confirmLabel}
      listLabel={t["com.myoxus.workspace-pages.kind.documents"]()}
      onQuery={setQuery}
      onReset={handleReset}
      onCancel={p.onCancel}
      onConfirm={() => p.onConfirm?.(picked)}
    >
      {ids.map((id) => (
        <DocRow key={id} id={id} on={picked.includes(id)} toggle={toggle} />
      ))}
    </SelectorShell>
  );
}
