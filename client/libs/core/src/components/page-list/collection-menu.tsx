// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { CompatibleFavoriteItemsAdapter } from "@myoxus/core/modules/favorite";
import { WorkbenchService } from "@myoxus/core/modules/workbench";
import { useI18n } from "@myoxus/i18n";
import {
  DeleteIcon,
  EditIcon,
  FilterIcon,
  OpenInNewIcon,
  PlusIcon,
  SplitViewIcon,
} from "@myoxus/icons/react";
import { useLiveData, useService, useServices } from "@myoxus/infra";
import { track } from "@myoxus/track";
import * as UI from "@myoxus/ui-facade";
import { type PropsWithChildren, type ReactNode, useMemo } from "react";

import { type Collection, CollectionService } from "../../modules/collection";
import { IsFavoriteIcon } from "../pure/icons";

type TimestampValue = Date | number;
export type TagMeta = {
  archived?: boolean;
  color: UI.TagColorRole;
  createDate?: TimestampValue;
  id: string;
  name: string;
  pageCount?: number;
  updatedDate?: TimestampValue;
};

function buildTrashModalText(t: ReturnType<typeof useI18n>, names: string[]) {
  if (names.length <= 1) {
    return {
      body: t["com.myoxus.moveToTrash.confirmModal.description"]({
        title: names[0] || t["Untitled"](),
      }),
      heading: t["com.myoxus.moveToTrash.confirmModal.title"](),
    };
  }
  const number = String(names.length);
  return {
    body: t["com.myoxus.moveToTrash.confirmModal.description.multiple"]({
      number,
    }),
    heading: t["com.myoxus.moveToTrash.confirmModal.title.multiple"]({
      number,
    }),
  };
}

const DELETE_BTN_OPTS = {
  ["data-testid" as string]: "confirm-delete-page",
  variant: "error",
} as const;

function TrashConfirmDialog({
  titles,
  ...dialogRest
}: UI.ConfirmModalProps & { titles: string[] }) {
  const t = useI18n();
  const copy = buildTrashModalText(t, titles);
  return (
    <UI.ConfirmModal
      {...dialogRest}
      cancelText={t["com.myoxus.confirmModal.button.cancel"]()}
      confirmButtonOptions={DELETE_BTN_OPTS}
      confirmText={t.Delete()}
      description={copy.body}
      title={copy.heading}
    />
  );
}

export function MoveToTrash(itemProps: UI.MenuItemProps) {
  return (
    <UI.MenuItem {...itemProps} prefixIcon={<DeleteIcon />} type="danger">
      {useI18n()["com.myoxus.moveToTrash.title"]()}
    </UI.MenuItem>
  );
}
MoveToTrash.ConfirmModal = TrashConfirmDialog;

type CollectionMenuProps = PropsWithChildren<{
  collection: Collection;
  onAddDocToCollection?: () => void;
  openRenameModal?: () => void;
}>;

/** Context/overflow menu for workspace collections. */
export function CollectionOperations(props: CollectionMenuProps) {
  const { children, collection } = props;
  const t = useI18n();
  const deps = useServices({
    CollectionService,
    WorkbenchService,
    WorkspaceDialogService,
  });
  const favAdapter = useService(CompatibleFavoriteItemsAdapter);
  const { openPromptModal } = UI.usePromptModal();
  const starred = useLiveData(
    useMemo(
      () => favAdapter.isFavorite$(collection.id, "collection"),
      [collection.id, favAdapter],
    ),
  );
  const rename = () =>
    props.openRenameModal
      ? props.openRenameModal()
      : openPromptModal({
          cancelText: t["com.myoxus.editCollection.button.cancel"](),
          confirmButtonOptions: { variant: "primary" },
          confirmText: t["com.myoxus.editCollection.save"](),
          inputOptions: {
            placeholder: t["com.myoxus.editCollectionName.name.placeholder"](),
          },
          label: t["com.myoxus.editCollectionName.name"](),
          onConfirm: (name) =>
            deps.collectionService.updateCollection(collection.id, { name }),
          title: t["com.myoxus.editCollection.renameCollection"](),
        });
  const openAt = (at: "new-tab" | "tail") =>
    deps.workbenchService.workbench.openCollection(collection.id, { at });
  const row = (
    id: string,
    glyph: ReactNode,
    text: string,
    run: () => void,
    danger?: boolean,
  ) => (
    <UI.MenuItem
      key={id}
      data-testid="collection-option"
      onClick={run}
      prefixIcon={glyph}
      type={danger ? "danger" : undefined}
    >
      {text}
    </UI.MenuItem>
  );
  const favKey = starred
    ? "com.myoxus.favoritePageOperation.remove"
    : "com.myoxus.favoritePageOperation.add";
  return (
    <UI.Menu
      items={
        <UI.MenuPanel>
          {row(
            "rename",
            <EditIcon />,
            t["com.myoxus.collection.menu.rename"](),
            rename,
          )}
          {row(
            "edit",
            <FilterIcon />,
            t["com.myoxus.collection.menu.edit"](),
            () => {
              track.collection.collection.$.editCollection();
              deps.workspaceDialogService.open("collection-editor", {
                collectionId: collection.id,
              });
            },
          )}
          {props.onAddDocToCollection
            ? row(
                "add",
                <PlusIcon />,
                t["New Page"](),
                props.onAddDocToCollection,
              )
            : null}
          {row("fav", <IsFavoriteIcon favorite={starred} />, t[favKey](), () =>
            favAdapter.toggle(collection.id, "collection"),
          )}
          {row(
            "tab",
            <OpenInNewIcon />,
            t["com.myoxus.workbench.tab.page-menu-open"](),
            () => openAt("new-tab"),
          )}
          {BUILD_CONFIG.isElectron
            ? row(
                "split",
                <SplitViewIcon />,
                t["com.myoxus.workbench.split-view.page-menu-open"](),
                () => openAt("tail"),
              )
            : null}
          <UI.MenuSeparator />
          {row(
            "del",
            <DeleteIcon />,
            t["Delete"](),
            () => deps.collectionService.deleteCollection(collection.id),
            true,
          )}
        </UI.MenuPanel>
      }
    >
      {children}
    </UI.Menu>
  );
}
