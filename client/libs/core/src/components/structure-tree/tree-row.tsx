// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { AppSidebarService } from "@myoxus/core/modules/app-sidebar";
import { ExplorerIconService } from "@myoxus/core/modules/explorer-icon/services/explorer-icon";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import { extractEmojiIcon } from "@myoxus/core/utils";
import { MoreHorizontalIcon } from "@myoxus/icons/react";
import { useLiveData, useServiceOptional } from "@myoxus/infra";
import {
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
  structureTreeRenameMenuWidth,
} from "@myoxus/ui-facade";
import {
  Fragment,
  type KeyboardEvent,
  type MouseEvent,
  type ReactNode,
  useCallback,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from "react";

import { useTreeNodeDnd } from "./tree-dnd";
import {
  type NodeOperation,
  StructureTreeContext,
  type StructureTreeNodeProps,
} from "./tree-model";

const EMPTY_OPS: NodeOperation[] = [];

/** Provides root tree context and renders an empty placeholder when childless. */
export function StructureTreeRoot({
  children,
  childrenOperations = EMPTY_OPS,
  placeholder,
  className,
}: {
  children?: ReactNode;
  childrenOperations?: NodeOperation[];
  className?: string;
  placeholder?: ReactNode;
}) {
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
    <StructureTreeRootFrame className={className}>
      {childCount === 0 ? placeholder : null}
      <StructureTreeContext.Provider value={ctx}>
        {children}
      </StructureTreeContext.Provider>
    </StructureTreeRootFrame>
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
  disabled,
  collapsed = true,
  collapsible = true,
  extractEmojiAsIcon: _extractEmojiAsIcon,
  setCollapsed,
  canDrop,
  dndData,
  onDrop,
  dropEffect: _dropEffect,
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
  ...otherProps
}: StructureTreeNodeProps) {
  const parentCtx = useContext(StructureTreeContext);
  const [childCount, setChildCount] = useState(0);
  const [menuOpen, setMenuOpen] = useState(false);
  const expandTimerRef = useRef<number | null>(null);

  const explorerIconService = useServiceOptional(ExplorerIconService);
  const appSidebar = useServiceOptional(AppSidebarService)?.sidebar;
  const sidebarWidth = useLiveData(appSidebar?.width$) ?? 260;

  const customIconEntry = useLiveData(
    useMemo(
      () =>
        explorerIconConfig && explorerIconService
          ? explorerIconService.icon$(
              explorerIconConfig.where,
              explorerIconConfig.id,
            )
          : undefined,
      [explorerIconConfig, explorerIconService],
    ),
  );
  const customIcon = customIconEntry?.icon;

  useEffect(() => parentCtx.registerChild(), [parentCtx]);

  useEffect(
    () => () => {
      if (expandTimerRef.current !== null) {
        window.clearTimeout(expandTimerRef.current);
      }
    },
    [],
  );

  const scheduleExpand = useCallback(() => {
    if (!collapsible || !collapsed || !setCollapsed) return;
    if (expandTimerRef.current !== null) return;
    expandTimerRef.current = window.setTimeout(() => {
      expandTimerRef.current = null;
      setCollapsed(false);
    }, 650);
  }, [collapsed, collapsible, setCollapsed]);

  const {
    dragRef,
    dropTargetRef,
    dragging,
    CustomDragPreview,
    isDraggedOver,
    treeInstruction,
  } = useTreeNodeDnd({
    dndData,
    level: parentCtx.level,
    collapsible,
    collapsed,
    reorderable,
    canDrop,
    onDrop,
    onExpandOnHover: scheduleExpand,
  });

  const { emoji, rest } = useMemo(() => {
    if (!_extractEmojiAsIcon || !rawName) {
      return { emoji: undefined, rest: rawName ?? "" };
    }
    return extractEmojiIcon(rawName);
  }, [_extractEmojiAsIcon, rawName]);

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
      if (onIconChange) {
        onIconChange(next);
        return;
      }
      if (explorerIconConfig && explorerIconService) {
        explorerIconService.setIcon({
          where: explorerIconConfig.where,
          id: explorerIconConfig.id,
          icon: next,
        });
      }
    },
    [explorerIconConfig, explorerIconService, onIconChange],
  );

  const handleRowActivate = useCallback(
    (event: MouseEvent<HTMLElement>) => {
      onRowClick?.(event);
      if (event.defaultPrevented) return;
      const target = event.target as HTMLElement | null;
      if (target?.closest("a, button, input")) return;
      onClick?.();
    },
    [onClick, onRowClick],
  );

  const handleRowKeyDown = useCallback(
    (event: KeyboardEvent<HTMLElement>) => {
      if (event.key !== "Enter") return;
      const target = event.target as HTMLElement | null;
      if (
        target &&
        target !== event.currentTarget &&
        target.closest("a, button, input")
      ) {
        return;
      }
      onClick?.();
    },
    [onClick],
  );

  const renderedIcon = customIcon ? (
    <IconRenderer data={customIcon} />
  ) : emoji ? (
    <span aria-hidden="true">{emoji}</span>
  ) : Icon ? (
    <Icon
      draggedOver={isDraggedOver}
      treeInstruction={treeInstruction}
      collapsed={collapsed}
    />
  ) : null;

  const hasActions =
    inlineOps.length > 0 || menuOps.length > 0 || Boolean(postfix);
  const alwaysShowRight =
    menuOpen || inlineOps.some((op) => op.alwaysVisible) || Boolean(postfix);

  const rightSection = hasActions ? (
    <StructureTreeActions>
      {postfix}
      {inlineOps.map((op) => (
        <Fragment key={`inline-${op.index}`}>{op.view}</Fragment>
      ))}
      {menuOps.length > 0 ? (
        <Menu
          rootOptions={{ open: menuOpen, onOpenChange: setMenuOpen }}
          items={
            <>
              {menuOps.map((op) => (
                <Fragment key={`menu-${op.index}`}>{op.view}</Fragment>
              ))}
            </>
          }
        >
          <StructureTreeActionButton
            data-testid="structure-tree-node-operation-button"
            onClick={(event) => event.stopPropagation()}
          >
            <MoreHorizontalIcon />
          </StructureTreeActionButton>
        </Menu>
      ) : null}
    </StructureTreeActions>
  ) : undefined;

  const rowElement = (
    <StructureTreeRow
      ref={(el) => {
        dragRef.current = el;
        dropTargetRef.current = el;
      }}
      role="treeitem"
      aria-expanded={collapsible ? !collapsed : undefined}
      tabIndex={disabled ? -1 : 0}
      active={active}
      disabled={disabled}
      collapsible={collapsible}
      dragging={dragging}
      onClick={to ? undefined : handleRowActivate}
      onKeyDown={to ? undefined : handleRowKeyDown}
      leftSection={
        <StructureTreeLeading>
          {collapsible ? (
            <StructureTreeCollapseButton
              collapsed={collapsed}
              data-testid="structure-tree-collapsed-button"
              onClick={(event) => {
                event.preventDefault();
                event.stopPropagation();
                setCollapsed?.(!collapsed);
              }}
            />
          ) : null}
          {renderedIcon ? (
            <StructureTreeIconSlot>{renderedIcon}</StructureTreeIconSlot>
          ) : null}
        </StructureTreeLeading>
      }
      label={
        <StructureTreeMain>
          <StructureTreeLabel>{displayName}</StructureTreeLabel>
        </StructureTreeMain>
      }
      rightSection={rightSection}
      rightSectionAlwaysVisible={alwaysShowRight}
    />
  );

  const linkedOrPlainRow = to ? (
    <StructureTreeLink component={LinkComponent} to={to} draggable={false}>
      {rowElement}
    </StructureTreeLink>
  ) : (
    rowElement
  );

  return (
    <StructureTreeNodeRoot
      {...otherProps}
      level={parentCtx.level}
      open={collapsible ? !collapsed : undefined}
    >
      <StructureTreeContent
        level={parentCtx.level}
        open={collapsible ? !collapsed : undefined}
        selfDraggedOver={
          isDraggedOver && treeInstruction?.type === "make-child"
        }
        treeInstruction={treeInstruction}
      >
        {linkedOrPlainRow}
        {renameable ? (
          <IconAndNameEditorMenu
            open={renaming}
            onOpenChange={(next) => setRenaming?.(next)}
            width={structureTreeRenameMenuWidth(sidebarWidth)}
            contentOptions={STRUCTURE_TREE_RENAME_MENU_CONTENT_OPTIONS}
            icon={customIcon ?? undefined}
            iconPlaceholder={renderedIcon}
            name={rawName ?? ""}
            onIconChange={handleIconUpdate}
            onNameChange={(nextName) => onRename?.(nextName)}
            inputTestId="rename-modal-input"
          >
            <StructureTreeRenameAnchor />
          </IconAndNameEditorMenu>
        ) : null}
      </StructureTreeContent>

      {collapsible ? (
        <StructureTreeChildren hidden={collapsed}>
          <StructureTreeContext.Provider value={childCtx}>
            {!collapsed ? children : null}
            {!collapsed && childCount === 0 && childrenPlaceholder ? (
              <StructureTreeEmptyChild>
                {childrenPlaceholder}
              </StructureTreeEmptyChild>
            ) : null}
          </StructureTreeContext.Provider>
        </StructureTreeChildren>
      ) : null}

      <CustomDragPreview>
        <StructureTreeDragPreview>
          {renderedIcon}
          <span>{displayName}</span>
        </StructureTreeDragPreview>
      </CustomDragPreview>
    </StructureTreeNodeRoot>
  );
}
