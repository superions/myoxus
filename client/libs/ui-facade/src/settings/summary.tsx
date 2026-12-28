// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

/**
 * Compact settings summaries and semantic fact displays.
 */
import {
  Box,
  Card as MantineCard,
  DataList as MantineDataList,
  Group,
  Stat as MantineStat,
} from "@mantine/core";
import { cssTypographyVar, cssVar } from "@myoxus/theme";
import { Children, type PropsWithChildren, type ReactNode } from "react";

/**
 * Preserve bare numeric `0` children cleanly inside flex summary and definition
 * value containers.
 */
function preserveNumericZeroChildren(children: ReactNode): ReactNode {
  return Children.map(children, (child) =>
    typeof child === "number" ? String(child) : child,
  );
}

export function SettingsSummaryCard({
  label,
  children,
  "data-testid": dataTestId,
}: PropsWithChildren<{ label: ReactNode; "data-testid"?: string }>) {
  return (
    <MantineCard
      withBorder
      p="sm"
      data-testid={dataTestId}
      data-myoxus-ui-role="settings-summary-card"
    >
      <MantineStat
        styles={{
          body: { gap: "var(--mantine-spacing-xs)" },
          value: {
            alignItems: "center",
            flexWrap: "nowrap",
            fontSize: "var(--mantine-font-size-body)",
            gap: "var(--mantine-spacing-xs)",
            lineHeight: "var(--mantine-line-height-body)",
          },
        }}
      >
        <MantineStat.Label data-myoxus-ui-role="settings-summary-label">
          {label}
        </MantineStat.Label>
        <MantineStat.Value data-myoxus-ui-role="settings-summary-value">
          {preserveNumericZeroChildren(children)}
        </MantineStat.Value>
      </MantineStat>
    </MantineCard>
  );
}

export function SettingsDefinitionList({
  children,
  "data-testid": dataTestId,
}: PropsWithChildren<{ "data-testid"?: string }>) {
  return (
    <MantineDataList
      data-testid={dataTestId}
      data-myoxus-ui-role="settings-definition-list"
      labelWidth={0}
      styles={{
        root: {
          display: "grid",
          gridTemplateColumns: "fit-content(40%) minmax(0, 1fr)",
          columnGap:
            "calc(var(--mantine-spacing-2xs) + var(--mantine-spacing-xs))",
          rowGap: "var(--mantine-spacing-xs)",
          margin: 0,
        },
        item: {
          display: "contents",
        },
      }}
    >
      {children}
    </MantineDataList>
  );
}

/**
 * Definition-list row for metadata/facts. The optional monospace mode is a
 * technical-readability exception for IDs/paths, not a new text style for
 * product copy.
 */
export function SettingsDefinitionItem({
  label,
  children,
  action,
  mono = false,
  "data-myoxus-ui-role": uiRole,
}: PropsWithChildren<{
  label: ReactNode;
  /** Optional right-aligned control slot (e.g. copy/edit button) aligned into one vertical column. */
  action?: ReactNode;
  mono?: boolean;
  "data-myoxus-ui-role"?: string;
}>) {
  const valueContent = preserveNumericZeroChildren(children);
  return (
    <MantineDataList.Item>
      <MantineDataList.ItemLabel
        c="myoxus-text-secondary"
        miw={0}
        style={{ alignSelf: "center", overflowWrap: "break-word" }}
        data-myoxus-ui-role="settings-definition-label"
      >
        {label}
      </MantineDataList.ItemLabel>
      <MantineDataList.ItemValue
        miw={0}
        style={{
          alignItems: "center",
          display: "flex",
          flexWrap: action ? "nowrap" : "wrap",
          gap: "var(--mantine-spacing-xs)",
          overflowWrap: "anywhere",
          ...(mono
            ? {
                fontFamily: cssTypographyVar(
                  "monospace",
                  "family",
                  cssTypographyVar(
                    "body-small",
                    "family",
                    cssVar("fontFamily"),
                  ),
                ),
              }
            : null),
        }}
        data-myoxus-ui-role={
          uiRole ??
          (mono
            ? "settings-definition-value:mono"
            : "settings-definition-value")
        }
      >
        {action ? (
          <>
            <Box
              flex="1 1 auto"
              miw={0}
              style={{
                alignItems: "center",
                display: "flex",
                flexWrap: "wrap",
                gap: "var(--mantine-spacing-xs)",
                overflowWrap: "anywhere",
              }}
            >
              {valueContent}
            </Box>
            <Group
              gap="xs"
              ms="auto"
              wrap="nowrap"
              style={{ flexShrink: 0 }}
              data-myoxus-ui-role="settings-definition-action"
            >
              {action}
            </Group>
          </>
        ) : (
          valueContent
        )}
      </MantineDataList.ItemValue>
    </MantineDataList.Item>
  );
}
