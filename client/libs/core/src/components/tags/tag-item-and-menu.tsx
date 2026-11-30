// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { TagMetadataModal } from "@myoxus/core/modules/tag/view/tag-metadata-modal";
import { Trans, useI18n } from "@myoxus/i18n";
import {
  ArchiveIcon,
  ArchiveRestoreIcon,
  DeleteIcon,
  EditIcon,
  TagsIcon,
} from "@myoxus/icons/react";
import {
  Badge,
  BadgeList,
  BadgeListItem,
  ColorSwatch,
  Menu,
  MenuItem,
  MenuSeparator,
  RemovableBadge,
  type TagColorRole,
  useConfirmModal,
} from "@myoxus/ui-facade";
import {
  Fragment,
  type HTMLAttributes,
  type PropsWithChildren,
  type ReactNode,
  type RefObject,
  useCallback,
  useMemo,
  useRef,
  useState,
} from "react";

export type TagDisplayMode = "inline-tag" | "list-tag" | "db-label";

export type TagLike = Readonly<{
  id: string;
  name: string;
  color: TagColorRole;
  description?: string;
  archived?: boolean;
}>;

export type TagColor = Readonly<{
  id: string;
  value: TagColorRole;
  name?: string;
}>;

export type TagMetadataUpdate = {
  readonly name: string;
  readonly color: TagColorRole;
  readonly description: string;
};

export type TagItemProps = {
  tag: TagLike;
  mode: TagDisplayMode;
  idx?: number;
  focused?: boolean;
  onRemoved?: () => void;
};

function resolveTagVisualMeta(
  tag: TagLike,
  archivedStatusText: string | undefined,
  mode: TagDisplayMode,
) {
  const icon = tag.archived ? (
    <ArchiveIcon aria-hidden="true" />
  ) : mode === "db-label" ? undefined : (
    <ColorSwatch shape="circle" tagColorRole={tag.color} />
  );
  const label = archivedStatusText
    ? `${tag.name}, ${archivedStatusText}`
    : tag.name;
  const tooltip = archivedStatusText
    ? `${tag.name} - ${archivedStatusText}`
    : tag.name;
  return { icon, label, tooltip };
}

export function TagItem(props: TagItemProps) {
  const { focused, idx, mode, onRemoved, tag } = props;
  const i18n = useI18n();
  const archivedText = tag.archived
    ? i18n["com.myoxus.tags.status.archived"]()
    : undefined;
  const visual = resolveTagVisualMeta(tag, archivedText, mode);

  const domMeta = {
    "aria-label": visual.label,
    "data-focused": focused ? "true" : undefined,
    "data-idx": idx,
    "data-tag-archived": tag.archived ? "true" : undefined,
    "data-tag-id": tag.id,
    "data-tag-value": tag.name,
    tagColorRole: tag.color,
    title: visual.tooltip,
  } as const;

  if (mode === "list-tag" && !onRemoved) {
    return (
      <Badge {...domMeta} prefix={visual.icon}>
        {tag.name}
      </Badge>
    );
  }

  return (
    <RemovableBadge
      {...domMeta}
      data-testid={onRemoved ? "tag-removable-badge" : undefined}
      onRemove={onRemoved}
      prefix={visual.icon}
      removeLabel={i18n["com.myoxus.common.remove-item"]({ item: tag.name })}
      selected={focused}
    >
      {tag.name}
    </RemovableBadge>
  );
}

export type InlineTagListProps = Omit<
  HTMLAttributes<HTMLDivElement>,
  "onChange"
> & {
  tags: TagLike[];
  tagMode: "inline-tag" | "db-label";
  focusedIndex?: number;
  onRemoved?: (id: string) => void;
};

export function InlineTagList(props: PropsWithChildren<InlineTagListProps>) {
  const { children, focusedIndex, onRemoved, tagMode, tags } = props;
  return (
    <BadgeList data-testid="inline-tags-list" grow>
      {tags.map((entry, slotIndex) =>
        entry ? (
          <BadgeListItem key={entry.id}>
            <TagItem
              focused={focusedIndex === slotIndex}
              idx={slotIndex}
              mode={tagMode}
              onRemoved={onRemoved ? () => onRemoved(entry.id) : undefined}
              tag={entry}
            />
          </BadgeListItem>
        ) : null,
      )}
      {children ? <BadgeListItem grow>{children}</BadgeListItem> : null}
    </BadgeList>
  );
}

interface ActionMenuEntry {
  id: string;
  caption: string;
  glyph: ReactNode;
  destructive?: boolean;
  dividerBefore?: boolean;
  execute: () => void;
}

export type TagEditMenuProps = PropsWithChildren<{
  tag: TagLike;
  colors: TagColor[];
  canEdit?: boolean;
  canDeletePermanently?: boolean;
  jumpToTag?: (tagId: string) => void;
  onTagUpdate: (tagId: string, metadata: TagMetadataUpdate) => Promise<boolean>;
  onTagArchive: (tagId: string) => void;
  onTagRestore?: (tagId: string) => void;
  onTagDeletePermanently?: (tagId: string) => Promise<boolean>;
}>;

function useDeleteTagConfirmation(
  tag: TagLike,
  originRef: RefObject<HTMLElement | null>,
  deletePermanent?: (tagId: string) => Promise<boolean>,
) {
  const i18n = useI18n();
  const confirm = useConfirmModal();

  return useCallback(() => {
    if (!deletePermanent) return;
    confirm.openConfirmModal({
      cancelText: i18n["Cancel"](),
      closeOnConfirm: false,
      confirmButtonOptions: { variant: "error" },
      confirmText:
        i18n["com.myoxus.all-docs.quick-action.delete-permanently"](),
      description: (
        <Trans
          components={{ 1: <strong /> }}
          i18nKey="com.myoxus.delete-tags.confirm.description"
          values={{ tag: tag.name }}
        />
      ),
      onConfirm: async () => {
        if (await deletePermanent(tag.id)) {
          confirm.closeConfirmModal();
        }
      },
      returnFocusRef: originRef,
      title: i18n["com.myoxus.delete-tags.confirm.title"](),
    });
  }, [confirm, deletePermanent, i18n, originRef, tag.id, tag.name]);
}

function buildTagMenuEntries(params: {
  allowEdit: boolean;
  allowPermanentDelete: boolean;
  i18n: ReturnType<typeof useI18n>;
  onArchive: () => void;
  onDelete: () => void;
  onEdit: () => void;
  onNavigate?: () => void;
  onRestore: () => void;
  tagArchived: boolean;
}): ActionMenuEntry[] {
  const {
    allowEdit,
    allowPermanentDelete,
    i18n,
    onArchive,
    onDelete,
    onEdit,
    onNavigate,
    onRestore,
    tagArchived,
  } = params;

  const entries: ActionMenuEntry[] = [];
  if (tagArchived) {
    if (allowEdit) {
      entries.push({
        caption: i18n["com.myoxus.tags.restore.action"](),
        execute: onRestore,
        glyph: <ArchiveRestoreIcon />,
        id: "restore-tag",
      });
    }
    if (onNavigate) {
      entries.push({
        caption: i18n["com.myoxus.page-properties.tags.open-tags-page"](),
        execute: onNavigate,
        glyph: <TagsIcon />,
        id: "jump-to-tag",
      });
    }
    if (allowPermanentDelete) {
      entries.push({
        caption: i18n["com.myoxus.all-docs.quick-action.delete-permanently"](),
        destructive: true,
        dividerBefore: entries.length > 0,
        execute: onDelete,
        glyph: <DeleteIcon />,
        id: "delete-tag",
      });
    }
    return entries;
  }

  if (!allowEdit) {
    return entries;
  }

  entries.push(
    {
      caption: i18n["Edit"](),
      execute: onEdit,
      glyph: <EditIcon />,
      id: "edit-tag",
    },
    {
      caption: i18n["com.myoxus.tags.archive.action"](),
      destructive: true,
      execute: onArchive,
      glyph: <ArchiveIcon />,
      id: "archive-tag",
    },
  );
  if (onNavigate) {
    entries.push({
      caption: i18n["com.myoxus.page-properties.tags.open-tags-page"](),
      execute: onNavigate,
      glyph: <TagsIcon />,
      id: "jump-to-tag",
    });
  }
  return entries;
}

/** Declarative tag action menu for metadata editing, archiving, restoration, and deletion. */
export function TagEditMenu(props: TagEditMenuProps) {
  const {
    canDeletePermanently = false,
    canEdit = true,
    children,
    colors,
    jumpToTag,
    onTagArchive,
    onTagDeletePermanently,
    onTagRestore,
    onTagUpdate,
    tag,
  } = props;
  const i18n = useI18n();
  const [editorVisible, setEditorVisible] = useState(false);
  const openerElementRef = useRef<HTMLElement | null>(null);
  const handlePermanentDelete = useDeleteTagConfirmation(
    tag,
    openerElementRef,
    onTagDeletePermanently,
  );

  const entries = useMemo(
    () =>
      buildTagMenuEntries({
        allowEdit: canEdit,
        allowPermanentDelete: Boolean(
          canDeletePermanently && onTagDeletePermanently,
        ),
        i18n,
        onArchive: () => onTagArchive(tag.id),
        onDelete: handlePermanentDelete,
        onEdit: () => setEditorVisible(true),
        onNavigate: jumpToTag ? () => jumpToTag(tag.id) : undefined,
        onRestore: () => onTagRestore?.(tag.id),
        tagArchived: Boolean(tag.archived),
      }),
    [
      canDeletePermanently,
      canEdit,
      handlePermanentDelete,
      i18n,
      jumpToTag,
      onTagArchive,
      onTagDeletePermanently,
      onTagRestore,
      tag.archived,
      tag.id,
    ],
  );

  const menuNodes =
    entries.length > 0
      ? entries.map((entry) => (
          <Fragment key={entry.id}>
            {entry.dividerBefore ? <MenuSeparator /> : null}
            <MenuItem
              onClick={entry.execute}
              prefixIcon={entry.glyph}
              type={entry.destructive ? "danger" : "default"}
            >
              {entry.caption}
            </MenuItem>
          </Fragment>
        ))
      : null;

  return (
    <>
      <Menu
        contentOptions={{ onClick: (event) => event.stopPropagation() }}
        items={menuNodes}
        rootOptions={{
          onOpen: () => {
            if (document.activeElement instanceof HTMLElement) {
              openerElementRef.current = document.activeElement;
            }
          },
        }}
      >
        {children}
      </Menu>
      {editorVisible ? (
        <TagMetadataModal
          colors={colors}
          mode="edit"
          onOpenChange={setEditorVisible}
          onSubmit={(metadata) => onTagUpdate(tag.id, metadata)}
          open={editorVisible}
          returnFocusRef={openerElementRef}
          tag={tag}
        />
      ) : null}
    </>
  );
}
