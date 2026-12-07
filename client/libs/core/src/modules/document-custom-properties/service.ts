// SPDX-FileCopyrightText: 2026-present Daniel Scharf and Myoxus contributors
// SPDX-License-Identifier: AGPL-3.0-or-later

import {
  documentCustomPropertiesQuery,
  DocumentCustomPropertyValueType,
  updateDocumentCustomPropertiesMutation,
  workspaceDocumentAliasesQuery,
} from "@myoxus/graphql";
import { LiveData, Service } from "@myoxus/infra";

import { DocumentLifecycleStore } from "../doc/stores/document-lifecycle";
import { GraphQLService } from "../server/services/graphql";
import { WorkspaceServerService } from "../server/services/workspace-server";
import { WorkspaceService } from "../workspace/services/workspace";

export interface DocumentCustomPropertyItem {
  readonly key: string;
  readonly valueType: DocumentCustomPropertyValueType;
  readonly textValue?: string | null;
  readonly numberValue?: number | null;
  readonly boolValue?: boolean | null;
  readonly dateValue?: string | null;
  readonly listValues?: readonly string[] | null;
}

export interface DocumentCustomPropertiesRecord {
  readonly docId: string;
  readonly externalId: string;
  readonly aliases: readonly string[];
  readonly properties: readonly DocumentCustomPropertyItem[];
  readonly updatedAt: string;
}

const WORKSPACE_ALIASES_TTL_MS = 30_000;

function toPropertyInput(item: DocumentCustomPropertyItem): {
  key: string;
  valueType: DocumentCustomPropertyValueType;
  textValue?: string | null;
  numberValue?: number | null;
  boolValue?: boolean | null;
  dateValue?: string | null;
  listValues: string[] | undefined;
} {
  switch (item.valueType) {
    case DocumentCustomPropertyValueType.Text:
      return {
        key: item.key,
        valueType: item.valueType,
        textValue: item.textValue ?? "",
        listValues: undefined,
      };
    case DocumentCustomPropertyValueType.Number:
      return {
        key: item.key,
        valueType: item.valueType,
        numberValue: item.numberValue ?? 0,
        listValues: undefined,
      };
    case DocumentCustomPropertyValueType.Checkbox:
      return {
        key: item.key,
        valueType: item.valueType,
        boolValue: Boolean(item.boolValue),
        listValues: undefined,
      };
    case DocumentCustomPropertyValueType.Date:
      return {
        key: item.key,
        valueType: item.valueType,
        dateValue: item.dateValue ?? "",
        listValues: undefined,
      };
    case DocumentCustomPropertyValueType.List:
      return {
        key: item.key,
        valueType: item.valueType,
        listValues: [...(item.listValues ?? [])],
      };
  }
}

export function normalizeCustomPropertyKey(raw: string): string {
  return raw.trim();
}

export function normalizeAliasList(aliases: readonly string[]): string[] {
  const seen = new Set<string>();
  const result: string[] = [];
  for (const raw of aliases) {
    const trimmed = raw.trim();
    if (!trimmed) continue;
    const lowered = trimmed.toLocaleLowerCase();
    if (seen.has(lowered)) continue;
    seen.add(lowered);
    result.push(trimmed);
  }
  return result;
}

export class DocumentCustomPropertiesService extends Service {
  private readonly records$ = new LiveData<
    ReadonlyMap<string, DocumentCustomPropertiesRecord>
  >(new Map());

  readonly workspaceAliases$ = new LiveData<
    ReadonlyMap<string, readonly string[]>
  >(new Map());

  private aliasesLoadedAt = 0;
  private aliasesInFlight: Promise<void> | null = null;
  private readonly docInFlight = new Map<
    string,
    Promise<DocumentCustomPropertiesRecord | null>
  >();

  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly workspaceServerService: WorkspaceServerService,
    private readonly documentLifecycle: DocumentLifecycleStore,
  ) {
    super();
  }

  private get graphqlService(): GraphQLService | null {
    if (this.workspaceService.workspace.flavour === "local") return null;
    return (
      this.workspaceServerService.server?.scope.get(GraphQLService) ?? null
    );
  }

  watchDoc$(docId: string): LiveData<DocumentCustomPropertiesRecord | null> {
    return this.records$.map((map) => map.get(docId) ?? null);
  }

  watchLifecycleState$(docId: string) {
    return this.documentLifecycle.state$(docId);
  }

  getDoc(docId: string): DocumentCustomPropertiesRecord | null {
    return this.records$.value.get(docId) ?? null;
  }

  getAliasesForDoc(docId: string): readonly string[] {
    return this.workspaceAliases$.value.get(docId) ?? [];
  }

  private storeRecord(
    requestedDocId: string,
    record: DocumentCustomPropertiesRecord,
  ) {
    const nextRecords = new Map(this.records$.value);
    nextRecords.set(requestedDocId, record);
    nextRecords.set(record.docId, record);
    if (record.externalId) {
      nextRecords.set(record.externalId, record);
    }
    this.records$.next(nextRecords);

    const nextAliases = new Map(this.workspaceAliases$.value);
    const aliases = [...record.aliases];
    const apply = (id: string) => {
      if (!id) return;
      if (aliases.length > 0) nextAliases.set(id, aliases);
      else nextAliases.delete(id);
    };
    apply(requestedDocId);
    apply(record.docId);
    apply(record.externalId);
    this.workspaceAliases$.next(nextAliases);
  }

  async loadDoc(
    docId: string,
    options: { force?: boolean } = {},
  ): Promise<DocumentCustomPropertiesRecord | null> {
    const gql = this.graphqlService;
    if (!gql) return null;
    if (this.documentLifecycle.state$(docId).value !== "available") {
      return this.getDoc(docId);
    }
    if (!options.force) {
      const existing = this.getDoc(docId);
      if (existing) return existing;
      const inflight = this.docInFlight.get(docId);
      if (inflight) return inflight;
    }

    const request = gql
      .gql({
        query: documentCustomPropertiesQuery,
        variables: {
          workspaceId: this.workspaceService.workspace.id,
          docId,
        },
        context: {
          signal: this.documentLifecycle.requestSignal(docId),
        },
      })
      .then((res) => {
        const raw = res.workspace?.documentCustomProperties;
        if (!raw) return null;
        const record: DocumentCustomPropertiesRecord = {
          docId: raw.docId,
          externalId: raw.externalId,
          aliases: [...raw.aliases],
          properties: raw.properties.map((prop) => ({
            key: prop.key,
            valueType: prop.valueType,
            textValue: prop.textValue ?? null,
            numberValue: prop.numberValue ?? null,
            boolValue: prop.boolValue ?? null,
            dateValue: prop.dateValue ?? null,
            listValues: prop.listValues ? [...prop.listValues] : null,
          })),
          updatedAt: String(raw.updatedAt ?? ""),
        };
        this.storeRecord(docId, record);
        return record;
      })
      .finally(() => {
        if (this.docInFlight.get(docId) === request) {
          this.docInFlight.delete(docId);
        }
      });

    this.docInFlight.set(docId, request);
    return request;
  }

  async saveDoc(
    docId: string,
    aliases: readonly string[],
    properties: readonly DocumentCustomPropertyItem[],
  ): Promise<DocumentCustomPropertiesRecord> {
    const gql = this.graphqlService;
    if (!gql) {
      throw new Error("Server connection unavailable");
    }

    const normalizedAliases = normalizeAliasList(aliases);
    const normalizedProperties = properties
      .map((prop) => ({
        ...prop,
        key: normalizeCustomPropertyKey(prop.key),
      }))
      .filter((prop) => prop.key.length > 0);

    const res = await gql.gql({
      query: updateDocumentCustomPropertiesMutation,
      variables: {
        input: {
          workspaceId: this.workspaceService.workspace.id,
          docId,
          aliases: normalizedAliases,
          properties: normalizedProperties.map(toPropertyInput),
        },
      },
      context: {
        signal: this.documentLifecycle.requestSignal(docId),
      },
    });

    const raw = res.updateDocumentCustomProperties;
    const record: DocumentCustomPropertiesRecord = {
      docId: raw.docId,
      externalId: raw.externalId,
      aliases: [...raw.aliases],
      properties: raw.properties.map((prop) => ({
        key: prop.key,
        valueType: prop.valueType,
        textValue: prop.textValue ?? null,
        numberValue: prop.numberValue ?? null,
        boolValue: prop.boolValue ?? null,
        dateValue: prop.dateValue ?? null,
        listValues: prop.listValues ? [...prop.listValues] : null,
      })),
      updatedAt: String(raw.updatedAt ?? ""),
    };
    this.storeRecord(docId, record);
    return record;
  }

  async ensureWorkspaceAliasesLoaded(
    options: { force?: boolean } = {},
  ): Promise<void> {
    const gql = this.graphqlService;
    if (!gql) return;
    const now = Date.now();
    if (
      !options.force &&
      this.aliasesLoadedAt > 0 &&
      now - this.aliasesLoadedAt < WORKSPACE_ALIASES_TTL_MS
    ) {
      return;
    }
    if (this.aliasesInFlight) {
      return this.aliasesInFlight;
    }

    const request = gql
      .gql({
        query: workspaceDocumentAliasesQuery,
        variables: {
          workspaceId: this.workspaceService.workspace.id,
        },
      })
      .then((res) => {
        const entries = res.workspace?.workspaceDocumentAliases ?? [];
        const next = new Map<string, readonly string[]>();
        for (const entry of entries) {
          if (entry.aliases.length === 0) continue;
          const aliases = [...entry.aliases];
          next.set(entry.docId, aliases);
          if (entry.externalId) {
            next.set(entry.externalId, aliases);
          }
        }
        this.workspaceAliases$.next(next);
        this.aliasesLoadedAt = Date.now();
      })
      .catch(() => {
        // Non-blocking enrichment for Quick Switcher and Wikilink autocomplete.
      })
      .finally(() => {
        if (this.aliasesInFlight === request) {
          this.aliasesInFlight = null;
        }
      });

    this.aliasesInFlight = request;
    return request;
  }
}
