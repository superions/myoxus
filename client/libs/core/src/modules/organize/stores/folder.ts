import { DebugLogger } from "@myoxus/debug";
import { Store } from "@myoxus/infra";
import {
  combineLatest,
  distinctUntilChanged,
  map,
  type Observable,
  of,
  switchMap,
} from "rxjs";

import type { WorkspaceDBService } from "../../db";
import type { FolderLinkType } from "../types";

const MCP_FOLDER_INDEX_MAP = "myoxus$mcp_folder_index";
const MCP_FOLDER_INDEX_ORIGIN = "FolderStore:McpFolderIndex";
const YJS_TABLE_DELETE_FLAG = "$$DELETED";
const WORKSPACE_ROOT_TYPE = "workspace-root";
const logger = new DebugLogger("myoxus:organizer");

export type TemplateFolderResolution =
  | { status: "absent" | "ambiguous" }
  | { status: "resolved"; folderId: string; name: string; path: string[] };

export class FolderStore extends Store {
  constructor(private readonly dbService: WorkspaceDBService) {
    super();

    const folders = this.dbService.db.folders;
    // Hydrate before backfilling: an empty client has not established that the
    // remote index marker is missing, and writing it would echo on every reload.
    const subscription = combineLatest([
      folders.keys$(),
      folders.isReady$,
    ]).subscribe(([ids, ready]) => {
      if (ready) this.indexVisibleFolderRows(ids.filter(isNonEmptyString));
    });
    this.disposables.push(() => subscription.unsubscribe());
  }

  watchNodeInfo(nodeId: string) {
    return this.dbService.db.folders.get$(nodeId);
  }

  watchNodeChildren(parentId: string | null) {
    // Extract retains the selected folder identity as a structural root, not
    // an additional navigation level. Resolve it after remote hydration too.
    if (parentId === null) {
      return this.dbService.db.folders
        .find$({ type: WORKSPACE_ROOT_TYPE, parentId: null })
        .pipe(
          map((roots) => roots[0]?.id ?? null),
          distinctUntilChanged(),
          switchMap((rootId) =>
            this.dbService.db.folders.find$({ parentId: rootId }),
          ),
        );
    }
    return this.dbService.db.folders.find$({
      parentId: parentId,
    });
  }

  get workspaceRootId(): string | null {
    return (
      this.dbService.db.folders.find({
        type: WORKSPACE_ROOT_TYPE,
        parentId: null,
      })[0]?.id ?? null
    );
  }

  folderPathForLinkedDoc(docId: string): string[] {
    return this.folderPathForLinkedTarget("doc", docId);
  }

  /** One point-in-time placement, not the navigation helpers' first match.
   * The caller hydrates the existing folders document before taking this read.
   * Requested paths become literal document text, never feedback or logs.
   */
  resolveTemplateFolder(
    docId: string,
    explicitFolderId?: string,
    workspaceId?: string,
  ): TemplateFolderResolution {
    const links = this.dbService.db.folders
      .find({ type: "doc", data: docId })
      .filter(
        (link) =>
          !link.targetWorkspaceId || link.targetWorkspaceId === workspaceId,
      );
    if (links.length > 1) return { status: "ambiguous" };
    const folderId = links[0]?.parentId;
    if (
      !folderId ||
      (explicitFolderId !== undefined && explicitFolderId !== folderId)
    )
      return { status: "absent" };
    const path: string[] = [];
    const visited = new Set<string>();
    let current: string | null | undefined = folderId;
    while (current) {
      if (visited.has(current)) return { status: "absent" };
      visited.add(current);
      const row = this.dbService.db.folders.get(current);
      if (row?.type === WORKSPACE_ROOT_TYPE) {
        if (row.parentId || path.length === 0) return { status: "absent" };
        break;
      }
      if (!row || row.type !== "folder" || !row.data.trim())
        return { status: "absent" };
      if (row.parentId === "") return { status: "absent" };
      path.unshift(row.data.trim());
      current = row.parentId;
    }
    return { status: "resolved", folderId, name: path[path.length - 1], path };
  }

  private normalizeTargetWorkspaceId(
    targetWorkspaceId?: string | null,
  ): string | undefined {
    const trimmed = targetWorkspaceId?.trim();
    if (!trimmed) {
      return undefined;
    }
    const currentWorkspaceId = this.dbService.workspaceId;
    if (currentWorkspaceId && trimmed === currentWorkspaceId) {
      return undefined;
    }
    return trimmed;
  }

  folderPathForLinkedTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ): string[] {
    const normalizedTargetWorkspaceId =
      this.normalizeTargetWorkspaceId(targetWorkspaceId);
    const link = this.dbService.db.folders
      .find({
        type,
        data: targetId,
      })
      .find(
        (row) =>
          !!row.parentId &&
          this.normalizeTargetWorkspaceId(row.targetWorkspaceId) ===
            normalizedTargetWorkspaceId,
      );
    if (!link?.parentId) {
      return [];
    }
    return this.folderPath(link.parentId);
  }

  watchFolderPathNamesForLinkedDoc(docId: string) {
    return this.watchFolderPathNamesForLinkedTarget("doc", docId);
  }

  watchFolderPathNamesForLinkedTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ) {
    const normalizedTargetWorkspaceId =
      this.normalizeTargetWorkspaceId(targetWorkspaceId);
    return this.dbService.db.folders
      .find$({
        type,
        data: targetId,
      })
      .pipe(
        map(
          (links) =>
            links.find(
              (link) =>
                !!link.parentId &&
                this.normalizeTargetWorkspaceId(link.targetWorkspaceId) ===
                  normalizedTargetWorkspaceId,
            )?.parentId,
        ),
        switchMap((parentId) =>
          parentId ? this.watchFolderPathNames(parentId) : of([]),
        ),
      );
  }

  /**
   * Every folder placement of one target as folder-name paths, ordered by
   * their joined display text so the first entry is stable across renders.
   * A target normally has exactly one placement; several occur only
   * transiently, for example right after copying or in synthetic fixtures.
   */
  watchFolderPathNamesListForLinkedTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ): Observable<string[][]> {
    const normalizedTargetWorkspaceId =
      this.normalizeTargetWorkspaceId(targetWorkspaceId);
    return this.dbService.db.folders
      .find$({
        type,
        data: targetId,
      })
      .pipe(
        map((links) => [
          ...new Set(
            links.flatMap((link) =>
              link.parentId &&
              this.normalizeTargetWorkspaceId(link.targetWorkspaceId) ===
                normalizedTargetWorkspaceId
                ? [link.parentId]
                : [],
            ),
          ),
        ]),
        distinctUntilChanged(
          (left, right) =>
            left.length === right.length &&
            left.every((id, index) => id === right[index]),
        ),
        switchMap((parentIds) =>
          parentIds.length
            ? combineLatest(
                parentIds.map((parentId) =>
                  this.watchFolderPathNames(parentId),
                ),
              )
            : of([] as string[][]),
        ),
        map((paths) =>
          paths
            .filter((path) => path.length > 0)
            .sort((left, right) =>
              left.join("/").localeCompare(right.join("/")),
            ),
        ),
      );
  }

  private watchFolderPathNames(
    folderId: string,
    visited = new Set<string>(),
  ): Observable<string[]> {
    if (visited.has(folderId)) {
      return of([]);
    }
    const nextVisited = new Set(visited).add(folderId);
    return this.dbService.db.folders.get$(folderId).pipe(
      switchMap((folder) => {
        if (!folder || folder.type !== "folder") {
          return of([]);
        }
        if (!folder.parentId) {
          return of([folder.data]);
        }
        return this.watchFolderPathNames(folder.parentId, nextVisited).pipe(
          map((parents) => [...parents, folder.data]),
        );
      }),
    );
  }

  watchIsLoading() {
    return this.dbService.db.folders.isLoading$;
  }

  /** Reactive set of local-workspace document IDs currently placed in any folder. */
  watchLinkedDocIds(): Observable<ReadonlySet<string>> {
    return this.dbService.db.folders.find$({ type: "doc" }).pipe(
      map((rows) => {
        const ids = new Set<string>();
        for (const row of rows) {
          if (
            row.parentId &&
            !this.normalizeTargetWorkspaceId(row.targetWorkspaceId) &&
            row.data
          ) {
            ids.add(row.data);
          }
        }
        return ids;
      }),
    );
  }

  /** Reactive snapshot of all folder and entry rows for tree filtering and local overview resolution. */
  watchAllFolderRows(): Observable<
    Array<{
      id: string;
      parentId: string | null;
      type: string;
      data: string;
      index?: string;
      targetWorkspaceId?: string | null;
      overviewDocId?: string | null;
    }>
  > {
    return this.dbService.db.folders.find$().pipe(
      map((rows) =>
        rows.map((row) => ({
          id: row.id,
          parentId: row.parentId ?? null,
          type: row.type,
          data: row.data,
          index: row.index,
          targetWorkspaceId: row.targetWorkspaceId,
          overviewDocId: row.overviewDocId ?? null,
        })),
      ),
    );
  }

  /** Local-workspace write for binding or clearing a folder's exclusive overview doc. */
  setFolderOverviewDocId(folderId: string, overviewDocId: string | null) {
    const node = this.dbService.db.folders.get(folderId);
    if (node === null || node.type !== "folder") {
      throw new Error("Folder not found");
    }
    this.dbService.db.folders.update(folderId, {
      overviewDocId: overviewDocId ?? null,
    });
  }

  /** Collect every `overviewDocId` bound within `folderId`'s subtree (inclusive). */
  subtreeOverviewDocIds(folderId: string): string[] {
    const root = this.dbService.db.folders.get(folderId);
    if (!root || root.type !== "folder") {
      return [];
    }
    const stack = [root];
    const visited = new Set<string>();
    const overviewIds: string[] = [];
    while (stack.length > 0) {
      const current = stack.pop();
      if (!current || visited.has(current.id)) {
        continue;
      }
      visited.add(current.id);
      if (current.type === "folder") {
        if (current.overviewDocId) {
          overviewIds.push(current.overviewDocId);
        }
        const children = this.dbService.db.folders.find({
          parentId: current.id,
        });
        stack.push(...children);
      }
    }
    return overviewIds;
  }

  /** Returns the ancestor ID path for every folder in the workspace tree. */
  allFolderPaths(): string[][] {
    return this.dbService.db.folders
      .find({ type: "folder" })
      .map((folder) => this.folderPath(folder.id))
      .filter((path) => path.length > 0);
  }

  isAncestor(childId: string, ancestorId: string): boolean {
    if (childId === ancestorId) {
      return false;
    }
    const history = new Set<string>([childId]);
    let current: string = childId;
    while (current) {
      const info = this.dbService.db.folders.get(current);
      if (info === null || !info.parentId) {
        return false;
      }
      current = info.parentId;
      if (history.has(current)) {
        return false; // loop detected
      }
      history.add(current);
      if (current === ancestorId) {
        return true;
      }
    }
    return false;
  }

  private folderPath(folderId: string): string[] {
    const path: string[] = [];
    const visited = new Set<string>();
    let current: string | null | undefined = folderId;
    while (current && !visited.has(current)) {
      visited.add(current);
      const info = this.dbService.db.folders.get(current);
      if (!info || info.type !== "folder") {
        break;
      }
      path.unshift(info.id);
      current = info.parentId;
    }
    return path;
  }

  createLink(
    parentId: string,
    type: FolderLinkType,
    nodeId: string,
    index: string,
    targetWorkspaceId?: string,
  ) {
    const parent = this.dbService.db.folders.get(parentId);
    if (parent === null || !isContainer(parent.type)) {
      logger.warn("rejected createLink: parent folder not found", {
        workspaceId: this.dbService.workspaceId,
        parentId,
        type,
        targetId: nodeId,
      });
      throw new Error("Parent folder not found");
    }

    const ydoc = this.dbService.getWorkspaceDbDoc("folders");
    const normalizedTargetWorkspaceId =
      this.normalizeTargetWorkspaceId(targetWorkspaceId);
    const existingLinks = this.dbService.db.folders
      .find({
        type,
        data: nodeId,
      })
      .filter(
        (row) =>
          this.normalizeTargetWorkspaceId(row.targetWorkspaceId) ===
          normalizedTargetWorkspaceId,
      );

    if (existingLinks.length > 0) {
      // Enforce the canonical server uniqueness rule (type, targetWorkspaceId,
      // data) across all folders: move/update one surviving row and remove any
      // pre-existing duplicates for the same resource in one atomic Yjs update.
      const sorted = [...existingLinks].sort((left, right) => {
        const leftInParent = left.parentId === parentId ? 0 : 1;
        const rightInParent = right.parentId === parentId ? 0 : 1;
        if (leftInParent !== rightInParent) {
          return leftInParent - rightInParent;
        }
        return left.id.localeCompare(right.id);
      });
      const [survivor, ...duplicates] = sorted;
      const previousParentId = survivor.parentId ?? null;
      const patch: {
        parentId: string;
        index: string;
        targetWorkspaceId?: string | null;
      } = {
        parentId,
        index,
      };
      const survivorWorkspaceId = survivor.targetWorkspaceId ?? undefined;
      if (normalizedTargetWorkspaceId !== undefined) {
        if (survivorWorkspaceId !== normalizedTargetWorkspaceId) {
          patch.targetWorkspaceId = normalizedTargetWorkspaceId;
        }
      } else if (survivorWorkspaceId !== undefined) {
        patch.targetWorkspaceId = null;
      }
      const duplicateIds = duplicates.map((row) => row.id);
      ydoc.transact(() => {
        this.dbService.db.folders.update(survivor.id, patch);
        this.indexFolderRows([survivor.id]);
        if (duplicateIds.length > 0) {
          for (const duplicateId of duplicateIds) {
            this.dbService.db.folders.delete(duplicateId);
          }
          this.removeFolderRowsFromIndex(duplicateIds);
        }
      });
      if (duplicateIds.length > 0) {
        logger.warn("converged duplicate organizer links during createLink", {
          workspaceId: this.dbService.workspaceId,
          type,
          targetId: nodeId,
          targetWorkspaceId: normalizedTargetWorkspaceId ?? null,
          parentId,
          survivorId: survivor.id,
          removedDuplicateIds: duplicateIds,
        });
      } else {
        logger.debug(
          "reused existing canonical organizer link during createLink",
          {
            workspaceId: this.dbService.workspaceId,
            type,
            targetId: nodeId,
            targetWorkspaceId: normalizedTargetWorkspaceId ?? null,
            previousParentId,
            parentId,
            entryId: survivor.id,
          },
        );
      }
      return;
    }

    ydoc.transact(() => {
      const link = this.dbService.db.folders.create({
        parentId,
        type,
        data: nodeId,
        index: index,
        ...(normalizedTargetWorkspaceId !== undefined
          ? { targetWorkspaceId: normalizedTargetWorkspaceId }
          : {}),
      });
      this.indexFolderRows([link.id]);
    });
  }

  renameNode(nodeId: string, name: string) {
    const node = this.dbService.db.folders.get(nodeId);
    if (node === null) {
      throw new Error("Node not found");
    }
    if (node.type !== "folder") {
      throw new Error("Cannot rename non-folder node");
    }
    this.dbService.db.folders.update(nodeId, {
      data: name,
    });
  }

  createFolder(parentId: string | null, name: string, index: string) {
    parentId ??= this.workspaceRootId;
    if (parentId) {
      const parent = this.dbService.db.folders.get(parentId);
      if (parent === null || !isContainer(parent.type)) {
        throw new Error("Parent folder not found");
      }
    }

    const folder = this.dbService.db.folders.create({
      parentId: parentId,
      type: "folder",
      data: name,
      index: index,
    });
    this.indexFolderRows([folder.id]);
    return folder.id;
  }

  removeFolder(folderId: string) {
    const info = this.dbService.db.folders.get(folderId);
    if (info === null || info.type !== "folder") {
      throw new Error("Folder not found");
    }
    const stack = [info];
    const deletedIds: string[] = [];
    while (stack.length > 0) {
      const current = stack.pop();
      if (!current) {
        continue;
      }
      if (current.type !== "folder") {
        this.dbService.db.folders.delete(current.id);
        deletedIds.push(current.id);
      } else {
        const children = this.dbService.db.folders.find({
          parentId: current.id,
        });
        stack.push(...children);
        this.dbService.db.folders.delete(current.id);
        deletedIds.push(current.id);
      }
    }
    this.removeFolderRowsFromIndex(deletedIds);
  }

  removeLink(linkId: string) {
    const link = this.dbService.db.folders.get(linkId);
    if (link === null || isContainer(link.type)) {
      throw new Error("Link not found");
    }
    this.dbService.db.folders.delete(linkId);
    this.removeFolderRowsFromIndex([linkId]);
  }

  removeLinksForTarget(
    type: FolderLinkType,
    targetId: string,
    targetWorkspaceId?: string,
  ) {
    const normalizedTargetWorkspaceId =
      this.normalizeTargetWorkspaceId(targetWorkspaceId);
    const links = this.dbService.db.folders
      .find({ type, data: targetId })
      .filter(
        (link) =>
          this.normalizeTargetWorkspaceId(link.targetWorkspaceId) ===
          normalizedTargetWorkspaceId,
      );
    for (const link of links) {
      this.dbService.db.folders.delete(link.id);
    }
    this.removeFolderRowsFromIndex(links.map((link) => link.id));
  }

  moveNode(nodeId: string, parentId: string | null, index: string) {
    const node = this.dbService.db.folders.get(nodeId);
    if (node === null) {
      throw new Error("Node not found");
    }
    if (node.type === WORKSPACE_ROOT_TYPE) {
      throw new Error("Cannot move workspace root");
    }
    // The virtual navigation root still only accepts existing folders.
    if (parentId === null && node.type !== "folder") {
      throw new Error("Root node can only have folders");
    }
    parentId ??= this.workspaceRootId;

    if (parentId) {
      if (nodeId === parentId) {
        throw new Error("Cannot move a node to itself");
      }
      if (this.isAncestor(parentId, nodeId)) {
        throw new Error("Cannot move a node to its descendant");
      }
      const parent = this.dbService.db.folders.get(parentId);
      if (parent === null || !isContainer(parent.type)) {
        throw new Error("Parent folder not found");
      }
    }
    this.dbService.db.folders.update(nodeId, {
      parentId,
      index,
    });
  }

  private indexVisibleFolderRows(ids: readonly string[]) {
    if (ids.length === 0) {
      this.ensureIndexMapIsOrmInvisible();
      return;
    }
    this.indexFolderRows(ids);
  }

  private indexFolderRows(ids: readonly string[]) {
    const ydoc = this.dbService.getWorkspaceDbDoc("folders");
    const indexMap = ydoc.getMap<boolean>(MCP_FOLDER_INDEX_MAP);
    ydoc.transact(() => {
      // This map is a root-level Y.Map in the same document as ORM rows so the
      // Rust MCP server can enumerate row ids. Marking it deleted keeps the
      // browser ORM from treating the index itself as a folder table row.
      if (indexMap.get(YJS_TABLE_DELETE_FLAG) !== true)
        indexMap.set(YJS_TABLE_DELETE_FLAG, true);
      for (const id of ids) {
        // Y.Map.set emits an update even for the same value. Remote hydration
        // must not echo an already indexed Row back as a local document edit.
        if (indexMap.get(id) !== true) indexMap.set(id, true);
      }
    }, MCP_FOLDER_INDEX_ORIGIN);
  }

  private removeFolderRowsFromIndex(ids: readonly string[]) {
    const ydoc = this.dbService.getWorkspaceDbDoc("folders");
    const indexMap = ydoc.getMap<boolean>(MCP_FOLDER_INDEX_MAP);
    ydoc.transact(() => {
      if (indexMap.get(YJS_TABLE_DELETE_FLAG) !== true)
        indexMap.set(YJS_TABLE_DELETE_FLAG, true);
      for (const id of ids) {
        if (indexMap.has(id)) indexMap.delete(id);
      }
    }, MCP_FOLDER_INDEX_ORIGIN);
  }

  private ensureIndexMapIsOrmInvisible() {
    const ydoc = this.dbService.getWorkspaceDbDoc("folders");
    const indexMap = ydoc.getMap<boolean>(MCP_FOLDER_INDEX_MAP);
    ydoc.transact(() => {
      if (indexMap.get(YJS_TABLE_DELETE_FLAG) !== true)
        indexMap.set(YJS_TABLE_DELETE_FLAG, true);
    }, MCP_FOLDER_INDEX_ORIGIN);
  }
}

function isNonEmptyString(id: unknown): id is string {
  return typeof id === "string" && id.length > 0;
}

function isContainer(type: string): boolean {
  return type === "folder" || type === WORKSPACE_ROOT_TYPE;
}
