import {
  ObjectPool,
  type RcRef,
  Service,
  useService,
  useServiceOptional,
} from "@myoxus/infra";
import { useEffect, useState } from "react";

import type { DocService } from "../../doc";
import { ShareInfo } from "../entities/share-info";

/** Workspace-scoped `docId`-keyed `ShareInfo` factory usable outside `DocScope`. */
export class ShareInfoManagerService extends Service {
  private readonly pool = new ObjectPool<string, ShareInfo>({
    onDelete: (entity) => {
      entity.dispose();
    },
  });

  get(docId: string): RcRef<ShareInfo> {
    const existing = this.pool.get(docId);
    if (existing) {
      return existing;
    }
    const entity = this.framework.createEntity(ShareInfo);
    entity.setDocId(docId);
    return this.pool.put(docId, entity);
  }

  override dispose(): void {
    if (this.pool.timeoutToGc) {
      clearTimeout(this.pool.timeoutToGc);
      this.pool.timeoutToGc = null;
    }
    for (const { obj } of this.pool.objects.values()) {
      obj.dispose();
    }
    this.pool.objects.clear();
    super.dispose();
  }
}

export class ShareInfoService extends Service {
  private readonly ref: RcRef<ShareInfo>;
  readonly docId: string;

  constructor(manager: ShareInfoManagerService, docService: DocService) {
    super();
    this.docId = docService.doc.id;
    this.ref = manager.get(this.docId);
  }

  get shareInfo(): ShareInfo {
    return this.ref.obj;
  }

  override dispose(): void {
    this.ref.release();
    super.dispose();
  }
}

function useOptionalLegacyShareInfo(): ShareInfoService | undefined {
  try {
    return useService(ShareInfoService);
  } catch {
    return undefined;
  }
}

/**
 * Resolves `ShareInfo` for `docId` via `DocScope` (`ShareInfoService`) or
 * `WorkspaceScope` (`ShareInfoManagerService`), compatible with unit-test mocks.
 */
export function useShareInfo(docId: string): ShareInfo | null {
  const manager = useServiceOptional(ShareInfoManagerService);
  const legacyService = useOptionalLegacyShareInfo();
  const [managed, setManaged] = useState<ShareInfo | null>(null);

  const useLegacy = Boolean(
    legacyService &&
    (!docId ||
      !manager ||
      legacyService.docId === undefined ||
      legacyService.docId === docId),
  );

  useEffect(() => {
    if (useLegacy || !manager || !docId) {
      setManaged(null);
      return;
    }
    const ref = manager.get(docId);
    setManaged(ref.obj);
    return () => {
      ref.release();
      setManaged(null);
    };
  }, [docId, manager, useLegacy]);

  if (useLegacy && legacyService) {
    return legacyService.shareInfo;
  }
  return managed;
}
