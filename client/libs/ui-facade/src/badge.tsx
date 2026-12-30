// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  forwardRef,
  type ReactNode,
  type CSSProperties,
  type PropsWithChildren,
  type HTMLAttributes,
  type ComponentProps,
} from "react";
import { type RoleBoxProps } from "./helpers/ui-role";
import { joinClassName } from "./helpers/class-name";
import { type TagColorRole, tagColorRoleBackground } from "./color-swatch";
import { cssVar } from "@myoxus/theme";
import {
  Badge as MantineBadge,
  Box,
  Indicator as MantineIndicator,
  Group,
  ActionIcon,
  Text,
  UnstyledButton,
} from "@mantine/core";
import { CloseIcon } from "@myoxus/icons/react";

type BadgeTone = "neutral" | "success" | "warning" | "error" | "info";

export const Badge = forwardRef<
  HTMLDivElement | HTMLButtonElement,
  RoleBoxProps & {
    /** Native button semantics preserve badge appearance for interactive triggers. */
    component?: "div" | "button";
    type?: "button";
    disabled?: boolean;
    "aria-disabled"?: HTMLAttributes<HTMLElement>["aria-disabled"];
    "aria-busy"?: HTMLAttributes<HTMLElement>["aria-busy"];
    title?: string;
    tone?: BadgeTone;
    tagColorRole?: TagColorRole;
    surface?: "default" | "floating";
    prefix?: ReactNode;
    suffix?: ReactNode;
    truncate?: boolean;
    fixed?: boolean;
  }
>(function Badge(
  {
    children,
    component = "div",
    disabled,
    prefix,
    suffix,
    tone = "neutral",
    tagColorRole,
    surface = "default",
    truncate = false,
    fixed = false,
    className,
    style,
    "data-testid": dataTestId,
    "data-myoxus-ui-role": dataMyoxusUiRole,
    "aria-label": ariaLabel,
    "aria-disabled": ariaDisabled,
    "aria-busy": ariaBusy,
    ...dataAttributes
  },
  ref,
) {
  // Badge tones are semantic status roles, not Mantine palette names. Domain
  // code must never choose colors such as "green" or "yellow" directly.
  const isFloating = surface === "floating";
  const isButton = component === "button";
  const backgroundByTone = {
    neutral: cssVar("backgroundSecondaryColor"),
    success: cssVar("backgroundSuccessColor"),
    warning: cssVar("backgroundWarningColor"),
    error: cssVar("backgroundErrorColor"),
    info: cssVar("backgroundProcessingColor"),
  } as const;
  // Status hue is carried by the badge paper. Foreground text stays on
  // the global primary text role because several preset papers are intentionally
  // soft and their matching "deep" status hues are below the WCAG contrast gate.
  const badgeTextColor = cssVar("textPrimaryColor");
  return (
    <MantineBadge
      {...dataAttributes}
      component={component}
      disabled={isButton ? disabled : undefined}
      ref={ref as never}
      className={
        isButton ? joinClassName("mantine-focus-auto", className) : className
      }
      variant="light"
      leftSection={prefix}
      rightSection={suffix}
      style={{
        backgroundColor: isFloating
          ? `color-mix(in srgb, ${cssVar("backgroundSecondaryColor")} 72%, transparent)`
          : tagColorRole
            ? tagColorRoleBackground(tagColorRole)
            : backgroundByTone[tone],
        boxShadow: isFloating
          ? `var(--myoxus-ui-card-shadow, var(--mantine-shadow-lg))`
          : undefined,
        color: badgeTextColor,
        cursor: isButton ? (disabled ? "not-allowed" : "pointer") : undefined,
        opacity: isButton && disabled ? 0.6 : undefined,
        flexShrink: fixed ? 0 : truncate ? 1 : undefined,
        maxWidth: truncate ? "100%" : "none",
        minWidth: truncate ? 0 : undefined,
        overflow: truncate ? "hidden" : "visible",
        textTransform: "none",
        ...style,
      }}
      styles={{
        label: {
          maxWidth: truncate ? "100%" : undefined,
          minWidth: truncate ? 0 : undefined,
          overflow: truncate ? "hidden" : "visible",
          textOverflow: truncate ? "ellipsis" : "clip",
          whiteSpace: "nowrap",
          width: truncate ? "100%" : undefined,
        },
      }}
      data-testid={dataTestId}
      aria-label={ariaLabel}
      aria-disabled={ariaDisabled ?? (isButton && disabled ? true : undefined)}
      aria-busy={ariaBusy}
      data-myoxus-ui-role={
        dataMyoxusUiRole ??
        (tagColorRole ? `badge:${tagColorRole}` : `badge:${tone}`)
      }
    >
      {children}
    </MantineBadge>
  );
});

export function CountBadge({
  label,
  count,
  tone = "neutral",
  className,
  style,
  "data-testid": dataTestId,
}: {
  label: ReactNode;
  count: number | string;
  tone?: BadgeTone;
  className?: string;
  style?: CSSProperties;
  "data-testid"?: string;
}) {
  const plainLabel = typeof label === "string" ? label : undefined;
  const accessibleLabel = plainLabel ? `${plainLabel}: ${count}` : undefined;

  return (
    <Badge
      tone={tone}
      className={className}
      style={style}
      data-testid={dataTestId}
      aria-label={accessibleLabel}
    >
      <Box
        component="span"
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: "var(--mantine-spacing-xs)",
          minWidth: 0,
        }}
        data-myoxus-ui-role="count-badge-content"
      >
        <Box component="span" data-myoxus-ui-role="count-badge-label">
          {label}{" "}
        </Box>
        <Box
          component="strong"
          style={{ fontVariantNumeric: "tabular-nums" }}
          data-myoxus-ui-role="count-badge-value"
        >
          {count}
        </Box>
      </Box>
    </Badge>
  );
}

export type CountIndicatorProps = PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    count?: number;
    max?: number;
    showZero?: boolean;
    disabled?: boolean;
    /** Block layout fills the parent track (e.g. Kanban cards) instead of shrinking inline-block. */
    block?: boolean;
    "data-myoxus-ui-role"?: string;
  }
>;

export const CountIndicator = forwardRef<HTMLDivElement, CountIndicatorProps>(
  function CountIndicator(
    {
      children,
      count = 0,
      max = 99,
      showZero = false,
      disabled,
      block = false,
      style,
      "data-myoxus-ui-role": uiRole = "count-indicator",
      ...props
    },
    ref,
  ) {
    const hidden = disabled || (!showZero && count <= 0);

    return (
      <MantineIndicator
        {...props}
        ref={ref}
        inline={!block}
        disabled={hidden}
        label={count}
        maxValue={max}
        offset={5}
        position="top-end"
        size="calc(var(--mantine-spacing-md) + var(--mantine-spacing-2xs))"
        color="var(--myoxus-sem-button-primary-bg, var(--myoxus-primary-color))"
        radius={"var(--mantine-radius-xl)"}
        styles={{
          indicator: {
            color:
              "var(--myoxus-sem-button-primary-fg, var(--myoxus-pure-white))",
            fontSize: "0.6875rem",
            fontVariantNumeric: "tabular-nums",
            lineHeight: 1,
            minWidth:
              "calc(var(--mantine-spacing-md) + var(--mantine-spacing-2xs))",
            paddingInline: "var(--mantine-spacing-2xs)",
          },
        }}
        style={style}
        data-myoxus-ui-role={uiRole}
      >
        {children}
      </MantineIndicator>
    );
  },
);

type BadgeListMaxHeight = "compact" | "default" | CSSProperties["maxHeight"];

function badgeListMaxHeight(maxHeight: BadgeListMaxHeight | undefined) {
  if (!maxHeight) return undefined;
  if (maxHeight === "compact") {
    return `calc(calc(var(--mantine-spacing-xl) + var(--mantine-spacing-xs) + var(--mantine-spacing-2xs)) * 2 + var(--mantine-spacing-xs))`;
  }
  if (maxHeight === "default")
    return "calc(calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-sm)) * 13)";
  return maxHeight;
}

export function BadgeList({
  children,
  "data-myoxus-ui-role": uiRole = "badge-list",
  gap = "var(--mantine-spacing-2xs)",
  grow = false,
  justify,
  maxHeight,
  maxWidth,
  scrollable = false,
  style,
  wrap = "wrap",
  ...props
}: PropsWithChildren<
  HTMLAttributes<HTMLUListElement> & {
    gap?: CSSProperties["gap"];
    grow?: boolean;
    justify?: ComponentProps<typeof Group>["justify"];
    maxHeight?: BadgeListMaxHeight;
    maxWidth?: CSSProperties["maxWidth"];
    scrollable?: boolean;
    wrap?: "wrap" | "nowrap";
    "data-myoxus-ui-role"?: string;
  }
>) {
  const resolvedMaxHeight = badgeListMaxHeight(maxHeight);
  const groupProps = props as ComponentProps<typeof Group>;
  const isNowrap = wrap === "nowrap";
  return (
    <Group
      component="ul"
      {...groupProps}
      align="center"
      gap={gap}
      justify={justify}
      wrap={wrap}
      data-scrollable={scrollable ? "true" : undefined}
      style={{
        flex: grow ? "1 1 auto" : isNowrap ? "0 1 auto" : undefined,
        maxHeight: resolvedMaxHeight,
        maxWidth: maxWidth ?? (isNowrap ? "100%" : undefined),
        minWidth: grow || scrollable || isNowrap ? 0 : undefined,
        overflow: isNowrap ? "hidden" : undefined,
        overflowY: scrollable ? "auto" : undefined,
        padding: 0,
        margin: 0,
        listStyle: "none",
        ...style,
      }}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Group>
  );
}

export function BadgeListItem({
  children,
  fixed = false,
  grow = false,
  maxWidth,
  shrinkable = false,
  "data-myoxus-ui-role": uiRole = "badge-list-item",
  style,
  ...props
}: PropsWithChildren<
  HTMLAttributes<HTMLLIElement> & {
    "data-myoxus-ui-role"?: string;
    fixed?: boolean;
    grow?: boolean;
    maxWidth?: CSSProperties["maxWidth"];
    shrinkable?: boolean;
  }
>) {
  return (
    <Box
      component="li"
      {...props}
      style={{
        display: "flex",
        flex: grow
          ? "1 1 auto"
          : fixed
            ? "0 0 auto"
            : shrinkable
              ? "0 1 auto"
              : undefined,
        maxWidth: maxWidth ?? "100%",
        minWidth: 0,
        ...style,
      }}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

export const RemovableBadge = forwardRef<
  HTMLDivElement,
  RoleBoxProps & {
    tone?: BadgeTone;
    tagColorRole?: TagColorRole;
    prefix?: ReactNode;
    selected?: boolean;
    style?: CSSProperties;
    removeLabel?: string;
    onRemove?: () => void;
    /** Optional interactive trigger for the label slot (e.g. expandable preview). */
    onActivate?: () => void;
    activateLabel?: string;
    expanded?: boolean;
    "data-testid"?: string;
  }
>(function RemovableBadge(
  {
    children,
    tone = "neutral",
    tagColorRole,
    prefix,
    selected = false,
    style,
    removeLabel,
    onRemove,
    onActivate,
    activateLabel,
    expanded,
    "data-testid": dataTestId,
    ...dataAttributes
  },
  ref,
) {
  // Removable chips appear in several admin/web forms. The visual badge and
  // close affordance live together here so routes do not hand-build tiny button
  // geometry or icon sizing.
  return (
    <Badge
      {...dataAttributes}
      ref={ref}
      tone={tone}
      tagColorRole={tagColorRole}
      truncate
      data-testid={dataTestId}
      data-selected={selected ? "true" : undefined}
      style={{
        borderColor: selected ? cssVar("primaryColor") : undefined,
        maxWidth: "100%",
        ...style,
      }}
    >
      <Box
        component="span"
        style={{
          display: "inline-flex",
          alignItems: "center",
          gap: "var(--mantine-spacing-2xs)",
          maxWidth: "100%",
          minWidth: 0,
        }}
        data-myoxus-ui-role="removable-badge-content"
      >
        {prefix ? (
          <Box
            component="span"
            style={{ display: "inline-flex", flex: "0 0 auto" }}
            data-myoxus-ui-role="removable-badge-prefix"
          >
            {prefix}
          </Box>
        ) : null}
        {onActivate ? (
          <UnstyledButton
            type="button"
            aria-label={activateLabel}
            aria-expanded={expanded}
            onClick={onActivate}
            style={{
              minWidth: 0,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
              font: "inherit",
              color: "inherit",
              lineHeight: "inherit",
            }}
            data-myoxus-ui-role="removable-badge-label"
          >
            {children}
          </UnstyledButton>
        ) : (
          <Box
            component="span"
            style={{
              minWidth: 0,
              overflow: "hidden",
              textOverflow: "ellipsis",
              whiteSpace: "nowrap",
            }}
            data-myoxus-ui-role="removable-badge-label"
          >
            {children}
          </Box>
        )}
        {onRemove ? (
          <ActionIcon
            type="button"
            aria-label={removeLabel ?? "Remove"}
            variant="transparent"
            size={
              "calc(var(--mantine-spacing-sm) + var(--mantine-spacing-2xs))"
            }
            onClick={(event) => {
              event.stopPropagation();
              onRemove();
            }}
            style={{
              color: "currentColor",
              minWidth:
                "calc(var(--mantine-spacing-sm) + var(--mantine-spacing-2xs))",
            }}
            data-myoxus-ui-role="removable-badge-remove"
          >
            <CloseIcon aria-hidden />
          </ActionIcon>
        ) : null}
      </Box>
    </Badge>
  );
});

export function StatusDot({
  tone = "neutral",
  label,
  className,
  style,
  "data-testid": dataTestId,
  "data-myoxus-ui-role": uiRole,
  "data-admin-tone": adminTone,
  "aria-label": ariaLabel,
}: {
  tone?: "neutral" | "success" | "warning" | "error" | "info";
  label?: ReactNode;
  className?: string;
  style?: CSSProperties;
  "data-testid"?: string;
  "data-myoxus-ui-role"?: string;
  "data-admin-tone"?: string;
  "aria-label"?: string;
}) {
  // The CSS-variable override is intentionally narrow: consumers may project a
  // validated tone, but fallback remains in the global semantic status tokens.
  const fallbackColor =
    tone === "success"
      ? cssVar("successColor")
      : tone === "warning"
        ? cssVar("warningColor")
        : tone === "error"
          ? cssVar("errorColor")
          : tone === "info"
            ? cssVar("processingColor")
            : cssVar("textSecondaryColor");
  const color = `var(--myoxus-ui-status-dot-color, ${fallbackColor})`;
  return (
    <Group
      className={className}
      gap={"var(--mantine-spacing-xs)"}
      wrap="nowrap"
      style={style}
      data-testid={dataTestId}
      data-admin-tone={adminTone}
      aria-label={ariaLabel}
      data-myoxus-ui-role={uiRole ?? `status-dot:${tone}`}
    >
      <Box
        component="span"
        data-myoxus-ui-role="status-dot-indicator"
        data-status-tone={tone}
        style={{
          width: "calc(var(--mantine-spacing-xs) + var(--mantine-spacing-2xs))",
          height:
            "calc(var(--mantine-spacing-xs) + var(--mantine-spacing-2xs))",
          borderRadius: "var(--mantine-radius-xl)",
          background: `var(--myoxus-ui-status-dot-dot-color, ${color})`,
          flex: "0 0 auto",
        }}
      />
      {label ? (
        <Text
          style={{
            color: `var(--myoxus-ui-status-dot-label-color, ${color})`,
          }}
        >
          {label}
        </Text>
      ) : null}
    </Group>
  );
}
