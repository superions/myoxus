// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { ExplorerIconService } from "@myoxus/core/modules/explorer-icon/services/explorer-icon";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import { extractEmojiIcon } from "@myoxus/core/utils";
import { useI18n } from "@myoxus/i18n";
import {
  CopyIcon,
  ImportIcon,
  LinkIcon,
  MoreHorizontalIcon,
  MoveToIcon,
} from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
  ContextMenu,
  DropIndicator,
  IconAndNameEditorMenu,
  type IconData,
  IconRenderer,
  Menu,
  STRUCTURE_TREE_RENAME_MENU_CONTENT_OPTIONS,
  StructureTreeActionButton,
  StructureTreeActions,
  StructureTreeChildren,
  StructureTreeCollapseButton,
  StructureTreeContent,
  StructureTreeDragPreview,
  StructureTreeDropEffect,
  StructureTreeDropEffectIcon,
  StructureTreeEmptyChild,
  StructureTreeIconSlot,
  StructureTreeLabel,
  StructureTreeLeading,
  StructureTreeLink,
  StructureTreeMain,
  StructureTreeNodeRoot,
  StructureTreeRenameAnchor,
  StructureTreeRoot as StructureTreeRootFrame,
  StructureTreeRow,
  StructureTreeTrigger,
  structureTreeRenameMenuWidth,
} from "@myoxus/ui-facade";
import {
  type ComponentProps,
  Fragment,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  type Ref,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";
import { createPortal } from "react-dom";

import { DocumentHoverPreview } from "../myoxus/reference-link";
import { useTreeNodeDnd } from "./tree-dnd";
import {
  type NodeOperation,
  StructureTreeContext,
  type StructureTreeDropEffectKind,
  type StructureTreeNodeProps,
} from "./tree-model";

const EMPTY_OPS: NodeOperation[] = [];

const DROP_EFFECT_META: Record<
  StructureTreeDropEffectKind,
  {
    icon: () => ReactNode;
    key:
      | "com.myoxus.rootAppSidebar.explorer.drop-effect.copy"
      | "com.myoxus.rootAppSidebar.explorer.drop-effect.move"
      | "com.myoxus.rootAppSidebar.explorer.drop-effect.link"
      | "com.myoxus.folder-drop.drop-effect";
  }
> = {
  copy: {
    icon: () => <CopyIcon />,
    key: "com.myoxus.rootAppSidebar.explorer.drop-effect.copy",
  },
  move: {
    icon: () => <MoveToIcon />,
    key: "com.myoxus.rootAppSidebar.explorer.drop-effect.move",
  },
  link: {
    icon: () => <LinkIcon />,
    key: "com.myoxus.rootAppSidebar.explorer.drop-effect.link",
  },
  import: {
    icon: () => <ImportIcon />,
    key: "com.myoxus.folder-drop.drop-effect",
  },
};

function TreeDropEffectPortal({
  effect,
  position,
}: {
  effect: StructureTreeDropEffectKind;
  position: { clientX: number; clientY: number };
}) {
  const t = useI18n();
  const meta = DROP_EFFECT_META[effect];
  return createPortal(
    <StructureTreeDropEffect x={position.clientX} y={position.clientY}>
      <StructureTreeDropEffectIcon>{meta.icon()}</StructureTreeDropEffectIcon>
      {t[meta.key]()}
    </StructureTreeDropEffect>,
    document.body,
  );
}

interface StructureTreeRootProps {
  readonly children?: ReactNode;
  readonly childrenOperations?: NodeOperation[];
  readonly className?: string;
  readonly density?: ComponentProps<typeof StructureTreeRootFrame>["density"];
  readonly placeholder?: ReactNode;
}

/** Provides root tree context and renders an empty placeholder when childless. */
export function StructureTreeRoot({
  children,
  childrenOperations = EMPTY_OPS,
  density,
  placeholder,
  className,
}: StructureTreeRootProps) {
  const [childCount, setChildCount] = useState(0);
  const ctx = useMemo(
    () => ({
      level: 0,
      operations: childrenOperations,
      registerChild: () => {
        setChildCount((n) => n + 1);
        return () => setChildCount((n) => Math.max(0, n - 1));
      },
    }),
    [childrenOperations],
  );

  return (
    <StructureTreeRootFrame className={className} density={density}>
      {childCount === 0 ? placeholder : null}
      <StructureTreeContext.Provider value={ctx}>
        {children}
      </StructureTreeContext.Provider>
    </StructureTreeRootFrame>
  );
}

function StructureTreeNodeRenameModal({
  customIcon,
  name,
  onIconChange,
  onNameChange,
  onOpenChange,
  renderedIcon,
}: {
  customIcon: IconData | undefined;
  name: string;
  onIconChange: (next?: IconData) => void;
  onNameChange: (nextName: string) => void;
  onOpenChange: (next: boolean) => void;
  renderedIcon: ReactNode;
}) {
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const sidebarWidth = useLiveData(appSidebar?.width$) ?? 260;
  return (
    <IconAndNameEditorMenu
      open
      onOpenChange={onOpenChange}
      width={structureTreeRenameMenuWidth(sidebarWidth)}
      contentOptions={STRUCTURE_TREE_RENAME_MENU_CONTENT_OPTIONS}
      icon={customIcon}
      iconPlaceholder={renderedIcon}
      name={name}
      onIconChange={onIconChange}
      onNameChange={onNameChange}
      inputTestId="rename-modal-input"
    >
      <StructureTreeRenameAnchor />
    </IconAndNameEditorMenu>
  );
}

/**
 * Single generic tree row built on @myoxus/ui-facade primitives. Handles
 * indentation, disclosure, custom/emoji icons, inline rename popover, DnD
 * feedback, and context/overflow menus with stable React keys.
 */
export function StructureTreeNode({
  children,
  icon: Icon,
  name: rawName,
  onClick,
  to,
  active,
  highlighted,
  disabled,
  collapsed = true,
  collapsible = true,
  extractEmojiAsIcon: _extractEmojiAsIcon,
  setCollapsed,
  canDrop,
  canAcceptChildDrop,
  dndData,
  onDrop,
  dropEffect,
  operations = EMPTY_OPS,
  postfix,
  childrenOperations = EMPTY_OPS,
  childrenPlaceholder,
  linkComponent: LinkComponent = WorkbenchLink,
  renameable = false,
  renaming = false,
  onRename,
  setRenaming,
  reorderable = true,
  explorerIconConfig,
  onIconChange,
  onRowClick,
  hoverPreviewDocId,
  ...otherProps
}: StructureTreeNodeProps) {
  const t = useI18n();
  const parentCtx = useContext(StructureTreeContext);
  const [childCount, setChildCount] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const [lastInGroup, setLastInGroup] = useState(false);
  const rootRef = useRef<HTMLDivElement | null>(null);
  const expandTimerRef = useRef<number | null>(null);

  const iconSvc = useServiceOptional(ExplorerIconService);

  const explorerIconWhere = explorerIconConfig?.where;
  const explorerIconId = explorerIconConfig?.id;
  const customIcon = useLiveData(
    useMemo(
      () =>
        explorerIconWhere && explorerIconId && iconSvc
          ? iconSvc.icon$(explorerIconWhere, explorerIconId)
          : undefined,
      [explorerIconWhere, explorerIconId, iconSvc],
    ),
  )?.icon;

  useEffect(() => parentCtx.registerChild(), [parentCtx]);

  useEffect(() => {
    const node = rootRef.current;
    const parent = node?.parentElement;
    if (!node || !parent) return;
    const sync = () => {
      setLastInGroup(parent.lastElementChild === node);
    };
    sync();
    const observer = new MutationObserver(sync);
    observer.observe(parent, { childList: true });
    return () => observer.disconnect();
  }, []);

  const cancelExpand = useCallback(() => {
    if (expandTimerRef.current !== null) {
      window.clearTimeout(expandTimerRef.current);
      expandTimerRef.current = null;
    }
  }, []);

  useEffect(() => cancelExpand, [cancelExpand]);

  const scheduleExpand = useCallback(() => {
    if (
      !collapsible ||
      !collapsed ||
      !setCollapsed ||
      expandTimerRef.current !== null
    )
      return;
    expandTimerRef.current = window.setTimeout(() => {
      expandTimerRef.current = null;
      setCollapsed(false);
    }, 650);
  }, [collapsed, collapsible, setCollapsed]);

  const dnd = useTreeNodeDnd({
    dndData,
    level: parentCtx.level,
    collapsible,
    collapsed,
    lastInGroup,
    canAcceptChildDrop,
    reorderable,
    canDrop,
    onDrop,
    onExpandOnHover: scheduleExpand,
    onCancelExpandOnHover: cancelExpand,
  });

  useEffect(() => {
    if (
      dnd.isDraggedOver &&
      !dnd.isSelfHover &&
      dnd.treeInstruction?.type === "make-child" &&
      collapsible &&
      collapsed
    ) {
      scheduleExpand();
    } else {
      cancelExpand();
    }
  }, [
    cancelExpand,
    collapsed,
    collapsible,
    dnd.isDraggedOver,
    dnd.isSelfHover,
    dnd.treeInstruction?.type,
    scheduleExpand,
  ]);

  const { emoji, rest } = useMemo(
    () =>
      _extractEmojiAsIcon && rawName
        ? extractEmojiIcon(rawName)
        : { emoji: undefined, rest: rawName ?? "" },
    [_extractEmojiAsIcon, rawName],
  );

  const displayName = emoji ? rest : (rawName ?? "");
  const mergedOps = useMemo(
    () =>
      [...parentCtx.operations, ...operations].sort(
        (a, b) => a.index - b.index,
      ),
    [operations, parentCtx.operations],
  );
  const inlineOps = useMemo(
    () => mergedOps.filter((op) => op.inline),
    [mergedOps],
  );
  const menuOps = useMemo(
    () => mergedOps.filter((op) => !op.inline),
    [mergedOps],
  );

  const childCtx = useMemo(
    () => ({
      level: parentCtx.level + 1,
      operations: childrenOperations,
      registerChild: () => {
        setChildCount((n) => n + 1);
        return () => setChildCount((n) => Math.max(0, n - 1));
      },
    }),
    [childrenOperations, parentCtx.level],
  );

  const handleIconUpdate = useCallback(
    (next?: IconData) => {
      if (onIconChange) return onIconChange(next);
      if (explorerIconConfig && iconSvc) {
        iconSvc.setIcon({
          where: explorerIconConfig.where,
          id: explorerIconConfig.id,
          icon: next,
        });
      }
    },
    [explorerIconConfig, iconSvc, onIconChange],
  );

  const clickForCollapse = !onClick && !to && !disabled && collapsible;

  const handleRowActivate = useCallback(
    (ev: MouseEvent<HTMLElement>) => {
      onRowClick?.(ev);
      if (ev.defaultPrevented) return;
      if ((ev.target as HTMLElement | null)?.closest("a, button, input"))
        return;
      if (onClick) {
        onClick();
      } else if (clickForCollapse) {
        setCollapsed?.(!collapsed);
      }
    },
    [clickForCollapse, collapsed, onClick, onRowClick, setCollapsed],
  );

  const handleRowKeyDown = useCallback(
    (ev: KeyboardEvent<HTMLElement>) => {
      if (disabled) return;
      if (ev.key !== "Enter" && ev.key !== " ") return;
      const target = ev.target as HTMLElement | null;
      if (
        target &&
        target !== ev.currentTarget &&
        target.closest("a, button, input")
      )
        return;
      ev.preventDefault();
      if (onClick) {
        onClick();
      } else if (collapsible) {
        setCollapsed?.(!collapsed);
      }
    },
    [collapsed, collapsible, disabled, onClick, setCollapsed],
  );

  const {
    dragRef,
    dropTargetRef,
    dragging,
    CustomDragPreview,
    isDraggedOver,
    isSelfHover,
    draggedOverSource,
    draggedOverPosition,
    treeInstruction,
  } = dnd;

  const renderedIcon = customIcon ? (
    <IconRenderer data={customIcon} />
  ) : emoji ? (
    <span aria-hidden="true">{emoji}</span>
  ) : Icon ? (
    <Icon
      draggedOver={isDraggedOver && !isSelfHover}
      treeInstruction={treeInstruction}
      collapsed={collapsed}
    />
  ) : null;

  const menuItems = useMemo(
    () =>
      menuOps.map((op, position) => (
        <Fragment key={`menu-${op.index}-${position}`}>{op.view}</Fragment>
      )),
    [menuOps],
  );

  const hasActions =
    inlineOps.length > 0 || menuOps.length > 0 || Boolean(postfix);
  const alwaysShowRight =
    menuOpen || inlineOps.some((op) => op.alwaysVisible) || Boolean(postfix);

  const rightSection = hasActions ? (
    <StructureTreeActions>
      {postfix}
      {inlineOps.map((op, position) => (
        <Fragment key={`inline-${op.index}-${position}`}>{op.view}</Fragment>
      ))}
      {menuOps.length > 0 ? (
        <Menu
          rootOptions={{ open: menuOpen, onOpenChange: setMenuOpen }}
          items={menuItems}
        >
          <StructureTreeActionButton
            aria-label={t["com.myoxus.common.more-actions"]()}
            data-testid="structure-tree-node-operation-button"
            onClick={(event) => {
              event.preventDefault();
              event.stopPropagation();
            }}
          >
            <MoreHorizontalIcon />
          </StructureTreeActionButton>
        </Menu>
      ) : null}
    </StructureTreeActions>
  ) : undefined;

  const collapseControl = collapsible ? (
    <StructureTreeCollapseButton
      aria-expanded={!collapsed}
      aria-label={collapsed ? t["Expand"]() : t["Collapse"]()}
      collapsed={collapsed}
      collapsible
      disabled={disabled}
      data-testid="structure-tree-collapsed-button"
      onClick={(event) => {
        event.preventDefault();
        event.stopPropagation();
        setCollapsed?.(!collapsed);
      }}
    />
  ) : null;

  const primaryLabel = to ? (
    <StructureTreeLink component={LinkComponent} to={to} draggable={false}>
      <StructureTreeLabel>{displayName}</StructureTreeLabel>
    </StructureTreeLink>
  ) : (
    <StructureTreeTrigger
      aria-expanded={clickForCollapse ? !collapsed : undefined}
      disabled={disabled}
      onKeyDown={handleRowKeyDown}
    >
      <StructureTreeLabel>{displayName}</StructureTreeLabel>
    </StructureTreeTrigger>
  );

  const rowElement = (
    <StructureTreeRow
      ref={(el) => {
        dragRef.current = el;
      }}
      active={active}
      highlighted={highlighted}
      disabled={disabled}
      collapsible={collapsible}
      dragging={dragging}
      onClick={to ? undefined : handleRowActivate}
      leftSection={
        <StructureTreeLeading
          alignDisclosure={parentCtx.level > 0}
          disclosure={collapseControl}
        >
          {renderedIcon ? (
            <StructureTreeIconSlot>{renderedIcon}</StructureTreeIconSlot>
          ) : null}
        </StructureTreeLeading>
      }
      label={<StructureTreeMain>{primaryLabel}</StructureTreeMain>}
      rightSection={rightSection}
      rightSectionAlwaysVisible={alwaysShowRight}
    />
  );

  const previewWrappedRow = hoverPreviewDocId ? (
    <DocumentHoverPreview
      pageId={hoverPreviewDocId}
      position="right"
      openDelay={450}
      closeDelay={100}
      disabled={dragging || menuOpen || renaming}
    >
      {rowElement}
    </DocumentHoverPreview>
  ) : (
    rowElement
  );

  const showDropIndicator =
    Boolean(treeInstruction) &&
    !(treeInstruction?.type !== "reparent" && isSelfHover) &&
    treeInstruction?.type !== "instruction-blocked";

  const activeDropEffect =
    isDraggedOver &&
    !isSelfHover &&
    dropEffect &&
    draggedOverSource &&
    draggedOverPosition
      ? dropEffect({ source: draggedOverSource, treeInstruction })
      : undefined;

  const contentElement = (
    <StructureTreeContent
      ref={dropTargetRef as Ref<HTMLDivElement>}
      level={parentCtx.level}
      open={collapsible ? !collapsed : undefined}
      selfDraggedOver={isSelfHover}
      treeInstruction={treeInstruction}
    >
      {previewWrappedRow}
      {renameable && renaming ? (
        <StructureTreeNodeRenameModal
          customIcon={customIcon ?? undefined}
          name={rawName ?? ""}
          onIconChange={handleIconUpdate}
          onNameChange={(nextName) => onRename?.(nextName)}
          onOpenChange={(next) => setRenaming?.(next)}
          renderedIcon={renderedIcon}
        />
      ) : null}
      {showDropIndicator && treeInstruction ? (
        <DropIndicator instruction={treeInstruction} />
      ) : null}
      {activeDropEffect && draggedOverPosition ? (
        <TreeDropEffectPortal
          effect={activeDropEffect}
          position={draggedOverPosition}
        />
      ) : null}
    </StructureTreeContent>
  );

  return (
    <StructureTreeNodeRoot
      ref={rootRef}
      {...otherProps}
      level={parentCtx.level}
      open={collapsible ? !collapsed : undefined}
    >
      {menuOps.length > 0 ? (
        <ContextMenu asChild items={menuItems}>
          {contentElement}
        </ContextMenu>
      ) : (
        contentElement
      )}

      {collapsible || !collapsed ? (
        <StructureTreeChildren hidden={dragging || collapsed}>
          <StructureTreeContext.Provider value={childCtx}>
            {!collapsed ? children : null}
            {!collapsed && childCount === 0 && childrenPlaceholder ? (
              <StructureTreeContent level={childCtx.level}>
                <StructureTreeEmptyChild>
                  {childrenPlaceholder}
                </StructureTreeEmptyChild>
              </StructureTreeContent>
            ) : null}
          </StructureTreeContext.Provider>
        </StructureTreeChildren>
      ) : null}

      <CustomDragPreview>
        <StructureTreeDragPreview>{rowElement}</StructureTreeDragPreview>
      </CustomDragPreview>
    </StructureTreeNodeRoot>
  );
}
