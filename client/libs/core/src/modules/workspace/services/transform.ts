import {
  createOverviewDocumentMutation,
  setDocumentMetadataMutation,
} from "@myoxus/graphql";
import { Service } from "@myoxus/infra";
import {
  applyUpdate,
  Array as YArray,
  Doc as YDoc,
  encodeStateAsUpdate,
  encodeStateVector,
  Map as YMap,
} from "yjs";

import { transformWorkspaceDBLocalToCloud } from "../../db/utils";
import { ServersService } from "../../server";
import type { Workspace } from "../entities/workspace";
import type { WorkspaceMetadata } from "../metadata";
import type { WorkspaceDestroyService } from "./destroy";
import type { WorkspaceFactoryService } from "./factory";
import { WorkspaceRepositoryService } from "./repo";

const CLOUD_TRANSFORM_SYNC_TIMEOUT_MS = 30_000;

interface LocalOverviewTarget {
  readonly folderId: string | null;
  readonly sourceDocId: string;
}

/**
 * Compute a Yjs update that replaces the server-seeded empty page blocks inside
 * `targetSeedBin` with the rich block tree from `sourceBin`, avoiding duplicate
 * `affine:page` roots when migrating a local overview into a server-created
 * `doc_kind = 'overview'` document.
 */
function buildOverviewReplacementDiff(
  targetSeedBin: Uint8Array | undefined,
  sourceBin: Uint8Array,
): Uint8Array | null {
  const sourceDoc = new YDoc();
  const targetDoc = new YDoc();
  try {
    applyUpdate(sourceDoc, sourceBin);
    const sourceBlockIds = new Set<string>(sourceDoc.getMap("blocks").keys());
    if (sourceBlockIds.size === 0) {
      return null;
    }
    if (targetSeedBin && targetSeedBin.byteLength > 0) {
      applyUpdate(targetDoc, targetSeedBin);
    }
    const targetBlocks = targetDoc.getMap("blocks");
    const seedBlockIds = new Set<string>(targetBlocks.keys());
    const stateBefore = encodeStateVector(targetDoc);

    applyUpdate(targetDoc, sourceBin);
    targetDoc.transact(() => {
      for (const seedId of seedBlockIds) {
        if (!sourceBlockIds.has(seedId)) {
          targetBlocks.delete(seedId);
        }
      }
    });
    return encodeStateAsUpdate(targetDoc, stateBefore);
  } finally {
    sourceDoc.destroy();
    targetDoc.destroy();
  }
}

export class WorkspaceTransformService extends Service {
  constructor(
    private readonly factory: WorkspaceFactoryService,
    private readonly destroy: WorkspaceDestroyService,
  ) {
    super();
  }

  /**
   * Transform a local workspace into a cloud workspace.
   *
   * Client-side `systemDocKind`, `rootOverviewDocId`, `docKindProjectionVersion`,
   * folder `overviewDocId`, and local `isTemplate` projections are stripped from
   * copied Yjs documents because the server owns those classifications in SQL
   * and projects them back into Yjs. Local overview documents are excluded from
   * ordinary content pages and recreated through `createOverviewDocument`;
   * local templates are promoted via `setDocumentMetadata` only after the new
   * cloud workspace has synced those documents to the server.
   *
   * @param accountId - all local user data will be transformed to this account
   */
  transformLocalToCloud = async (
    local: Workspace,
    accountId: string,
    flavour: string,
  ): Promise<WorkspaceMetadata> => {
    if (local.flavour !== "local") {
      throw new Error(
        "Only local workspace can be transformed to cloud workspace",
      );
    }

    const localDocStorage = local.engine.doc.storage;
    const localDocList = Array.from(local.docCollection.docs.keys());
    const localTemplateDocIds = new Set<string>();
    const copiedDocIds = new Set<string>();
    const localOverviewDocIds = new Set<string>();
    const localOverviewTargets: LocalOverviewTarget[] = [];
    const localOverviewBinaries = new Map<string, Uint8Array>();

    const newMetadata = await this.factory.create(
      flavour,
      async (docCollection, blobStorage, docStorage) => {
        // Transform DB docs first while capturing local folder `overviewDocId`
        // and `docProperties.isTemplate` projections before copying pages.
        const dbReport = await transformWorkspaceDBLocalToCloud(
          local.id,
          docCollection.id,
          localDocStorage,
          docStorage,
          accountId,
        );
        for (const docId of dbReport?.templateDocIds ?? []) {
          localTemplateDocIds.add(docId);
        }
        for (const binding of dbReport?.folderOverviewDocIds ?? []) {
          if (binding.overviewDocId) {
            localOverviewDocIds.add(binding.overviewDocId);
            localOverviewTargets.push({
              folderId: binding.folderId,
              sourceDocId: binding.overviewDocId,
            });
          }
        }

        const rootDocBinary = (
          await localDocStorage.getDoc(local.docCollection.doc.guid)
        )?.bin;

        if (rootDocBinary) {
          applyUpdate(docCollection.doc, rootDocBinary);
          // Strip local-only technical projections before the cloud root syncs
          // so server-owned `doc_kind` and overview ownership remain authoritative.
          docCollection.doc.transact(() => {
            const meta = docCollection.doc.getMap("meta");
            const rootOverview = meta.get("rootOverviewDocId");
            if (typeof rootOverview === "string" && rootOverview.trim()) {
              const trimmed = rootOverview.trim();
              localOverviewDocIds.add(trimmed);
              localOverviewTargets.unshift({
                folderId: null,
                sourceDocId: trimmed,
              });
            }
            meta.delete("rootOverviewDocId");
            meta.delete("docKindProjectionVersion");
            const pages = meta.get("pages");
            if (pages instanceof YArray) {
              const overviewIndices: number[] = [];
              for (let i = 0; i < pages.length; i++) {
                const entry = pages.get(i);
                if (!(entry instanceof YMap)) continue;
                const docId = entry.get("id");
                const systemDocKind = entry.get("systemDocKind");
                if (typeof docId === "string") {
                  if (systemDocKind === "overview") {
                    localOverviewDocIds.add(docId);
                  } else if (systemDocKind === "template") {
                    localTemplateDocIds.add(docId);
                  }
                  if (localOverviewDocIds.has(docId)) {
                    overviewIndices.push(i);
                    continue;
                  }
                }
                if (entry.has("systemDocKind")) {
                  entry.delete("systemDocKind");
                }
              }
              // Remove local overview entries from `meta.pages` so they never
              // leak into the cloud workspace as ordinary `content` documents.
              for (let idx = overviewIndices.length - 1; idx >= 0; idx--) {
                pages.delete(overviewIndices[idx]!, 1);
              }
            }
          });
        }

        for (const docId of localOverviewDocIds) {
          localTemplateDocIds.delete(docId);
        }

        for (const subdocId of localDocList) {
          const subdocBinary = (await localDocStorage.getDoc(subdocId))?.bin;
          if (!subdocBinary) continue;
          if (localOverviewDocIds.has(subdocId)) {
            localOverviewBinaries.set(subdocId, subdocBinary);
            continue;
          }
          const doc = docCollection.getDoc(subdocId);
          if (doc) {
            const spaceDoc = doc.spaceDoc;
            doc.load();
            applyUpdate(spaceDoc, subdocBinary);
            copiedDocIds.add(subdocId);
          }
        }

        const blobList = await local.engine.blob.storage.list();

        for (const { key } of blobList) {
          const blob = await local.engine.blob.storage.get(key);
          if (blob) {
            await blobStorage.set(blob);
          }
        }
      },
    );

    // Only promote templates that were actually copied into the new cloud
    // workspace; stale `db$docProperties` rows for previously deleted local
    // docs must never hang `waitForSynced`.
    for (const docId of localTemplateDocIds) {
      if (!copiedDocIds.has(docId)) {
        localTemplateDocIds.delete(docId);
      }
    }

    if (localTemplateDocIds.size > 0 || localOverviewTargets.length > 0) {
      const serversService = this.framework.getOptional(ServersService);
      const server = serversService?.server$(flavour).value;
      const repo = this.framework.getOptional(WorkspaceRepositoryService);
      if (server && repo) {
        const opened = repo.open({ metadata: newMetadata });
        try {
          const waitSync = async (docId: string) => {
            await opened.workspace.engine.doc.waitForSynced(
              docId,
              AbortSignal.timeout(CLOUD_TRANSFORM_SYNC_TIMEOUT_MS),
            );
          };
          await waitSync(newMetadata.id);
          if (localOverviewTargets.some((target) => target.folderId !== null)) {
            await waitSync("db$folders");
          }
          for (const docId of localTemplateDocIds) {
            try {
              await waitSync(docId);
              await server.gql({
                query: setDocumentMetadataMutation,
                variables: {
                  workspaceId: newMetadata.id,
                  docId,
                  input: {
                    templateState: "managed",
                    templateOrigin: "custom",
                  },
                },
              });
            } catch (error) {
              console.warn(
                `Failed to restore template state for ${docId} during cloud transform`,
                error,
              );
            }
          }
          for (const target of localOverviewTargets) {
            try {
              const created = await server.gql({
                query: createOverviewDocumentMutation,
                variables: {
                  workspaceId: newMetadata.id,
                  folderId: target.folderId,
                },
              });
              const newOverviewDocId =
                created.createOverviewDocument.overview.resource.id;
              const sourceBin = localOverviewBinaries.get(target.sourceDocId);
              if (sourceBin && sourceBin.byteLength > 0) {
                const releasePriority =
                  opened.workspace.engine.doc.addPriority?.(
                    newOverviewDocId,
                    10,
                  );
                try {
                  await waitSync(newOverviewDocId);
                  const seedRecord =
                    await opened.workspace.engine.doc.storage.getDoc(
                      newOverviewDocId,
                    );
                  const diff = buildOverviewReplacementDiff(
                    seedRecord?.bin,
                    sourceBin,
                  );
                  if (diff && diff.byteLength > 0) {
                    await opened.workspace.engine.doc.storage.pushDocUpdate({
                      docId: newOverviewDocId,
                      bin: diff,
                    });
                    await waitSync(newOverviewDocId);
                  }
                } finally {
                  releasePriority?.();
                }
              }
            } catch (error) {
              console.warn(
                `Failed to restore overview for folder ${target.folderId ?? "root"} during cloud transform`,
                error,
              );
            }
          }
        } finally {
          opened.dispose();
        }
      }
    }

    await this.destroy.deleteWorkspace(local.meta);

    return newMetadata;
  };
}
