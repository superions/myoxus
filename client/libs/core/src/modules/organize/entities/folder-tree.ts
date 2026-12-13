import { Entity, LiveData } from "@myoxus/infra";
import { map } from "rxjs";

import type { FolderStore } from "../stores/folder";
import type { FolderLinkType } from "../types";
import { FolderNode } from "./folder-node";

const EMPTY_LINKED_DOC_IDS: ReadonlySet<string> = new Set();

export class FolderTree extends Entity {
  constructor(private readonly folderStore: FolderStore) {
    super();
  }

  readonly rootFolder = this.framework.createEntity(FolderNode, {
    id: null,
  });

  isLoading$ = this.folderStore.watchIsLoading();

  readonly linkedDocIds$ = LiveData.from<ReadonlySet<string>>(
    this.folderStore.watchLinkedDocIds(),
    EMPTY_LINKED_DOC_IDS,
  );

  readonly allFolderRows$ = LiveData.from(
    this.folderStore.watchAllFolderRows(),
    [],
  );

  allFolderPaths() {
    return this.folderStore.allFolderPaths();
  }

  folderPathForLinkedDoc(docId: string) {
    return this.folderStore.folderPathForLinkedDoc(docId);
  }

  folderPathNamesForLinkedDoc$(docId: string) {
    return LiveData.from(
      this.folderStore.watchFolderPathNamesForLinkedDoc(docId),
      [],
    );
  }

  /** All folder placements of one document; see the store for ordering. */
  folderPathNamesListForLinkedDoc$(docId: string) {
    return LiveData.from<string[][]>(
      this.folderStore.watchFolderPathNamesListForLinkedTarget("doc", docId),
      [],
    );
  }

  folderPathForLinkedTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ) {
    return this.folderStore.folderPathForLinkedTarget(
      type,
      targetId,
      targetWorkspaceId,
    );
  }

  folderPathNamesForLinkedTarget$(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ) {
    return LiveData.from(
      this.folderStore.watchFolderPathNamesForLinkedTarget(
        type,
        targetId,
        targetWorkspaceId,
      ),
      [],
    );
  }

  removeLinksForTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ) {
    this.folderStore.removeLinksForTarget(type, targetId, targetWorkspaceId);
  }

  setFolderOverviewDocId(folderId: string, overviewDocId: string | null) {
    this.folderStore.setFolderOverviewDocId(folderId, overviewDocId);
  }

  // get folder by id
  folderNode$(id: string) {
    return LiveData.from(
      this.folderStore.watchNodeInfo(id).pipe(
        map((info) => {
          if (!info) {
            return null;
          }
          return this.framework.createEntity(FolderNode, {
            id,
          });
        }),
      ),
      null,
    );
  }
}
