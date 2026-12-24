// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
import { Box, Group } from "@mantine/core";
import {
  type PropsWithChildren,
  type HTMLAttributes,
  type CSSProperties,
  type ReactNode,
} from "react";
import { cssVar } from "@myoxus/theme";
import { Skeleton } from "./feedback";

export function DashboardChartFrame({
  children,
  className,
  style,
  "data-myoxus-ui-role": uiRole = "dashboard-chart-frame",
  ...props
}: PropsWithChildren<
  HTMLAttributes<HTMLDivElement> & {
    "data-myoxus-ui-role"?: string;
  }
>) {
  return (
    <Box
      {...props}
      className={className}
      style={{
        width: "100%",
        height:
          "calc(\n    calc(var(--mantine-spacing-2xl) * 2) + calc(var(--mantine-spacing-2xl) * 2) +\n      calc(var(--mantine-spacing-2xl) * 2) - var(--mantine-spacing-lg)\n  )",
        minHeight:
          "calc(\n    calc(var(--mantine-spacing-2xl) * 2) + calc(var(--mantine-spacing-2xl) * 2) +\n      calc(var(--mantine-spacing-2xl) * 2) - var(--mantine-spacing-lg)\n  )",
        overflow: "visible",
        borderRadius: "var(--mantine-radius-lg)",
        ...style,
      }}
      data-myoxus-ui-role={uiRole}
    >
      {children}
    </Box>
  );
}

export function DashboardChartAxis({
  start,
  end,
  className,
  style,
  "data-myoxus-ui-role": uiRole = "dashboard-chart-axis",
}: {
  start: ReactNode;
  end: ReactNode;
  className?: string;
  style?: CSSProperties;
  "data-myoxus-ui-role"?: string;
}) {
  return (
    <Group
      className={className}
      justify="space-between"
      wrap="nowrap"
      style={{
        color: cssVar("textSecondaryColor"),
        fontVariantNumeric: "tabular-nums",
        ...style,
      }}
      data-myoxus-ui-role={uiRole}
    >
      <span>{start}</span>
      <span>{end}</span>
    </Group>
  );
}

function dashboardToneColor(
  tone: "neutral" | "success" | "warning" | "error" | "info",
) {
  if (tone === "success") return cssVar("successColor");
  if (tone === "warning") return cssVar("warningColor");
  if (tone === "error") return cssVar("errorColor");
  if (tone === "info") return cssVar("processingColor");
  return cssVar("textSecondaryColor");
}

export function DashboardSignalBar({
  value,
  max,
  tone = "neutral",
  "aria-label": ariaLabel,
}: {
  value: number;
  max: number;
  tone?: "neutral" | "success" | "warning" | "error" | "info";
  "aria-label"?: string;
}) {
  const safeValue = Number.isFinite(value) ? Math.max(0, value) : 0;
  const safeMax = Number.isFinite(max) ? Math.max(0, max) : 0;
  const pct =
    safeMax > 0 ? Math.min(100, Math.max(0, (safeValue / safeMax) * 100)) : 0;
  const fillWidth =
    pct <= 0
      ? "0%"
      : pct >= 100
        ? "100%"
        : `max(${pct}%, var(--mantine-spacing-xs))`;

  return (
    <Box
      role="progressbar"
      aria-label={ariaLabel}
      aria-valuemin={0}
      aria-valuemax={safeMax}
      aria-valuenow={safeMax > 0 ? Math.min(safeMax, safeValue) : 0}
      style={{
        width: "100%",
        height: "calc(var(--mantine-spacing-sm) + var(--mantine-spacing-2xs))",
        overflow: "hidden",
        borderRadius: "var(--mantine-radius-xl)",
        background: cssVar("backgroundSecondaryColor"),
      }}
      data-myoxus-ui-role="dashboard-signal-track"
    >
      <Box
        aria-hidden="true"
        style={{
          width: fillWidth,
          height: "100%",
          borderRadius: "var(--mantine-radius-xl)",
          background: dashboardToneColor(tone),
          transition: `width 120ms`,
        }}
        data-myoxus-ui-role={`dashboard-signal-fill:${tone}`}
      />
    </Box>
  );
}

export function DashboardSignalLabels({
  label,
  value,
}: {
  label: ReactNode;
  value: ReactNode;
}) {
  return (
    <Group
      justify="space-between"
      wrap="nowrap"
      style={{
        color: cssVar("textSecondaryColor"),
      }}
      data-myoxus-ui-role="dashboard-signal-labels"
    >
      <span>{label}</span>
      <span>{value}</span>
    </Group>
  );
}

export function DashboardSkeletonHero() {
  return (
    <Skeleton
      variant="rounded"
      width="100%"
      height={
        "calc(\n    calc(var(--mantine-spacing-2xl) * 2) + calc(var(--mantine-spacing-2xl) * 2) -\n      var(--mantine-spacing-lg)\n  )"
      }
      data-myoxus-ui-role="dashboard-skeleton-hero"
    />
  );
}

export function DashboardSkeletonCard() {
  return (
    <Skeleton
      variant="rounded"
      width="100%"
      height={
        "calc(\n    calc(var(--mantine-spacing-2xl) * 2) + calc(var(--mantine-spacing-2xl) * 2) +\n      calc(var(--mantine-spacing-2xl) * 2) + calc(var(--mantine-spacing-2xl) * 2) +\n      calc(var(--mantine-spacing-2xl) * 2)\n  )"
      }
      data-myoxus-ui-role="dashboard-skeleton-card"
    />
  );
}
