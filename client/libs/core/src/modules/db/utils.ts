import type { DocStorage } from "@myoxus/storage";
import {
  applyUpdate,
  Doc as YDoc,
  encodeStateAsUpdate,
  Map as YMap,
} from "yjs";

import {
  Myoxus_WORKSPACE_DB_SCHEMA,
  Myoxus_WORKSPACE_USERDATA_DB_SCHEMA,
} from "./schema";

export interface LocalToCloudDbTransformReport {
  readonly templateDocIds: string[];
  readonly folderOverviewDocIds: Array<{
    readonly folderId: string;
    readonly overviewDocId: string;
  }>;
}

function sanitizeLocalWorkspaceDbBin(
  tableName: string,
  bin: Uint8Array,
  report: {
    templateDocIds: Set<string>;
    folderOverviewDocIds: Array<{ folderId: string; overviewDocId: string }>;
  },
): Uint8Array {
  if (tableName !== "folders" && tableName !== "docProperties") {
    return bin;
  }
  const ydoc = new YDoc();
  try {
    applyUpdate(ydoc, bin);
    let mutated = false;
    ydoc.transact(() => {
      for (const [, value] of ydoc.share) {
        if (!(value instanceof YMap)) continue;
        for (const [rowKey, rowVal] of value.entries()) {
          if (!(rowVal instanceof YMap)) continue;
          if (tableName === "folders") {
            const overviewDocId = rowVal.get("overviewDocId");
            if (typeof overviewDocId === "string" && overviewDocId.trim()) {
              const folderId =
                typeof rowVal.get("id") === "string"
                  ? (rowVal.get("id") as string)
                  : rowKey;
              report.folderOverviewDocIds.push({
                folderId,
                overviewDocId: overviewDocId.trim(),
              });
            }
            if (rowVal.has("overviewDocId")) {
              rowVal.delete("overviewDocId");
              mutated = true;
            }
          } else if (tableName === "docProperties") {
            const isTemplate = rowVal.get("isTemplate");
            if (isTemplate === true || isTemplate === "true") {
              const docId =
                typeof rowVal.get("id") === "string"
                  ? (rowVal.get("id") as string)
                  : rowKey;
              report.templateDocIds.add(docId);
            }
            if (rowVal.has("isTemplate")) {
              rowVal.delete("isTemplate");
              mutated = true;
            }
          }
        }
      }
    });
    return mutated ? encodeStateAsUpdate(ydoc) : bin;
  } finally {
    ydoc.destroy();
  }
}

export async function transformWorkspaceDBLocalToCloud(
  _localWorkspaceId: string,
  _cloudWorkspaceId: string,
  localDocStorage: DocStorage,
  cloudDocStorage: DocStorage,
  accountId: string,
): Promise<LocalToCloudDbTransformReport> {
  const report = {
    templateDocIds: new Set<string>(),
    folderOverviewDocIds: [] as Array<{
      folderId: string;
      overviewDocId: string;
    }>,
  };
  for (const tableName of Object.keys(Myoxus_WORKSPACE_DB_SCHEMA)) {
    const localDocName = `db$${tableName}`;
    const localDoc = await localDocStorage.getDoc(localDocName);
    if (localDoc) {
      const cloudDocName = `db$${tableName}`;
      const sanitizedBin = sanitizeLocalWorkspaceDbBin(
        tableName,
        localDoc.bin,
        report,
      );
      await cloudDocStorage.pushDocUpdate({
        docId: cloudDocName,
        bin: sanitizedBin,
      });
    }
  }

  for (const tableName of Object.keys(Myoxus_WORKSPACE_USERDATA_DB_SCHEMA)) {
    const localDocName = `userdata$__local__$${tableName}`;
    const localDoc = await localDocStorage.getDoc(localDocName);
    if (localDoc) {
      const cloudDocName = `userdata$${accountId}$${tableName}`;
      await cloudDocStorage.pushDocUpdate({
        docId: cloudDocName,
        bin: localDoc.bin,
      });
    }
  }

  return {
    templateDocIds: [...report.templateDocIds],
    folderOverviewDocIds: report.folderOverviewDocIds,
  };
}
