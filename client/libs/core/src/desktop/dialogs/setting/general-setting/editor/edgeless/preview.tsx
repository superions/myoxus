// SPDX-License-Identifier: AGPL-3.0-or-later
// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors

import { cssVar } from "@myoxus/theme";
import type { ReactNode } from "react";

import {
  Badge,
  Box,
  ColorDot,
  EditorPreviewFrame,
  Group,
  MyoxusText,
  Paper,
  Stack,
} from "../../../primitives";

export interface EdgelessPreviewItem {
  label: string;
  value: ReactNode;
  color?: string;
}

export interface EdgelessStylePreviewProps {
  sampleTitle?: ReactNode;
  sampleBody?: ReactNode;
  visual?: ReactNode;
  items: EdgelessPreviewItem[];
}

/**
 * Lightweight, theme-safe preview card for Edgeless tool defaults.
 * Renders a themed visual canvas sample plus localized style badges so the
 * Editor settings tab opens immediately without mounting embedded canvas
 * runtimes or raw SVG chrome.
 */
export const EdgelessStylePreview = ({
  sampleTitle,
  sampleBody,
  visual,
  items,
}: EdgelessStylePreviewProps) => {
  return (
    <EditorPreviewFrame>
      <Paper withBorder p="md" radius="md">
        <Stack gap="sm">
          {visual ? (
            <Box
              data-myoxus-ui-role="edgeless-preview-stage"
              p="md"
              style={{
                backgroundColor: cssVar("backgroundSecondaryColor"),
                border: `1px solid ${cssVar("borderColor")}`,
                borderRadius: "var(--mantine-radius-sm)",
                display: "flex",
                alignItems: "center",
                justifyContent: "center",
                minHeight: "6.5rem",
              }}
            >
              {visual}
            </Box>
          ) : sampleTitle || sampleBody ? (
            <Stack gap="xs">
              {sampleTitle ? (
                <MyoxusText typographySlot="body" tone="primary">
                  {sampleTitle}
                </MyoxusText>
              ) : null}
              {sampleBody ? (
                <MyoxusText typographySlot="caption" tone="secondary">
                  {sampleBody}
                </MyoxusText>
              ) : null}
            </Stack>
          ) : null}
          {items.length > 0 ? (
            <Group gap="xs" wrap="wrap">
              {items.map((item) => (
                <Badge
                  key={item.label}
                  tone="neutral"
                  prefix={
                    item.color ? <ColorDot color={item.color} /> : undefined
                  }
                >
                  {item.label}: {item.value}
                </Badge>
              ))}
            </Group>
          ) : null}
        </Stack>
      </Paper>
    </EditorPreviewFrame>
  );
};
