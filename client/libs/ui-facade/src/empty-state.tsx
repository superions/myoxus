// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import {
  Box,
  EmptyState as MantineEmptyState,
  type EmptyStateProps as MantineEmptyStateProps,
} from "@mantine/core";
import { type CSSProperties, type ReactNode } from "react";
import { cssVar } from "@myoxus/theme";
import { type RoleBoxProps } from "./helpers/ui-role";

export type EmptyStateProps = RoleBoxProps & {
  title: ReactNode;
  description?: ReactNode;
  cta?: ReactNode;
  /** Optional illustration or rich media node rendered above the copy. */
  media?: ReactNode;
  mediaWidth?: CSSProperties["width"];
  /** Optional icon rendered through Mantine EmptyState.Indicator. */
  icon?: ReactNode;
  align?: MantineEmptyStateProps["align"];
  size?: MantineEmptyStateProps["size"];
  variant?: MantineEmptyStateProps["variant"];
  color?: MantineEmptyStateProps["color"];
  withIndicatorBackground?: MantineEmptyStateProps["withIndicatorBackground"];
  /**
   * Full-page mobile empty states need positional centering. Keep this in the
   * Facade so product code does not rebuild responsive centering CSS.
   */
  absoluteCenter?: boolean;
};

export function EmptyState({
  title,
  description,
  cta,
  media,
  mediaWidth,
  icon,
  align = "center",
  size,
  variant,
  color,
  withIndicatorBackground,
  absoluteCenter = false,
  className,
  style,
  "data-testid": dataTestId,
  "data-myoxus-ui-role": uiRole,
  ...props
}: EmptyStateProps) {
  const illustrated = Boolean(media);
  const resolvedMediaWidth =
    mediaWidth ??
    `min(100%, calc(calc(var(--mantine-spacing-lg) + var(--mantine-spacing-xs)) * 15))`;

  return (
    <MantineEmptyState
      {...props}
      align={align}
      size={size}
      variant={media ? undefined : variant}
      color={color}
      withIndicatorBackground={media ? false : withIndicatorBackground}
      className={className}
      data-testid={dataTestId}
      data-myoxus-ui-role={uiRole ?? "empty-state"}
      w="100%"
      styles={{
        root: {
          ...(absoluteCenter
            ? {
                left: "50%",
                position: "absolute",
                top: "50%",
                transform: "translate(-50%, -50%)",
                width: "100%",
              }
            : null),
          gap: illustrated
            ? "var(--mantine-spacing-lg)"
            : "var(--mantine-spacing-xs)",
          paddingBlock: illustrated
            ? `0 calc(var(--mantine-spacing-2xl) + var(--mantine-spacing-xs))`
            : "var(--mantine-spacing-xl)",
          paddingInline: "var(--mantine-spacing-lg)",
        },
        body: {
          gap: "var(--mantine-spacing-xs)",
          width: "100%",
        },
        title: {
          maxWidth: "28rem",
          width: "100%",
        },
        description: {
          maxWidth: "24rem",
          width: "100%",
        },
        actions: {
          justifyContent: align === "center" ? "center" : undefined,
          marginTop: illustrated ? undefined : "var(--mantine-spacing-xs)",
        },
      }}
      style={style}
    >
      {media ? (
        <MantineEmptyState.Indicator
          data-myoxus-ui-role="empty-state-media"
          style={{ fontSize: "var(--mantine-font-size-body)", width: "100%" }}
        >
          {/* Wrap illustrations in a sized box so Mantine's `> svg { width: 1em }` icon rule never shrinks artwork. */}
          <Box style={{ maxWidth: "100%", width: resolvedMediaWidth }}>
            {media}
          </Box>
        </MantineEmptyState.Indicator>
      ) : icon ? (
        <MantineEmptyState.Indicator data-myoxus-ui-role="empty-state-media">
          {icon}
        </MantineEmptyState.Indicator>
      ) : null}
      {/* Copy slots accept semantic headings and grouped content. */}
      {title != null && title !== false ? (
        <MantineEmptyState.Title data-myoxus-ui-role="empty-state-title">
          {title}
        </MantineEmptyState.Title>
      ) : null}
      {description ? (
        typeof description === "string" || typeof description === "number" ? (
          <MantineEmptyState.Description data-myoxus-ui-role="empty-state-copy">
            {description}
          </MantineEmptyState.Description>
        ) : (
          <Box
            data-myoxus-ui-role="empty-state-copy"
            style={{
              color: cssVar("textSecondaryColor"),
              maxWidth: "24rem",
              width: "100%",
            }}
          >
            {description}
          </Box>
        )
      ) : null}
      {cta ? (
        <MantineEmptyState.Actions data-myoxus-ui-role="empty-state-cta">
          {cta}
        </MantineEmptyState.Actions>
      ) : null}
    </MantineEmptyState>
  );
}
