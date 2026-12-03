// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import { useMantineTheme, Group, Stack } from "@mantine/core";
import {
  useResponsiveSmQuery,
  useResponsiveQuery,
  maxWidthQueryForBreakpoint,
} from "./responsive";
import { type HTMLAttributes, Children } from "react";

export type PeekViewModalMode = "fit" | "full" | "max";

export type PeekViewModalResponsiveSize = "compact" | "medium" | "regular";

function usePeekViewModalResponsiveSize(
  mobileEdition = false,
): PeekViewModalResponsiveSize {
  const theme = useMantineTheme();
  const compact = useResponsiveSmQuery(mobileEdition);
  const medium = useResponsiveQuery(
    maxWidthQueryForBreakpoint(theme.breakpoints.md),
  );

  if (compact) return "compact";
  if (medium) return "medium";
  return "regular";
}

export type PeekViewControlsProps = HTMLAttributes<HTMLDivElement>;

export function PeekViewControls({
  children,
  className,
  style,
  ...props
}: PeekViewControlsProps) {
  const responsiveSize = usePeekViewModalResponsiveSize(
    BUILD_CONFIG.isMobileEdition,
  );
  const controls = Children.toArray(children);

  if (responsiveSize === "compact") {
    const [closeAction, ...utilityActions] = controls;

    return (
      <Group
        {...props}
        className={className}
        gap={"var(--mantine-spacing-xs)"}
        justify={utilityActions.length > 0 ? "space-between" : "flex-end"}
        style={style}
        wrap="nowrap"
        data-myoxus-ui-role="peek-view-controls"
      >
        {utilityActions.length > 0 ? (
          <Group gap={"var(--mantine-spacing-xs)"} wrap="nowrap">
            {utilityActions.reverse()}
          </Group>
        ) : null}
        {closeAction}
      </Group>
    );
  }

  return (
    <Stack
      {...props}
      className={className}
      gap={"var(--mantine-spacing-xs)"}
      style={style}
      data-myoxus-ui-role="peek-view-controls"
    >
      {controls}
    </Stack>
  );
}
