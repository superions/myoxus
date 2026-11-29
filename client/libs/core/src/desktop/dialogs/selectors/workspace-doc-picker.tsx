// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { Filters } from "@myoxus/core/components/filter";
import { AddFilterMenu } from "@myoxus/core/components/filter/add-filter";
import {
  CollectionRulesService,
  type FilterParams,
} from "@myoxus/core/modules/collection-rules";
import { DocDisplayMetaService } from "@myoxus/core/modules/doc-display-meta";
import { Trans, useI18n } from "@myoxus/i18n";
import { FilterIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useEffect, useState } from "react";

import { SelectorShell } from "./selector-shell";

const ACTIVE: FilterParams = {
  type: "system",
  key: "trash",
  method: "is",
  value: "false",
};

function DocRow(p: { id: string; on: boolean; toggle: (id: string) => void }) {
  const t = useI18n();
  const meta = useService(DocDisplayMetaService);
  const title = useLiveData(meta.title$(p.id)) || t["Untitled"]();
  const Icon = useLiveData(meta.icon$(p.id));
  return (
    <UI.SelectableCardRow
      type="button"
      appearance="row"
      density="compact"
      selected={p.on}
      data-testid={`select-page-row-${p.id}`}
      onClick={() => p.toggle(p.id)}
    >
      <UI.Group gap="xs" wrap="nowrap">
        <UI.Checkbox
          size="xs"
          checked={p.on}
          onChange={() => {}}
          aria-label={title}
        />
        <Icon />
        <UI.MyoxusText truncate="end" typographySlot="body-small">
          {title}
        </UI.MyoxusText>
      </UI.Group>
    </UI.SelectableCardRow>
  );
}

export interface WorkspaceDocPickerProps {
  initialIds?: readonly string[];
  multiSelect?: boolean;
  requiredFilters?: readonly FilterParams[];
  onConfirm?: (ids: string[]) => void;
  onCancel?: () => void;
}

/** Filterable workspace document selector shared by `DocSelectorDialog` and `CollectionEditorDialog`. */
export function WorkspaceDocPicker(p: WorkspaceDocPickerProps) {
  const t = useI18n();
  const rulesSvc = useService(CollectionRulesService);
  const multi = p.multiSelect ?? true;
  const { initialIds } = p;
  const [query, setQuery] = useState("");
  const [rules, setRules] = useState<FilterParams[]>([]);
  const [ids, setIds] = useState<string[]>([]);
  const [picked, setPicked] = useState<string[]>(() =>
    (initialIds ?? []).slice(0, multi ? undefined : 1),
  );
  useEffect(() => {
    setPicked((initialIds ?? []).slice(0, multi ? undefined : 1));
  }, [initialIds, multi]);
  useEffect(() => {
    const q: FilterParams[] = query
      ? [{ type: "system", key: "title", method: "include", value: query }]
      : [];
    const base = rules.length ? rules : [ACTIVE];
    const filters = [...base, ...q, ...(p.requiredFilters ?? [])];
    const sub = rulesSvc.watch({ filters }).subscribe({
      next: (r) => setIds(r.groups.flatMap((g) => g.items)),
      error: () => setIds([]),
    });
    return () => sub.unsubscribe();
  }, [query, p.requiredFilters, rules, rulesSvc]);
  const toggle = (id: string) =>
    setPicked((c) =>
      c.includes(id) ? c.filter((x) => x !== id) : multi ? [...c, id] : [id],
    );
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
      onQuery={setQuery}
      onReset={() => setPicked([])}
      onCancel={p.onCancel}
      onConfirm={() => p.onConfirm?.(picked)}
    >
      {ids.map((id) => (
        <DocRow key={id} id={id} on={picked.includes(id)} toggle={toggle} />
      ))}
    </SelectorShell>
  );
}
