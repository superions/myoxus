import { Entity, LiveData } from "@myoxus/infra";
import { map } from "rxjs";

import type { DocsStore } from "../stores/docs";
import { primaryModeToEditorMode, type DocumentPrimaryMode } from "../types";
import { DocRecord } from "./record";

export class DocRecordList extends Entity {
  constructor(private readonly store: DocsStore) {
    super();
  }

  private readonly pool = new Map<string, DocRecord>();
  private readonly docSelectors = new Map<
    string,
    LiveData<DocRecord | undefined>
  >();

  public readonly docsMap$ = LiveData.from<Map<string, DocRecord>>(
    this.store.watchDocIds().pipe(
      map(
        (ids) =>
          new Map(
            ids.map((id) => {
              const exists = this.pool.get(id);
              if (exists) {
                return [id, exists];
              }
              const record = this.framework.createEntity(DocRecord, { id });
              this.pool.set(id, record);
              return [id, record];
            }),
          ),
      ),
    ),
    new Map(),
  );

  public readonly docs$ = this.docsMap$.selector((d) => Array.from(d.values()));

  public readonly trashDocs$ = LiveData.from<DocRecord[]>(
    this.store.watchTrashDocIds().pipe(
      map((ids) =>
        ids.map((id) => {
          const exists = this.pool.get(id);
          if (exists) {
            return exists;
          }
          const record = this.framework.createEntity(DocRecord, { id });
          this.pool.set(id, record);
          return record;
        }),
      ),
    ),
    [],
  );

  public readonly nonTrashDocsIds$ = LiveData.from<string[]>(
    this.store.watchNonTrashDocIds(),
    [],
  );

  public readonly isReady$ = LiveData.from(
    this.store.watchDocListReady(),
    false,
  );

  public doc$(id: string) {
    let selector = this.docSelectors.get(id);
    if (!selector) {
      selector = this.docsMap$.selector((map) => map.get(id));
      this.docSelectors.set(id, selector);
    }
    return selector;
  }

  public setPrimaryMode(id: string, mode: DocumentPrimaryMode) {
    return this.store.setDocPrimaryModeSetting(id, mode);
  }

  public getPrimaryMode(id: string) {
    return this.store.getDocPrimaryModeSetting(id);
  }

  public togglePrimaryMode(id: string) {
    const mode: DocumentPrimaryMode =
      primaryModeToEditorMode(this.getPrimaryMode(id)) === "edgeless"
        ? "page"
        : "edgeless";
    this.setPrimaryMode(id, mode);
    return this.getPrimaryMode(id);
  }

  public primaryMode$(id: string) {
    return LiveData.from(
      this.store.watchDocPrimaryModeSetting(id),
      this.getPrimaryMode(id),
    );
  }
}
