import { memo, useCallback, useContext } from "react";

import { parseWorkspacePageKey } from "../../../modules/workspace-pages/identity";
import { DocExplorerContext } from "./explorer-model";
import { DocListItem } from "./explorer-doc-item";
import type { ExplorerItemComponentProps } from "../explorer-items-view";
import { DatabasePageItem } from "./database-page-item";
import { WorkspacePagesExplorerContext } from "./context";

/** Dispatch a typed mixed Page key without teaching document items about Databases. */
export const WorkspacePageItem = memo(function WorkspacePageItem({
  groupId,
  itemId,
  inventoryPreview,
}: ExplorerItemComponentProps) {
  const identity = parseWorkspacePageKey(itemId);
  if (!identity) return null;
  return identity.kind === "database" ? (
    <DatabasePageItem itemId={itemId} groupId={groupId} />
  ) : (
    <DocumentWorkspacePageItem
      documentId={identity.id}
      groupId={groupId}
      itemId={itemId}
      inventoryPreview={inventoryPreview}
    />
  );
});

const DocumentWorkspacePageItem = memo(function DocumentWorkspacePageItem({
  documentId,
  groupId,
  itemId,
  inventoryPreview,
}: {
  documentId: string;
  groupId: string;
  itemId: string;
  inventoryPreview?: "grid" | "masonry";
}) {
  const pagesContext = useContext(WorkspacePagesExplorerContext);
  const explorerContext = useContext(DocExplorerContext);
  // Resolve selected document IDs lazily on drag start instead of subscribing
  // every row to `selectedItemKeys$` or deep-cloning all groups per row.
  const getDragSelectionDocIds = useCallback(
    () =>
      explorerContext.selectedItemKeys$.value.flatMap((key) => {
        const selectedIdentity = parseWorkspacePageKey(key);
        return selectedIdentity?.kind === "document"
          ? [selectedIdentity.id]
          : [];
      }),
    [explorerContext],
  );

  return (
    <DocListItem
      docId={documentId}
      inventoryPreview={inventoryPreview}
      groupId={groupId}
      selectionKey={itemId}
      getDragSelectionDocIds={getDragSelectionDocIds}
      selectionGroups={pagesContext?.groups}
    />
  );
});
