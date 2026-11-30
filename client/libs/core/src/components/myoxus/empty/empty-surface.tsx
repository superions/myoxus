// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { EmptyState, ThemedImg } from "@myoxus/ui-facade";
import type { ComponentProps, ReactNode } from "react";

type EmptyStateVisualProps = Partial<
  Pick<
    ComponentProps<typeof EmptyState>,
    "absoluteCenter" | "className" | "description" | "mediaWidth" | "title"
  >
> & {
  "data-myoxus-ui-role"?: string;
  "data-testid"?: string;
};

export type WorkspaceEmptyStateProps = EmptyStateVisualProps & {
  action?: ReactNode;
  heading?: ReactNode;
  illustrationDark?: string;
  illustrationLight?: string;
  illustrationWidth?: ComponentProps<typeof EmptyState>["mediaWidth"];
};

function createIllustrationNode(
  lightSrc?: string,
  darkSrc?: string,
): ReactNode {
  const primarySrc = lightSrc ?? darkSrc;
  if (!primarySrc) {
    return undefined;
  }
  return (
    <ThemedImg
      alt=""
      darkSrc={darkSrc}
      draggable={false}
      fluid
      lightSrc={primarySrc}
    />
  );
}

/** Shared empty-state surface built on the Facade EmptyState and ThemedImg primitives. */
export function WorkspaceEmptySurface(props: WorkspaceEmptyStateProps) {
  const {
    action,
    heading,
    illustrationDark,
    illustrationLight,
    illustrationWidth,
    mediaWidth,
    title,
    "data-myoxus-ui-role": role = "empty-state-panel",
    ...rest
  } = props;

  return (
    <EmptyState
      {...rest}
      cta={action}
      data-myoxus-ui-role={role}
      media={createIllustrationNode(illustrationLight, illustrationDark)}
      mediaWidth={mediaWidth ?? illustrationWidth}
      title={heading !== undefined ? heading : title}
    />
  );
}
