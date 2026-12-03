// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { OrderByParams } from "@myoxus/core/modules/collection-rules/types";
import { WorkbenchLink } from "@myoxus/core/modules/workbench";
import { i18nTime, useI18n } from "@myoxus/i18n";
import { DatabaseIcon } from "@myoxus/icons/react";
import * as UI from "@myoxus/ui-facade";
import { useMemo } from "react";

/** One server-reported database row carrying the tag. */
export type TagDatabaseRowUsage = {
  databaseId: string;
  databaseTitle: string;
  rowId: string;
  rowTitle: string;
  updatedAt?: string | null;
};

const capitalize = (value: string) =>
  value ? value[0].toLocaleUpperCase() + value.slice(1) : value;

function RowTimestamp({ updatedAt }: { updatedAt?: string | null }) {
  const t = useI18n();
  if (!updatedAt) return null;
  const relative = i18nTime(updatedAt, { relative: true });
  const absolute = i18nTime(updatedAt);
  return (
    <UI.Tooltip content={capitalize(t["updated at"]({ time: absolute }))}>
      <UI.SurfaceListMeta aria-label={relative} layout="row-cluster">
        <UI.MyoxusText component="span" truncate typographySlot="body-small">
          {relative}
        </UI.MyoxusText>
      </UI.SurfaceListMeta>
    </UI.Tooltip>
  );
}

/**
 * Database rows of a tag in the same row anatomy as Explorer document rows:
 * icon, title with its database as secondary line, and one timestamp.
 * Ordering follows the shared Explorer ordering where rows carry the axis.
 */
export function TagDatabaseRowList({
  orderBy,
  rows,
}: {
  orderBy?: OrderByParams;
  rows: readonly TagDatabaseRowUsage[];
}) {
  const t = useI18n();
  const untitled = t["Untitled"]();
  const sorted = useMemo(() => {
    const byTitle = orderBy?.type === "system" && orderBy.key === "title";
    const direction = orderBy?.desc === false ? 1 : -1;
    return [...rows].sort((left, right) => {
      if (byTitle) {
        const cmp = (left.rowTitle || untitled).localeCompare(
          right.rowTitle || untitled,
          t.language,
          { sensitivity: "base" },
        );
        if (cmp !== 0) return orderBy.desc ? -cmp : cmp;
      } else {
        const cmp =
          Date.parse(left.updatedAt ?? "") - Date.parse(right.updatedAt ?? "");
        if (cmp !== 0 && !Number.isNaN(cmp)) return cmp * direction;
      }
      return `${left.databaseId}:${left.rowId}`.localeCompare(
        `${right.databaseId}:${right.rowId}`,
      );
    });
  }, [orderBy, rows, t.language, untitled]);

  return (
    <UI.SurfaceList label={t["com.myoxus.database.rows.title"]()}>
      {sorted.map((usage) => (
        <UI.SurfaceListItemFrame
          key={`${usage.databaseId}:${usage.rowId}`}
          component={WorkbenchLink}
          data-myoxus-ui-role="tag-database-row-link"
          to={`/databases/${usage.databaseId}?rowId=${usage.rowId}`}
        >
          <UI.SurfaceListItem
            alignItems="center"
            component="div"
            density="compact"
            fullHeight
            fullWidth
            interactive
            layout="row"
            role="presentation"
          >
            <UI.SurfaceListItemIcon size="md">
              <DatabaseIcon />
            </UI.SurfaceListItemIcon>
            <UI.SurfaceListItemMain grow>
              <UI.SurfaceListText kind="title">
                {usage.rowTitle || untitled}
              </UI.SurfaceListText>
              <UI.SurfaceListText kind="description">
                {usage.databaseTitle || untitled}
              </UI.SurfaceListText>
            </UI.SurfaceListItemMain>
            <UI.SurfaceListSpacer />
            <RowTimestamp updatedAt={usage.updatedAt} />
          </UI.SurfaceListItem>
        </UI.SurfaceListItemFrame>
      ))}
    </UI.SurfaceList>
  );
}
