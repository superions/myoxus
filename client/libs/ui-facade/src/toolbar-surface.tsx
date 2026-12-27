// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  type PropsWithChildren,
  type HTMLAttributes,
  type ButtonHTMLAttributes,
  type CSSProperties,
  type MouseEventHandler,
  type ReactNode,
  forwardRef,
  useCallback,
} from "react";
import {
  Card as MantineCard,
  Group,
  Box,
  Tooltip as MantineTooltip,
  UnstyledButton as MantineUnstyledButton,
} from "@mantine/core";
import { ChevronDownIcon } from "@myoxus/icons/react";
import { joinClassName } from "./helpers/class-name";
import {
  type MyoxusButtonProps,
  type MyoxusIconButtonProps,
  IconButton,
} from "./button";
import { floatingPosition, renderTooltipLabel } from "./helpers/tooltip";
import { useResponsiveSmQuery } from "./responsive";
import { type RoleBoxProps } from "./helpers/ui-role";
import { type MyoxusTextProps, MyoxusText } from "./typography";

export type ToolbarSurfaceProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    compact?: boolean;
    justify?: CSSProperties["justifyContent"];
    placement?: "inline" | "bottom-overlay" | "docked";
    "data-myoxus-ui-role"?: string;
  }
>;

export function ToolbarSurface({
  children,
  className,
  compact = false,
  justify = "flex-end",
  placement = "inline",
  "data-myoxus-ui-role": uiRole = "toolbar-surface",
  ...props
}: ToolbarSurfaceProps) {
  return (
    <MantineCard
      {...props}
      className={joinClassName("myoxus-ui-toolbar-surface", className)}
      data-compact={compact ? "true" : undefined}
      data-placement={placement === "inline" ? undefined : placement}
      data-myoxus-ui-role={uiRole}
      p={placement === "docked" ? undefined : "xs"}
    >
      <Group
        data-myoxus-ui-role="toolbar-surface-content"
        gap={placement === "docked" ? "2xs" : "xs"}
        justify={justify}
        wrap={compact || placement === "docked" ? "nowrap" : "wrap"}
      >
        {children}
      </Group>
    </MantineCard>
  );
}

/**
 * Horizontally scrollable ribbon group for docked authoring toolbars so dense
 * primary commands stay on a single crisp row while right-pinned actions remain
 * permanently visible on narrower desktop viewports.
 */
export function ToolbarScrollGroup({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "toolbar-surface-scroll",
  ...props
}: RoleBoxProps) {
  return (
    <Box
      {...props}
      className={joinClassName("myoxus-ui-toolbar-scroll-group", className)}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

/**
 * Multi-row docked authoring ribbon container (e.g. PowerPoint-style two-row
 * Presentation studio bar) owned by the Facade so rows share unified surface
 * chrome, crisp hairline dividers, and consistent compact controls.
 */
export function ToolbarRibbon({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "toolbar-ribbon",
  ...props
}: RoleBoxProps) {
  return (
    <Box
      {...props}
      className={joinClassName("myoxus-ui-toolbar-ribbon", className)}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

/** One structured horizontal band inside a {@link ToolbarRibbon}. */
export function ToolbarRibbonRow({
  children,
  className,
  band = "primary",
  "data-myoxus-ui-role": uiRole = "toolbar-ribbon-row",
  ...props
}: RoleBoxProps & {
  band?: "primary" | "secondary";
}) {
  return (
    <Group
      {...props}
      className={joinClassName("myoxus-ui-toolbar-ribbon-row", className)}
      data-band={band}
      data-myoxus-ui-role={uiRole}
      align="center"
      gap="2xs"
      justify="space-between"
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

/** Subtle bordered pill cluster inside a ribbon (e.g. Quick Shapes gallery). */
export function ToolbarQuickGroup({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "toolbar-quick-group",
  ...props
}: RoleBoxProps) {
  return (
    <Group
      {...props}
      className={joinClassName("myoxus-ui-toolbar-quick-group", className)}
      data-myoxus-ui-role={uiRole}
      align="center"
      gap={2}
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

export type ToolbarRibbonGroupProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    label: ReactNode;
    "data-myoxus-ui-role"?: string;
  }
>;

/**
 * Product-neutral labeled vertical command group inside a docked
 * {@link ToolbarRibbon}: stacks compact command rows above a muted bottom
 * caption with a subtle full-height right hairline divider (omitted on the
 * last group).
 */
export function ToolbarRibbonGroup({
  children,
  className,
  label,
  "data-myoxus-ui-role": uiRole = "toolbar-ribbon-group",
  ...props
}: ToolbarRibbonGroupProps) {
  return (
    <Box
      {...props}
      className={joinClassName("myoxus-ui-toolbar-ribbon-group", className)}
      data-myoxus-ui-role={uiRole}
    >
      <Box
        className="myoxus-ui-toolbar-ribbon-group-body"
        data-myoxus-ui-role="toolbar-ribbon-group-body"
      >
        {children}
      </Box>
      <Box
        className="myoxus-ui-toolbar-ribbon-group-label"
        data-myoxus-ui-role="toolbar-ribbon-group-label"
      >
        {label}
      </Box>
    </Box>
  );
}

export type ToolbarRibbonSelectProps = Omit<
  ButtonHTMLAttributes<HTMLButtonElement>,
  "children" | "color"
> & {
  children: ReactNode;
  /** Optional fixed inline width (e.g. `"9.75rem"`) so dynamic labels never shift neighboring groups. */
  width?: CSSProperties["width"];
  tooltip?: ReactNode;
  tooltipShortcut?: string[];
  tooltipOptions?: MyoxusButtonProps["tooltipOptions"];
  "data-myoxus-ui-role"?: string;
  "data-testid"?: string;
  [key: `data-${string}`]: unknown;
};

/**
 * Compact framed dropdown trigger for docked {@link ToolbarRibbon} groups.
 * Built directly on Mantine `UnstyledButton` with fixed `24px` height,
 * trailing chevron, and clean ellipsis so consumers never override
 * `MyoxusButton` sizing with `!important` CSS hacks.
 */
export const ToolbarRibbonSelect = forwardRef<
  HTMLButtonElement,
  ToolbarRibbonSelectProps
>(function ToolbarRibbonSelect(
  {
    children,
    className,
    style,
    width,
    tooltip,
    tooltipShortcut,
    tooltipOptions,
    type = "button",
    "data-myoxus-ui-role": uiRole,
    ...props
  },
  ref,
) {
  // Menu clones non-intrinsic targets with a generic fallback role when none
  // was passed explicitly; keep the dedicated ribbon-select role authoritative.
  const resolvedRole =
    uiRole && uiRole !== "button:inline-menu-trigger"
      ? uiRole
      : "toolbar-ribbon-select";
  const button = (
    <MantineUnstyledButton
      {...props}
      ref={ref}
      type={type}
      className={joinClassName("myoxus-ui-toolbar-ribbon-select", className)}
      data-myoxus-ui-role={resolvedRole}
      style={width !== undefined ? { width, ...style } : style}
    >
      <span className="myoxus-ui-toolbar-ribbon-select-label">{children}</span>
      <span
        className="myoxus-ui-toolbar-ribbon-select-chevron"
        aria-hidden="true"
      >
        <ChevronDownIcon />
      </span>
    </MantineUnstyledButton>
  );
  if (!tooltip) return button;
  return (
    <MantineTooltip
      disabled={tooltipOptions?.disabled}
      portalProps={tooltipOptions?.portalProps}
      label={renderTooltipLabel(tooltip, tooltipShortcut)}
      opened={
        typeof tooltipOptions?.opened === "boolean"
          ? tooltipOptions.opened
          : undefined
      }
      position={floatingPosition(tooltipOptions?.side, tooltipOptions?.align)}
    >
      {button}
    </MantineTooltip>
  );
});

export type FloatingActionDockElevation = "none" | "footer" | "banner";

export type FloatingActionDockProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    concealed?: boolean;
    /**
     * Vertical clearance tier above route-bottom chrome:
     * - `"none"`: default corner margin (`--mantine-spacing-lg`)
     * - `"footer"`: clears the single-row document status bar (`WorkbenchRouteFooter`)
     * - `"banner"`: clears taller bottom banners such as the Trash notice bar
     */
    elevation?: FloatingActionDockElevation;
    "data-myoxus-ui-role"?: string;
  }
>;

/**
 * Floating action placement for persistent workspace tools. Product code owns
 * only visibility and domain offsets; facade CSS owns the viewport anchoring,
 * spacing and pointer-event behavior so routes do not grow local dock systems.
 */
export function FloatingActionDock({
  children,
  className,
  concealed = false,
  elevation = "none",
  "data-myoxus-ui-role": uiRole = "floating-action-dock",
  ...props
}: FloatingActionDockProps) {
  return (
    <Box
      {...props}
      component="aside"
      className={joinClassName("myoxus-floating-action-dock", className)}
      data-concealed={concealed ? "true" : undefined}
      data-elevation={elevation}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

export type FloatingActionResponsiveAction = {
  /**
   * Domain action for narrow workspaces. The facade decides when a viewport is
   * narrow by using the shared Mantine breakpoint projection; product code must
   * not import responsive hooks just to pick between action targets.
   */
  narrow: MouseEventHandler<HTMLButtonElement>;
  /**
   * Optional domain action for wide workspaces. It is used only when
   * `preferWide` is true and the shared facade breakpoint is not narrow.
   */
  wide?: MouseEventHandler<HTMLButtonElement>;
  preferWide?: boolean;
};

export type FloatingActionTriggerProps = MyoxusIconButtonProps & {
  concealed?: boolean;
  responsiveAction?: FloatingActionResponsiveAction;
};

/**
 * Tokenized floating action trigger. It deliberately reuses `IconButton` so
 * Mantine ActionIcon remains the interaction primitive while the facade owns
 * elevated chrome, hover overlay and hide/show motion.
 */
export function FloatingActionTrigger({
  className,
  concealed = false,
  onClick,
  responsiveAction,
  size,
  tabIndex,
  variant,
  "aria-disabled": ariaDisabled,
  "data-myoxus-ui-role": uiRole = "button:floating-action-trigger",
  ...props
}: FloatingActionTriggerProps) {
  const narrowViewport = useResponsiveSmQuery(false);
  const handleClick: MouseEventHandler<HTMLButtonElement> = useCallback(
    (event) => {
      if (concealed) return;
      if (!responsiveAction) {
        onClick?.(event);
        return;
      }
      if (responsiveAction.preferWide && !narrowViewport) {
        (responsiveAction.wide ?? responsiveAction.narrow)(event);
        return;
      }
      responsiveAction.narrow(event);
    },
    [concealed, narrowViewport, onClick, responsiveAction],
  );

  return (
    <IconButton
      {...props}
      className={joinClassName("myoxus-floating-action-trigger", className)}
      aria-disabled={concealed ? true : ariaDisabled}
      data-concealed={concealed ? "true" : undefined}
      data-myoxus-ui-role={uiRole}
      onClick={handleClick}
      size={size ?? "extraLarge"}
      tabIndex={concealed ? -1 : tabIndex}
      variant={variant ?? "solid"}
    />
  );
}

export type CanvasOverlayToolbarProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    "data-myoxus-ui-role"?: string;
  }
>;

/**
 * Transparent toolbar chrome for controls rendered above editor/canvas
 * surfaces. The root lets pointer events pass through so canvas selection
 * still works; facade CSS re-enables pointer events for real interactive
 * descendants.
 */
export function CanvasOverlayToolbar({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "canvas-overlay-toolbar",
  ...props
}: CanvasOverlayToolbarProps) {
  return (
    <Group
      {...props}
      className={joinClassName("myoxus-canvas-overlay-toolbar", className)}
      data-myoxus-ui-role={uiRole}
      align="center"
      gap={"var(--mantine-spacing-2xs)"}
      p={"var(--mantine-spacing-xs)"}
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

export function CanvasOverlayTitleSlot({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "canvas-overlay-title-slot",
  ...props
}: CanvasOverlayToolbarProps) {
  return (
    <Group
      {...props}
      className={joinClassName("myoxus-canvas-overlay-title-slot", className)}
      data-myoxus-ui-role={uiRole}
      align="center"
      gap={"var(--mantine-spacing-2xs)"}
      p={"var(--mantine-spacing-2xs)"}
      wrap="nowrap"
    >
      {children}
    </Group>
  );
}

export function CanvasOverlayTitleIcon({
  children,
  className,
  "data-myoxus-ui-role": uiRole = "canvas-overlay-title-icon",
  ...props
}: RoleBoxProps) {
  return (
    <Box
      {...props}
      component="span"
      className={joinClassName("myoxus-canvas-overlay-title-icon", className)}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

export function CanvasOverlayTitleText({
  children,
  className,
  emphasis = "default",
  tone,
  "data-myoxus-ui-role": uiRole = "canvas-overlay-title-text",
  ...props
}: MyoxusTextProps & {
  emphasis?: "default" | "balanced" | "strong";
}) {
  const resolvedTone =
    tone ?? (emphasis === "default" ? "secondary" : "primary");
  return (
    <MyoxusText
      {...props}
      component="span"
      className={joinClassName("myoxus-canvas-overlay-title-text", className)}
      data-emphasis={emphasis === "default" ? undefined : emphasis}
      data-myoxus-ui-role={uiRole}
      fallbackSlot="body-small"
      tone={resolvedTone}
      typographySlot="nav"
    >
      {children}
    </MyoxusText>
  );
}
