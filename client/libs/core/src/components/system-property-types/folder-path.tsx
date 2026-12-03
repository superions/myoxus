// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import type { DocRecord } from "@myoxus/core/modules/doc";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { FolderIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useMemo } from "react";

const PATH_SEPARATOR = " / ";
const NO_PATHS = new LiveData<string[][]>([]);

/**
 * Keeps deep paths scannable in a list row: the two innermost folders carry
 * the useful location, the full path stays available in the tooltip.
 */
const compactPath = (path: readonly string[]) =>
  (path.length > 2 ? ["…", ...path.slice(-2)] : path).join(PATH_SEPARATOR);

/** Folder placement of one document in Explorer rows and cards. */
export function FolderPathDocListProperty({ doc }: { doc: DocRecord }) {
  const organize = useServiceOptional(OrganizeService);
  const paths = useLiveData(
    useMemo(
      () =>
        organize?.folderTree.folderPathNamesListForLinkedDoc$(doc.id) ??
        NO_PATHS,
      [doc.id, organize],
    ),
  );
  const [primary, ...others] = paths;
  if (!primary) return null;
  return (
    <UI.BadgeList data-myoxus-ui-role="doc-list-folder-path">
      <UI.BadgeListItem>
        <UI.Tooltip content={primary.join(PATH_SEPARATOR)}>
          <UI.Badge prefix={<FolderIcon />}>{compactPath(primary)}</UI.Badge>
        </UI.Tooltip>
      </UI.BadgeListItem>
      {others.length > 0 ? (
        <UI.BadgeListItem>
          <UI.Tooltip
            content={
              <UI.Stack gap={0}>
                {others.map((path) => (
                  <span key={path.join("\u0000")}>
                    {path.join(PATH_SEPARATOR)}
                  </span>
                ))}
              </UI.Stack>
            }
          >
            <UI.Badge>{`+${others.length}`}</UI.Badge>
          </UI.Tooltip>
        </UI.BadgeListItem>
      ) : null}
    </UI.BadgeList>
  );
}
