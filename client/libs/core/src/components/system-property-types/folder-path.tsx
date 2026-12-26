// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import { DocExplorerRowViewContext } from "@myoxus/core/components/explorer/pages-view/explorer-model";
import type { DocRecord } from "@myoxus/core/modules/doc";
import { OrganizeService } from "@myoxus/core/modules/organize";
import { FolderIcon } from "@myoxus/icons/react";
import { LiveData, useLiveData, useServiceOptional } from "@myoxus/infra";
import * as UI from "@myoxus/ui-facade";
import { useContext, useMemo } from "react";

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
  const { view } = useContext(DocExplorerRowViewContext);
  const isList = view === "list";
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
  const fullPrimary = primary.join(PATH_SEPARATOR);
  return (
    <UI.BadgeList
      data-myoxus-ui-role="doc-list-folder-path"
      wrap={isList ? "nowrap" : "wrap"}
    >
      <UI.BadgeListItem
        maxWidth={isList ? "11rem" : undefined}
        shrinkable={isList}
      >
        <UI.Tooltip content={fullPrimary}>
          <UI.Badge prefix={<FolderIcon />} truncate={isList}>
            {compactPath(primary)}
          </UI.Badge>
        </UI.Tooltip>
      </UI.BadgeListItem>
      {others.length > 0 ? (
        <UI.BadgeListItem fixed={isList}>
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
            <UI.Badge fixed={isList}>{`+${others.length}`}</UI.Badge>
          </UI.Tooltip>
        </UI.BadgeListItem>
      ) : null}
    </UI.BadgeList>
  );
}
