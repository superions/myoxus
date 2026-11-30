// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  EmptyCollections,
  EmptyDocs,
  type EmptyDocsVariant,
} from "@myoxus/core/components/myoxus/empty";
import { Box, Stack } from "@myoxus/ui-facade";
import type { ReactNode } from "react";

export function EmptyPageList({
  heading,
  tagId,
  type,
}: {
  type: EmptyDocsVariant;
  heading?: ReactNode;
  tagId?: string;
}) {
  return (
    <Stack
      data-myoxus-ui-role="page-list-empty"
      flex={1}
      h="100%"
      justify="center"
      mih={0}
    >
      {heading ? <Box>{heading}</Box> : null}
      <EmptyDocs tagId={tagId} type={type} />
    </Stack>
  );
}

/** Empty state container for the workspace collections catalog route. */
export function EmptyCollectionList({
  heading,
  showAction = true,
}: {
  heading?: ReactNode;
  showAction?: boolean;
}) {
  return (
    <Stack
      data-myoxus-ui-role="page-list-empty:collections"
      flex={1}
      h="100%"
      justify="center"
      mih={0}
    >
      {heading ? <Box>{heading}</Box> : null}
      <EmptyCollections showAction={showAction} />
    </Stack>
  );
}
