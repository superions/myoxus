// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  Button,
  Divider,
  Group,
  IconButtonGroup,
  IconButton,
  ColorSwatch,
  Menu,
  MenuScrollableSection,
  MenuSectionLabel,
  MenuTrigger,
  MenuItem,
  MenuSeparator,
  MenuSub,
  SimpleGrid,
  Tooltip,
  MyoxusText,
} from "@myoxus/ui-facade";
import type { SelectionAction } from "@virgultum/editor/shared/services";
import {
  Fragment,
  forwardRef,
  type ButtonHTMLAttributes,
  type ReactNode,
  type PointerEvent,
} from "react";
import { editorGlyph as selectionGlyph } from "../glyphs";

/** Mouse commands retain the editor caret/dispatcher; keyboard focus stays native. */
export function preserveEditorCommandFocus(event: PointerEvent<HTMLElement>) {
  if (event.button === 0) event.preventDefault();
}

export const ActionButton = forwardRef<
  HTMLButtonElement,
  {
    action: SelectionAction;
    size?: "default" | "large" | "extraLarge";
  } & Omit<ButtonHTMLAttributes<HTMLButtonElement>, "prefix">
>(function ActionButton({ action, size, onClick, ...props }, ref) {
  if (!action.run && !action.control)
    return <MyoxusText>{action.label}</MyoxusText>;
  const icon = selectionGlyph(action.icon);
  const click = (event: React.MouseEvent<HTMLButtonElement>) =>
    onClick
      ? onClick(event)
      : action.run?.(event.currentTarget, event.nativeEvent);
  if (
    icon &&
    !action.showLabel &&
    action.control?.type === "menu" &&
    action.icon !== "ArrowDownSmallIcon"
  )
    return (
      <MenuTrigger
        {...props}
        ref={ref}
        size={size}
        data-testid={action.id}
        aria-label={action.label}
        tooltip={action.label}
        disabled={action.disabled}
        aria-pressed={action.active}
        variant={
          action.variant === "destructive"
            ? "error"
            : action.active
              ? "secondary"
              : "plain"
        }
        prefix={icon}
        onPointerDown={preserveEditorCommandFocus}
        onClick={click}
      />
    );
  return icon && !action.showLabel ? (
    <IconButton
      {...props}
      ref={ref}
      size={size}
      data-testid={action.id}
      aria-label={action.label}
      tooltip={action.label}
      icon={icon}
      variant={
        action.variant === "destructive"
          ? "danger"
          : action.active
            ? "secondary"
            : "plain"
      }
      disabled={action.disabled}
      aria-pressed={action.active}
      onPointerDown={preserveEditorCommandFocus}
      onClick={click}
    />
  ) : (
    <Tooltip content={action.label}>
      <Button
        {...props}
        ref={ref}
        size={size}
        prefix={icon ?? undefined}
        data-testid={action.id}
        disabled={action.disabled}
        aria-pressed={action.active || undefined}
        onPointerDown={preserveEditorCommandFocus}
        onClick={click}
      >
        {action.label}
      </Button>
    </Tooltip>
  );
});

type ActionsProps = {
  actions: SelectionAction[];
  menu?: boolean;
  afterAction?: () => void;
  renderControl: (
    action: SelectionAction,
    menu: boolean,
    afterAction?: () => void,
  ) => ReactNode;
};

function isSwatchGridGroup(action: SelectionAction): boolean {
  return Boolean(
    !action.control &&
    action.actions &&
    action.actions.length >= 4 &&
    action.actions.every(
      (item) => Boolean(item.swatch) && !item.control && !item.actions?.length,
    ),
  );
}

function countFlatMenuVisualRows(items: readonly SelectionAction[]): number {
  let rows = 0;
  for (const item of items) {
    if (item.control?.type === "menu") return -1;
    if (!item.control && item.actions?.length) {
      if (isSwatchGridGroup(item)) {
        rows += Math.ceil(item.actions.length / 2) + (item.label ? 1 : 0);
      } else {
        const nested = countFlatMenuVisualRows(item.actions);
        if (nested < 0) return -1;
        rows += nested + (item.label ? 1 : 0);
      }
    } else {
      rows += 1;
    }
  }
  return rows;
}

export function SelectionActions({
  actions,
  menu = false,
  afterAction,
  renderControl,
}: ActionsProps) {
  const isGroup = (item: SelectionAction | undefined) =>
    Boolean(item && !item.control && item.actions?.length);

  return (
    <>
      {actions.map((action, index) => {
        const groupDivider =
          !menu &&
          index > 0 &&
          (isGroup(action) || isGroup(actions[index - 1])) ? (
            <Divider orientation="vertical" />
          ) : null;
        if (!action.control && action.actions?.length) {
          const ActionsGroup = action.actions.every(
            (item) =>
              item.icon &&
              (!item.control || item.control.type === "menu") &&
              !item.showLabel &&
              !item.actions?.length,
          )
            ? IconButtonGroup
            : Group;
          return (
            <Fragment key={action.id}>
              {menu && index > 0 ? <MenuSeparator /> : groupDivider}
              {menu && action.label ? (
                <MenuSectionLabel>{action.label}</MenuSectionLabel>
              ) : null}
              {menu ? (
                isSwatchGridGroup(action) ? (
                  <SimpleGrid cols={2} spacing="2xs">
                    <SelectionActions
                      actions={action.actions}
                      menu
                      afterAction={afterAction}
                      renderControl={renderControl}
                    />
                  </SimpleGrid>
                ) : (
                  <SelectionActions
                    actions={action.actions}
                    menu
                    afterAction={afterAction}
                    renderControl={renderControl}
                  />
                )
              ) : action.actions.length === 1 ? (
                <SelectionActions
                  actions={action.actions}
                  afterAction={afterAction}
                  renderControl={renderControl}
                />
              ) : (
                <ActionsGroup>
                  <SelectionActions
                    actions={action.actions}
                    afterAction={afterAction}
                    renderControl={renderControl}
                  />
                </ActionsGroup>
              )}
            </Fragment>
          );
        }
        const c = action.control;
        if (c?.type === "menu") {
          const visualRows = countFlatMenuVisualRows(c.items);
          const rawItems = (
            <SelectionActions
              actions={c.items}
              menu
              // A domain menu can own a native range (for example table cells).
              // Its close handler restores that range; generic focus would clear it.
              afterAction={c.onClose ? undefined : afterAction}
              renderControl={renderControl}
            />
          );
          const items =
            visualRows > 12 ? (
              <MenuScrollableSection maxHeight="min(28rem, calc(100dvh - 6rem))">
                {rawItems}
              </MenuScrollableSection>
            ) : (
              rawItems
            );
          const hasNamedChildGroup = c.items.some(
            (item) =>
              !item.control &&
              Boolean(item.actions?.length) &&
              Boolean(item.label),
          );
          return menu ? (
            <MenuSub
              key={action.id}
              triggerOptions={{
                disabled: action.disabled,
                prefix: selectionGlyph(action.icon),
                // Some tool submenus also have a direct parent command.
                onClick: action.run
                  ? (event) =>
                      action.run?.(event.currentTarget, event.nativeEvent)
                  : undefined,
                closeMenuOnClick: Boolean(action.run),
              }}
              subOptions={{
                onOpenChange: (open) => (open ? c.onOpen?.() : c.onClose?.()),
              }}
              items={items}
            >
              {action.label}
            </MenuSub>
          ) : (
            <Fragment key={action.id}>
              {groupDivider}
              <Menu
                noPortal
                rootOptions={{
                  onOpen: c.onOpen,
                  // Restore the editing range after the menu's close commit and
                  // before the next input event, even when frames are throttled.
                  onClose: () =>
                    queueMicrotask(() => (c.onClose ?? afterAction)?.()),
                  returnFocus: !c.onClose && !afterAction,
                  clickOutsideEvents: ["click"],
                }}
                items={
                  <>
                    {!hasNamedChildGroup ? (
                      <MenuSectionLabel>{action.label}</MenuSectionLabel>
                    ) : null}
                    {items}
                  </>
                }
              >
                <ActionButton action={action} />
              </Menu>
            </Fragment>
          );
        }
        if (c)
          return (
            <Fragment key={action.id}>
              {groupDivider}
              {renderControl(action, menu, afterAction)}
            </Fragment>
          );
        return menu ? (
          <MenuItem
            data-testid={action.id}
            key={action.id}
            prefixIcon={
              action.swatch ? (
                <ColorSwatch color={action.swatch} />
              ) : (
                selectionGlyph(action.icon)
              )
            }
            suffix={action.shortcut}
            disabled={action.disabled}
            selected={action.active}
            type={action.variant === "destructive" ? "danger" : undefined}
            onSelect={(event) => {
              action.run?.(event.currentTarget, event.nativeEvent);
              // Retained editor commands may prevent the native event. Their
              // selection handling must not cancel the owning menu's dismissal.
              afterAction?.();
            }}
          >
            {action.label}
          </MenuItem>
        ) : (
          <Fragment key={action.id}>
            {groupDivider}
            <ActionButton action={action} />
          </Fragment>
        );
      })}
    </>
  );
}
