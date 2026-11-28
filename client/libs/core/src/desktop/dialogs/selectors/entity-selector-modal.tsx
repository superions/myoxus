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
import {
  Badge,
  Checkbox,
  ColorSwatch,
  DatePicker,
  EmptyState,
  Menu,
  Modal,
  notify,
  Scrollable,
  SurfaceList,
  SurfaceListItem,
  SurfaceListItemIcon,
  SurfaceListItemMain,
  SurfaceListSpacer,
  SurfaceListText,
} from "@myoxus/ui-facade";
import {
  type ReactNode,
  type RefObject,
  useMemo,
  useRef,
  useState,
} from "react";

import { DocPicker } from "./doc-picker";
import { SelectorFrame } from "./selector-frame";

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

/** Shared searchable multi-select modal over `Modal`, `SelectorFrame`, and `SurfaceList`. */
export function EntitySelectorModal<T extends { id: string }>({
  title,
  items,
  initialIds,
  searchPlaceholder,
  emptyTitle,
  getLabel,
  testIdPrefix,
  renderIcon,
  renderTrailing,
  returnFocusRef,
  onBeforeConfirm,
  onClose,
}: EntitySelectorModalProps<T>) {
  const t = useI18n();
  const { dismiss, modalProps } = useDeferredClose(onClose);
  const [query, setQuery] = useState("");
  const [chosen, setChosen] = useState<string[]>(() => [...initialIds]);

  const filtered = useMemo(() => {
    const q = query.trim().toLocaleLowerCase(t.language);
    return q
      ? items.filter((item) =>
          getLabel(item).toLocaleLowerCase(t.language).includes(q),
        )
      : items;
  }, [getLabel, items, query, t.language]);

  const toggle = (id: string) =>
    setChosen((prev) =>
      prev.includes(id) ? prev.filter((x) => x !== id) : [...prev, id],
    );

  return (
    <Modal {...modalProps} returnFocusRef={returnFocusRef} title={title}>
      <SelectorFrame
        searchPlaceholder={searchPlaceholder}
        selectedCount={chosen.length}
        onSearch={setQuery}
        onClear={() => setChosen([])}
        onCancel={() => dismiss()}
        onConfirm={() =>
          onBeforeConfirm
            ? onBeforeConfirm(chosen, () => dismiss(chosen))
            : dismiss(chosen)
        }
      >
        {filtered.length === 0 ? (
          <EmptyState title={emptyTitle} />
        ) : (
          <Scrollable.Viewport fill scrollbars="y">
            <SurfaceList>
              {filtered.map((item) => {
                const label = getLabel(item);
                return (
                  <SurfaceListItem
                    key={item.id}
                    data-testid={`${testIdPrefix}-${item.id}`}
                    onClick={() => toggle(item.id)}
                  >
                    <Checkbox
                      checked={chosen.includes(item.id)}
                      onChange={() => toggle(item.id)}
                      aria-label={label}
                    />
                    <SurfaceListItemIcon>
                      {renderIcon(item)}
                    </SurfaceListItemIcon>
                    <SurfaceListItemMain>
                      <SurfaceListText kind="title">
                        {label || t["Untitled"]()}
                      </SurfaceListText>
                    </SurfaceListItemMain>
                    {renderTrailing ? (
                      <>
                        <SurfaceListSpacer />
                        {renderTrailing(item)}
                      </>
                    ) : null}
                  </SurfaceListItem>
                );
              })}
            </SurfaceList>
          </Scrollable.Viewport>
        )}
      </SelectorFrame>
    </Modal>
  );
}

function TagFavoriteButton({ tagId }: { tagId: string }) {
  const t = useI18n();
  const favorites = useService(FavoriteService).favoriteList;
  const active = useLiveData(favorites.isFavorite$("tag", tagId));
  return (
    <FavoriteTag
      active={active}
      onClick={() => {
        favorites.toggle("tag", tagId);
        notify({
          title: active
            ? t["com.myoxus.toastMessage.removedFavorites"]()
            : t["com.myoxus.toastMessage.addedFavorites"](),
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
      renderIcon={(tag) => <ColorSwatch color={tag.color} size={14} />}
      renderTrailing={(tag) => (
        <>
          {tag.archived ? (
            <Badge>{t["com.myoxus.tags.status.archived"]()}</Badge>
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
      getLabel={(meta) => meta.title}
      testIdPrefix="collection-selector-item"
      renderIcon={() => <ViewLayersIcon />}
      returnFocusRef={returnFocusRef}
      onBeforeConfirm={onBeforeConfirm}
      onClose={close}
    />
  );
}

/** Document selector modal delegating list rendering to cleanroom `DocPicker`. */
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
    <Modal
      {...modalProps}
      returnFocusRef={returnFocusRef}
      title={t["com.myoxus.selectPage.title"]()}
    >
      <DocPicker
        init={init}
        multiple={multiple}
        extraFilters={extraFilters}
        onCancel={() => dismiss()}
        onConfirm={(ids) =>
          onBeforeConfirm
            ? onBeforeConfirm(ids, () => dismiss(ids))
            : dismiss(ids)
        }
      />
    </Modal>
  );
}

/** Anchored inline date picker dialog over Mantine `DatePicker` & `Menu`. */
export function DateSelectorDialog({
  close,
  position,
  onSelect,
}: DialogComponentProps<WORKSPACE_DIALOG_SCHEMA["date-selector"]>) {
  const t = useI18n();
  const [value, setValue] = useState<string>();
  const anchor = {
    position: "fixed" as const,
    left: position ? position[0] : "50%",
    top: position ? position[1] : "50%",
    width: position ? position[2] : 0,
    height: position ? position[3] : 0,
  };
  return (
    <Menu
      rootOptions={{
        modal: true,
        open: true,
        onOpenChange: (next) => !next && close(),
      }}
      contentOptions={{ side: "bottom", sideOffset: 8, align: "start" }}
      items={
        <DatePicker
          weekDays={t["com.myoxus.common.calendar.week-days"]()}
          monthNames={t["com.myoxus.common.calendar.month-names"]()}
          todayLabel={t["com.myoxus.common.calendar.today"]()}
          value={value}
          onChange={(next) => {
            setValue(next);
            onSelect?.(next);
          }}
        />
      }
    >
      <div style={anchor} />
    </Menu>
  );
}
