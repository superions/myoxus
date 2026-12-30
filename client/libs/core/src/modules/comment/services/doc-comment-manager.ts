import { ObjectPool, Service } from "@myoxus/infra";
import type { Store } from "@virgultum/core/store";

import { DocCommentEntity } from "../entities/doc-comment";

type DocId = string;

export class DocCommentManagerService extends Service {
  private readonly pool = new ObjectPool<DocId, DocCommentEntity>({
    onDelete: (entity) => {
      entity.dispose();
    },
  });

  get(storeOrDocId: Store | string) {
    const docId =
      typeof storeOrDocId === "string" ? storeOrDocId : storeOrDocId.id;
    const ref =
      this.pool.get(docId) ??
      this.pool.put(
        docId,
        this.framework.createEntity(DocCommentEntity, { docId }),
      );
    if (typeof storeOrDocId !== "string") {
      ref.obj.documentStore = storeOrDocId;
    }
    return ref;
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
