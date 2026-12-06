// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { FavoriteTag } from "@myoxus/core/components/page-list";
import { CollectionService } from "@myoxus/core/modules/collection";
import type {
  DialogComponentProps,
  WORKSPACE_DIALOG_SCHEMA,
} from "@myoxus/core/modules/dialogs";
import { FavoriteService } from "@myoxus/core/modules/favorite";
import { TagService } from "@myoxus/core/modules/tag";
import { useI18n } from "@myoxus/i18n";
import { ViewLayersIcon } from "@myoxus/icons/react";
import { useLiveData, useService } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { DatePicker } from "@myoxus/ui-facade/dates";
import {
  type ReactNode,
  type RefObject,
  useMemo,
  useRef,
  useState,
} from "react";

import { SelectorShell } from "./selector-shell";
import { WorkspaceDocPicker } from "./workspace-doc-picker";

function useDeferredClose<R>(onClose: (result?: R) => void) {
  const [open, setOpen] = useState(true);
  const pending = useRef<R | undefined>(undefined);
  const dismiss = (result?: R) => {
    if (!open) return;
    pending.current = result;
    setOpen(false);
  };
  return {
    dismiss,
    modalProps: {
      open,
      width: "xl" as const,
      height: "80%" as const,
      contentOptions: { bodyOverflow: "hidden" as const },
      onExitTransitionEnd: () => onClose(pending.current),
      onOpenChange: (next: boolean) => !next && dismiss(),
    },
  };
}

export interface EntitySelectorModalProps<T extends { id: string }> {
  title: ReactNode;
  items: readonly T[];
  initialIds: readonly string[];
  searchPlaceholder: string;
  emptyTitle: ReactNode;
  getLabel: (item: T) => string;
  testIdPrefix: string;
  renderIcon: (item: T) => ReactNode;
  renderTrailing?: (item: T) => ReactNode;
  returnFocusRef?: RefObject<HTMLElement | null>;
  onBeforeConfirm?: (ids: string[], proceed: () => void) => void;
  onClose: (selected?: string[]) => void;
}

/** Shared searchable multi-select modal over `Modal`, `SelectorShell`, and `SurfaceList`. */
export function EntitySelectorModal<T extends { id: string }>(
  p: EntitySelectorModalProps<T>,
) {
  const t = useI18n();
  const { dismiss, modalProps } = useDeferredClose(p.onClose);
  const [query, setQuery] = useState("");
  const [chosen, setChosen] = useState<string[]>(() => [...p.initialIds]);
  const { getLabel, items } = p;
  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase(t.language);
    return q
      ? items.filter((i) =>
          getLabel(i).toLocaleLowerCase(t.language).includes(q),
        )
      : items;
  }, [getLabel, items, query, t.language]);
  const toggle = (id: string) =>
    setChosen((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );

  return (
    <UI.Modal {...modalProps} returnFocusRef={p.returnFocusRef} title={p.title}>
      <SelectorShell
        placeholder={p.searchPlaceholder}
        count={chosen.length}
        empty={filtered.length === 0}
        emptyTitle={p.emptyTitle}
        onQuery={setQuery}
        onReset={() => setChosen([])}
        onCancel={() => dismiss()}
        onConfirm={() =>
          p.onBeforeConfirm
            ? p.onBeforeConfirm(chosen, () => dismiss(chosen))
            : dismiss(chosen)
        }
      >
        {filtered.map((item) => {
          const label = p.getLabel(item);
          const displayLabel = label || t["Untitled"]();
          const selected = chosen.includes(item.id);
          return (
            <UI.SurfaceListItem
              key={item.id}
              component="div"
              alignItems="center"
              density="compact"
              fullWidth
              interactive
              layout="row"
              selected={selected}
              data-testid={`${p.testIdPrefix}-${item.id}`}
              onClick={() => toggle(item.id)}
            >
              <UI.Checkbox
                size="xs"
                checked={selected}
                onClick={(event) => event.stopPropagation()}
                onChange={() => toggle(item.id)}
                aria-label={displayLabel}
              />
              <UI.SurfaceListItemIcon>
                {p.renderIcon(item)}
              </UI.SurfaceListItemIcon>
              <UI.SurfaceListItemMain grow>
                <UI.SurfaceListText kind="title">
                  {displayLabel}
                </UI.SurfaceListText>
              </UI.SurfaceListItemMain>
              {p.renderTrailing && (
                <>
                  <UI.SurfaceListSpacer />
                  {p.renderTrailing(item)}
                </>
              )}
            </UI.SurfaceListItem>
          );
        })}
      </SelectorShell>
    </UI.Modal>
  );
}

function TagFavoriteButton({ tagId }: { tagId: string }) {
  const t = useI18n();
  const fav = useService(FavoriteService).favoriteList;
  const active = useLiveData(fav.isFavorite$("tag", tagId));
  return (
    <FavoriteTag
      active={active}
      onClick={() => {
        fav.toggle("tag", tagId);
        UI.notify({
          title:
            t[
              active
                ? "com.myoxus.toastMessage.removedFavorites"
                : "com.myoxus.toastMessage.addedFavorites"
            ](),
        });
      }}
    />
  );
}

/** Tag multi-select dialog adapter over `EntitySelectorModal`. */
export function TagSelectorDialog({
  close,
  init,
  returnFocusRef,
  onBeforeConfirm,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["tag-selector"]>) {
  const t = useI18n();
  const tags = useLiveData(useService(TagService).tagList.tagMetas$);
  return (
    <EntitySelectorModal
      title={t["Tags"]()}
      items={tags}
      initialIds={init}
      searchPlaceholder={t["com.myoxus.selector-tag.search.placeholder"]()}
      emptyTitle={t["com.myoxus.rootAppSidebar.tags.empty"]()}
      getLabel={(tag) => tag.name}
      testIdPrefix="tag-selector-item"
      renderIcon={(tag) => (
        <UI.ColorSwatch tagColorRole={tag.color} shape="circle" />
      )}
      renderTrailing={(tag) => (
        <>
          {tag.archived ? (
            <UI.Badge>{t["com.myoxus.tags.status.archived"]()}</UI.Badge>
          ) : null}
          <TagFavoriteButton tagId={tag.id} />
        </>
      )}
      returnFocusRef={returnFocusRef}
      onBeforeConfirm={onBeforeConfirm}
      onClose={close}
    />
  );
}

/** Collection multi-select dialog adapter over `EntitySelectorModal`. */
export function CollectionSelectorDialog({
  close,
  init,
  returnFocusRef,
  onBeforeConfirm,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["collection-selector"]>) {
  const t = useI18n();
  const collections = useLiveData(
    useService(CollectionService).collectionMetas$,
  );
  return (
    <EntitySelectorModal
      title={t["Collections"]()}
      items={collections}
      initialIds={init}
      searchPlaceholder={t[
        "com.myoxus.selector-collection.search.placeholder"
      ]()}
      emptyTitle={t["com.myoxus.collections.empty.message"]()}
      getLabel={(meta) => meta.title.trim()}
      testIdPrefix="collection-selector-item"
      renderIcon={() => <ViewLayersIcon />}
      returnFocusRef={returnFocusRef}
      onBeforeConfirm={onBeforeConfirm}
      onClose={close}
    />
  );
}

/** Document selector modal delegating list rendering to cleanroom `WorkspaceDocPicker`. */
export function DocSelectorDialog({
  close,
  init,
  multiple = true,
  extraFilters,
  returnFocusRef,
  onBeforeConfirm,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["doc-selector"]>) {
  const t = useI18n();
  const { dismiss, modalProps } = useDeferredClose(close);
  return (
    <UI.Modal
      {...modalProps}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.selectPage.title"]()}
    >
      <WorkspaceDocPicker
        initialIds={init}
        multiSelect={multiple}
        requiredFilters={extraFilters}
        onCancel={() => dismiss()}
        onConfirm={(ids) =>
          onBeforeConfirm
            ? onBeforeConfirm(ids, () => dismiss(ids))
            : dismiss(ids)
        }
      />
    </UI.Modal>
  );
}

/** Anchored inline date picker dialog over Mantine `DatePicker` & `Menu`. */
export function DateSelectorDialog({
  close,
  position: pos,
  onSelect,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["date-selector"]>) {
  const t = useI18n();
  const [value, setValue] = useState<string>();
  const style = {
    position: "fixed" as const,
    left: pos ? pos[0] : "50%",
    top: pos ? pos[1] : "50%",
    width: pos ? pos[2] : 0,
    height: pos ? pos[3] : 0,
  };
  return (
    <UI.Menu
      rootOptions={{
        modal: true,
        open: true,
        onOpenChange: (n) => !n && close(),
      }}
      contentOptions={{ side: "bottom", sideOffset: 8, align: "start" }}
      items={
        <DatePicker
          weekDays={t["com.myoxus.common.calendar.week-days"]()}
          monthNames={t["com.myoxus.common.calendar.month-names"]()}
          todayLabel={t["com.myoxus.common.calendar.today"]()}
          value={value}
          onChange={(v) => {
            setValue(v);
            onSelect?.(v);
          }}
        />
      }
    >
      <div style={style} />
    </UI.Menu>
  );
}
