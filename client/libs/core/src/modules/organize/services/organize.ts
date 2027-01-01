import { LiveData, Service } from "@myoxus/infra";

import { FolderTree } from "../entities/folder-tree";

export interface FolderFileDropProgress {
  readonly folderId: string;
  readonly folderName: string;
  readonly current: number;
  readonly total: number;
  readonly filename: string;
}

const EMPTY_DOC_ID_SET: ReadonlySet<string> = new Set();
const RECENT_IMPORT_HIGHLIGHT_MS = 4500;

export class OrganizeService extends Service {
  folderTree = this.framework.createEntity(FolderTree);

  readonly activeFileDropImport$ = new LiveData<FolderFileDropProgress | null>(
    null,
  );
  readonly recentlyImportedDocIds$ = new LiveData<ReadonlySet<string>>(
    EMPTY_DOC_ID_SET,
  );
  readonly folderImportRevision$ = new LiveData<number>(0);

  private highlightClearTimer: number | null = null;
  private fileDropImportLocked = false;

  /** Synchronously claims the workspace-scoped folder file-drop lock before any async
   * permission or I/O await so rapid double-drops cannot race. */
  tryAcquireFileDropLock(): boolean {
    if (this.fileDropImportLocked || this.activeFileDropImport$.value) {
      return false;
    }
    this.fileDropImportLocked = true;
    return true;
  }

  releaseFileDropLock() {
    this.fileDropImportLocked = false;
    if (this.activeFileDropImport$.value !== null) {
      this.activeFileDropImport$.next(null);
    }
  }

  setActiveFileDropImport(progress: FolderFileDropProgress | null) {
    this.activeFileDropImport$.next(progress);
  }

  markRecentlyImportedDocs(docIds: readonly string[]) {
    if (this.highlightClearTimer !== null) {
      window.clearTimeout(this.highlightClearTimer);
      this.highlightClearTimer = null;
    }
    if (docIds.length === 0) {
      this.recentlyImportedDocIds$.next(EMPTY_DOC_ID_SET);
      return;
    }
    this.recentlyImportedDocIds$.next(new Set(docIds));
    if (typeof window !== "undefined") {
      this.highlightClearTimer = window.setTimeout(() => {
        this.highlightClearTimer = null;
        this.recentlyImportedDocIds$.next(EMPTY_DOC_ID_SET);
      }, RECENT_IMPORT_HIGHLIGHT_MS);
    }
  }

  clearRecentlyImportedDocs() {
    if (this.highlightClearTimer !== null) {
      window.clearTimeout(this.highlightClearTimer);
      this.highlightClearTimer = null;
    }
    if (this.recentlyImportedDocIds$.value.size > 0) {
      this.recentlyImportedDocIds$.next(EMPTY_DOC_ID_SET);
    }
  }

  notifyFolderImportCompleted() {
    this.folderImportRevision$.next(this.folderImportRevision$.value + 1);
  }

  override dispose() {
    if (this.highlightClearTimer !== null) {
      window.clearTimeout(this.highlightClearTimer);
      this.highlightClearTimer = null;
    }
    super.dispose();
  }
}
