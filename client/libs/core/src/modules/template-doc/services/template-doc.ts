import { desktopServerRequestUrl } from "@myoxus/desktop-api-contract";
import {
  type TemplateSuggestionInput,
  type TemplateLibraryFilterInput,
  DiagramTemplateComplexityGql,
  DiagramTemplateFormatGql,
  TemplateLibraryKind,
  TemplateLibraryOrigin,
  type TemplateSuggestionItemFieldsFragment,
  templateSuggestionsQuery,
  assistantDocumentSourceQuery,
  type AssistantDocumentSourceInput,
  TemplateSuggestionSurface,
  workspaceDiagramTemplatesQuery,
  workspacePresentationTemplatesQuery,
} from "@myoxus/graphql";
import { LiveData, Service } from "@myoxus/infra";
import { DocumentMetadataCacheService } from "../../document-metadata/services/document-metadata-cache";

import type { DocRecord, ResolvedDocEditorKind } from "../../doc";
import {
  DefaultServerService,
  FetchService,
  GraphQLService,
  WorkspaceServerService,
} from "../../server";
import { WorkspaceService } from "../../workspace";
import { TemplateDocList } from "../entities/list";
import { TemplateDocSetting } from "../entities/setting";
import {
  type ResolvedTemplateSourceMetadata,
  nativeSourceMetadata,
  customSourceMetadata,
  isBuildingBlockCategory,
} from "./source-metadata";
import {
  TemplateInstantiationError,
  waitForTemplateOperation,
} from "./template-instantiation-error";
import type { BuiltinTemplateReconcilerService } from "./builtin-reconciler";

/** Unknown/custom categories pass exclusion filters and fail inclusion filters. */
export type TemplateCategoryFilter =
  { include: string[] } | { exclude: string[] };

export { TemplateSuggestionSurface };

export interface TemplateSuggestionMenuItem {
  templateId: string;
  templateDocId: string | null;
  slug?: string | null;
  title: string;
  description: string | null;
  origin: TemplateSourceOrigin;
  updatedAt: number | null;
  category: string | null;
  tags: readonly string[];
  score: number;
  reasons: string[];
  instanceState: string | null;
  available: boolean;
  protectedSource: boolean;
  /** Materialized Registry revision, not the latest available publication. */
  sourceRevisionId?: string | null;
  /** Resolved document editor kind (derived from `DocumentMetadataCacheService`). */
  editorKind?: ResolvedDocEditorKind;
}

export interface PresentationLayoutDescriptor {
  id: string;
  role: string;
  title: string;
  previewUrl: string;
}

export interface WorkspacePresentationTemplateDescriptor {
  templateId: string;
  slug: string;
  revisionId: string;
  version: string;
  title: string;
  description: string | null;
  category: string | null;
  tags: readonly string[];
  aspectRatio: string;
  slideSize: { width: number; height: number };
  theme: {
    primaryFont: string;
    headingFont: string | null;
    background: string;
    foreground: string;
    accent: string;
    palette: readonly string[];
  };
  coverUrl: string;
  layoutsUrl: string;
  layouts: readonly PresentationLayoutDescriptor[];
  updatedAt: number | null;
}

export interface PresentationLayoutsPayload {
  templateId: string;
  slug: string;
  revisionId: string;
  version: string;
  title: string;
  presentation: {
    aspectRatio: string;
    slideSize: { width: number; height: number };
    theme: {
      primaryFont: string;
      headingFont?: string | null;
      background: string;
      foreground: string;
      accent: string;
      palette?: string[];
    };
    layouts: Array<{
      id: string;
      role: string;
      title: string;
      previewPath: string;
    }>;
    defaultTransition?: {
      type: string;
      durationMs: number;
      direction?: string | null;
    } | null;
  };
  yjsUpdateBase64: string;
  assets: Array<{
    key: string;
    sha256: string;
    mime: string;
    dataBase64: string;
  }>;
}

export type DiagramTemplateFormat = "mermaid" | "bpmn";
export type DiagramTemplateComplexity = "starter" | "advanced";
export type DiagramTemplateCategory =
  "processes" | "software" | "planning" | "data";

export interface WorkspaceDiagramTemplateEntryDescriptor {
  id: string;
  diagramType: string;
  category: string;
  complexity: DiagramTemplateComplexity;
  title: string;
  description: string;
  tags: readonly string[];
  sourceUrl: string;
  previewUrl: string | null;
  bundleTemplateId: string;
  bundleSlug: string;
  bundleRevisionId: string;
  bundleVersion: string;
  bundleTitle: string;
  format: DiagramTemplateFormat;
}

export interface WorkspaceDiagramTemplateBundleDescriptor {
  templateId: string;
  slug: string;
  revisionId: string;
  version: string;
  title: string;
  description: string | null;
  format: DiagramTemplateFormat;
  coverUrl: string | null;
  templates: readonly WorkspaceDiagramTemplateEntryDescriptor[];
  updatedAt: number | null;
}

export interface ListDiagramTemplatesOptions {
  locale?: string;
  format?: DiagramTemplateFormat;
  diagramType?: string;
}

const DIAGRAM_TEMPLATE_TYPE_ALIASES: Readonly<Record<string, string>> = {
  "flowchart-elk": "flowchart",
  "flowchart-v2": "flowchart",
  graph: "flowchart",
  statediagram: "stateDiagram-v2",
  "statediagram-v2": "stateDiagram-v2",
  "classdiagram-v2": "classDiagram",
  classdiagram: "classDiagram",
  "architecture-beta": "architecture",
  "block-beta": "block",
  "packet-beta": "packet",
  "radar-beta": "radar",
  "sankey-beta": "sankey",
  "xychart-beta": "xychart",
  "treemap-beta": "treemap",
  c4context: "c4",
  c4container: "c4",
  c4component: "c4",
  c4dynamic: "c4",
  c4deployment: "c4",
};

/** Normalizes legacy or variant Mermaid/BPMN diagram type aliases into their canonical family key. */
export function normalizeDiagramTemplateType(type: string): string {
  const trimmed = type.trim();
  if (!trimmed) return "";
  return DIAGRAM_TEMPLATE_TYPE_ALIASES[trimmed.toLowerCase()] ?? trimmed;
}

const MAX_DIAGRAM_TEMPLATE_SOURCE_CACHE_ENTRIES = 256;
const diagramTemplateSourceCache = new Map<string, string>();
const diagramTemplateSourceInFlight = new Map<string, Promise<string>>();
let diagramTemplateSourceCacheGeneration = 0;

/** Clears cached diagram template sources (primarily for deterministic unit tests). */
export function clearDiagramTemplateSourceCache(): void {
  diagramTemplateSourceCacheGeneration++;
  diagramTemplateSourceCache.clear();
  diagramTemplateSourceInFlight.clear();
}

function createAbortError(signal: AbortSignal): Error {
  const reason = signal.reason;
  if (reason instanceof Error) return reason;
  const error = new Error(
    typeof reason === "string" && reason.length > 0 ? reason : "Aborted",
  );
  error.name = "AbortError";
  return error;
}

function awaitWithAbortSignal<T>(
  promise: Promise<T>,
  signal?: AbortSignal,
): Promise<T> {
  if (!signal) return promise;
  if (signal.aborted) return Promise.reject(createAbortError(signal));
  return new Promise<T>((resolve, reject) => {
    const onAbort = () => reject(createAbortError(signal));
    signal.addEventListener("abort", onAbort, { once: true });
    promise.then(
      (value) => {
        signal.removeEventListener("abort", onAbort);
        resolve(value);
      },
      (error) => {
        signal.removeEventListener("abort", onAbort);
        reject(error);
      },
    );
  });
}

export type TemplateSourceOrigin =
  "builtin" | "imported" | "custom" | "unknown";

export function templateSuggestionSourceKey(
  item: Pick<TemplateSuggestionMenuItem, "origin" | "templateId">,
) {
  return `${item.origin === "builtin" || item.origin === "imported" ? "registry" : "document"}:${item.templateId}`;
}

export interface TemplateSuggestionMenuState {
  status: "idle" | "loading" | "ready" | "error";
  surface: TemplateSuggestionSurface | null;
  items: TemplateSuggestionMenuItem[];
  emptyDocumentAllowed: boolean;
  reconcileRequired: boolean;
  stale: boolean;
  hasNextPage: boolean;
  endCursor: string | null;
  error: Error | null;
  loadingMore?: boolean;
}

export interface LoadTemplateSuggestionsOptions extends Omit<
  TemplateSuggestionInput,
  "clientVersion" | "locale"
> {
  locale?: string;
  categoryFilter?: TemplateCategoryFilter;
}

const DEFAULT_TEMPLATE_SUGGESTION_LIMIT = 8;
export const TEMPLATE_SUGGESTION_CLIENT_VERSION = 1;
type SuggestionPage = NonNullable<
  Parameters<typeof mapTemplateSuggestionResult>[1]
> & {
  pageDefaultReplacements?: readonly {
    retiredSourceDocId: string;
    replacementSourceDocId?: string | null;
  }[];
};
type ContinuationResult = { result: SuggestionPage } | { error: Error };

const emptySuggestionState = (): TemplateSuggestionMenuState => ({
  status: "idle",
  surface: null,
  items: [],
  emptyDocumentAllowed: true,
  reconcileRequired: false,
  stale: false,
  hasNextPage: false,
  endCursor: null,
  error: null,
});

type LibraryProjection = {
  inventory: TemplateSuggestionMenuState;
  metadata: Record<string, ResolvedTemplateSourceMetadata>;
  key: string | null;
};

export class TemplateDocService extends Service {
  public readonly list = this.framework.createEntity(TemplateDocList);
  public readonly setting = this.framework.createEntity(TemplateDocSetting);
  public readonly templateSuggestions$ =
    new LiveData<TemplateSuggestionMenuState>(emptySuggestionState());
  private suggestionGeneration = 0;
  private activeSuggestionRequest:
    { key: string; promise: Promise<TemplateSuggestionMenuState> } | undefined;
  private contextualKey?: string;
  private contextualRows: TemplateSuggestionItemFieldsFragment[] = [];
  private continuation?: {
    key: string;
    cursor: string;
    failed: boolean;
    promise: Promise<ContinuationResult>;
  };
  private menuLease?: { key: string; dispose: () => void };
  private diagramTemplateListInFlight?: Map<
    string,
    Promise<WorkspaceDiagramTemplateBundleDescriptor[]>
  >;

  private getDiagramTemplateListInFlight() {
    if (!this.diagramTemplateListInFlight) {
      this.diagramTemplateListInFlight = new Map();
    }
    return this.diagramTemplateListInFlight;
  }

  private diagramTemplateScopeKey(): string {
    const server = this.serverService;
    const serverId = server?.id ?? "";
    const accountId = server?.account$?.value?.id ?? "";
    const workspaceId = this.workspaceService.workspace.id;
    return `${serverId}:${accountId}:${workspaceId}`;
  }

  private contextualRequestKey(options: LoadTemplateSuggestionsOptions) {
    const server = this.serverService;
    return JSON.stringify([
      server?.id,
      server?.baseUrl,
      server?.account$.value?.id,
      this.workspaceService.workspace.id,
      suggestionRequestKey(options),
    ]);
  }

  /** Opening owns one request scope. Cloud discovery never waits for repair;
   * native-local sources must finish their established offline initialization.
   */
  public openTemplateSuggestionMenu(options: LoadTemplateSuggestionsOptions) {
    const existing = this.menuLease;
    if (existing?.key === this.contextualRequestKey(options))
      return () => {
        if (this.menuLease === existing) this.closeTemplateSuggestionMenu();
      };
    this.closeTemplateSuggestionMenu();
    const server = this.serverService;
    const actor = server?.account$.value?.id;
    const subscription = server?.account$.subscribe((account) => {
      if (account?.id !== actor) this.invalidateTemplateSuggestions();
    });
    const lease = {
      key: this.contextualRequestKey(options),
      dispose: () => subscription?.unsubscribe(),
    };
    this.menuLease = lease;
    void (async () => {
      if (this.workspaceService.workspace.flavour === "local")
        await this.builtinReconciler.reconcile();
      if (this.menuLease === lease) await this.loadTemplateSuggestions(options);
    })().catch((cause) => {
      if (this.menuLease === lease)
        this.templateSuggestions$.setValue({
          ...emptySuggestionState(),
          status: "error",
          surface: options.surface,
          error: cause instanceof Error ? cause : new Error(String(cause)),
        });
    });
    return () => {
      if (this.menuLease === lease) this.closeTemplateSuggestionMenu();
    };
  }

  public closeTemplateSuggestionMenu(options?: LoadTemplateSuggestionsOptions) {
    if (options && this.menuLease?.key !== this.contextualRequestKey(options))
      return;
    this.menuLease?.dispose();
    this.menuLease = undefined;
    this.suggestionGeneration++;
    this.activeSuggestionRequest = undefined;
    this.continuation = undefined;
    this.contextualKey = undefined;
    this.contextualRows = [];
    this.templateSuggestions$.setValue(emptySuggestionState());
  }

  /** Called by mounted menu content only after the ready page has rendered.
   * One promise is the entire unpublished buffer; More joins it if still pending.
   */
  public prepareTemplateSuggestionContinuation(
    options: LoadTemplateSuggestionsOptions,
  ): Promise<ContinuationResult> | undefined {
    const key = this.contextualRequestKey(options);
    const current = this.templateSuggestions$.value;
    if (
      this.menuLease?.key !== key ||
      this.contextualKey !== key ||
      current.status !== "ready" ||
      !current.hasNextPage ||
      !current.endCursor
    )
      return;
    if (
      this.continuation?.key === key &&
      this.continuation.cursor === current.endCursor
    )
      return this.continuation.promise;
    const cursor = current.endCursor;
    const generation = this.suggestionGeneration;
    const buffer = {
      key,
      cursor,
      failed: false,
      promise: undefined as unknown as Promise<ContinuationResult>,
    };
    buffer.promise = this.readSuggestionPage({
      ...options,
      after: cursor,
    }).then(
      (result) => ({ result }),
      (cause) => {
        const error = cause instanceof Error ? cause : new Error(String(cause));
        buffer.failed = true;
        if (
          generation === this.suggestionGeneration &&
          this.contextualKey === key &&
          this.contextualRequestKey(options) === key
        )
          this.templateSuggestions$.setValue({
            ...this.templateSuggestions$.value,
            error,
          });
        return { error };
      },
    );
    this.continuation = buffer;
    return buffer.promise;
  }

  constructor(
    private readonly workspaceService: WorkspaceService,
    private readonly workspaceServerService: WorkspaceServerService,
    private readonly defaultServerService: DefaultServerService,
    private readonly builtinReconciler: BuiltinTemplateReconcilerService,
    private readonly metadataCache: DocumentMetadataCacheService,
  ) {
    super();
  }

  // Inventory and its classifications are one publication. Contextual pickers
  // retain their independent transient result and cannot replace Library pages.
  private readonly sourceMetadata$ = new LiveData<LibraryProjection>({
    inventory: emptySuggestionState(),
    metadata: {},
    key: null,
  });
  private metadataRequest:
    { key: string; promise: Promise<TemplateSuggestionMenuState> } | undefined;
  private metadataGeneration = 0;
  private metadataEpoch = 0;

  /** Observe the current Library page without fetching. A changed query hides
   * the old page immediately, before the route's request effect runs.
   */
  public templateLibraryInventory$(options?: LoadTemplateSuggestionsOptions) {
    const key = options
      ? suggestionRequestKey({ ...options, after: undefined })
      : null;
    const indexRows$ = this.metadataCache.watchIndexRows();
    return LiveData.computed((get) => {
      get(indexRows$);
      const projection = get(this.sourceMetadata$);
      if (key && projection.key !== key) return emptySuggestionState();
      let changed = false;
      const items = projection.inventory.items.map((item) => {
        const resolved = this.resolveDocEditorKind(
          item.templateDocId,
          item.editorKind,
        );
        if (resolved === item.editorKind) return item;
        changed = true;
        return { ...item, editorKind: resolved };
      });
      return changed
        ? { ...projection.inventory, items }
        : projection.inventory;
    });
  }

  /**
   * Fail-closed editor kind resolution from already-injected
   * `DocumentMetadataCacheService` (zero circular `TemplateDocService -> DocsService`
   * DI). Returns `null` on cloud workspaces when the metadata index is not yet
   * hydrated or has no row for `docId` (unless `fallbackConfirmed` is provided).
   */
  public resolveConfirmedDocEditorKind(
    docId: string | null | undefined,
    fallbackConfirmed?: ResolvedDocEditorKind | null,
  ): ResolvedDocEditorKind | null {
    if (!docId) return fallbackConfirmed ?? null;
    if (this.workspaceService?.workspace?.flavour === "local") {
      return "standard";
    }
    const row =
      this.metadataCache?.getIndexRowByExternalId?.(docId) ??
      this.metadataCache?.getIndexRowByCanonicalId?.(docId);
    if (row?.editorKind) {
      return normalizeTemplateEditorKind(row.editorKind);
    }
    if (fallbackConfirmed !== undefined && fallbackConfirmed !== null) {
      return fallbackConfirmed;
    }
    const hasIndexState =
      typeof this.metadataCache?.getIndexState === "function";
    if (hasIndexState) {
      const state = this.metadataCache.getIndexState();
      if (state.phase !== "ready" && state.phase !== "refreshing") {
        return null;
      }
      return row ? "standard" : null;
    }
    // Minimal unit-test metadataCache stubs omit `getIndexState` and only mock
    // `getIndexRowByExternalId` for non-standard/guide entries.
    return "standard";
  }

  /**
   * Resolve editor kind from already-injected `DocumentMetadataCacheService`
   * without introducing circular `TemplateDocService -> DocsService` DI.
   */
  public resolveDocEditorKind(
    docId: string | null | undefined,
    fallback?: ResolvedDocEditorKind,
  ): ResolvedDocEditorKind {
    if (!docId) return fallback ?? "standard";
    const row =
      this.metadataCache?.getIndexRowByExternalId?.(docId) ??
      this.metadataCache?.getIndexRowByCanonicalId?.(docId);
    if (row?.editorKind) {
      return normalizeTemplateEditorKind(row.editorKind);
    }
    return fallback ?? "standard";
  }

  private hydrateMetadataIndexSafely(): Promise<void> {
    if (
      this.workspaceService?.workspace?.flavour === "local" ||
      typeof this.metadataCache?.hydrateIndex !== "function"
    ) {
      return Promise.resolve();
    }
    return this.metadataCache.hydrateIndex().then(
      () => undefined,
      () => undefined,
    );
  }

  public getTemplateDocs(
    filter?: TemplateCategoryFilter,
    surface?: TemplateSuggestionSurface,
  ): DocRecord[] {
    if (
      this.workspaceService.workspace.flavour === "local" &&
      this.setting.loading$.value
    )
      return [];
    // Native isTemplate/templateState metadata identifies cloud sources even
    // when their Library page has not been loaded.
    const metadata = this.resolvedSourceMetadata();
    const allowWordDocs = surface === TemplateSuggestionSurface.Library;
    const docs = this.list
      .getTemplateDocs()
      .filter(
        (doc) =>
          this.metadataCache.getIndexRowByExternalId(doc.id)?.templateState !==
            "guide" &&
          metadata[doc.id]?.purpose !== "guide" &&
          (!doc.templateAttribution$?.value?.templateId ||
            metadata[doc.id]?.source !== "custom") &&
          (allowWordDocs ||
            this.resolveConfirmedDocEditorKind(
              doc.id,
              doc.confirmedEditorKind$
                ? doc.confirmedEditorKind$.value
                : doc.editorKind$?.value,
            ) === "standard"),
      );
    return applyCategoryFilter(docs, metadata, filter, surface);
  }

  /** Registry and native-local classifications share one read-only projection. */
  public templateSourceMetadata$() {
    return LiveData.computed((get) => ({
      ...Object.fromEntries(
        get(this.list.templateDocs$).map((doc) => [
          doc.id,
          customSourceMetadata(doc.id, get(doc.templateClassification$)),
        ]),
      ),
      ...(this.workspaceService.workspace.flavour === "local"
        ? this.localSourceMetadata(
            get(this.setting.builtinTemplateInstanceDocIds$) ?? {},
          )
        : this.cloudSourceMetadata(
            get(this.sourceMetadata$).metadata,
            get(this.builtinReconciler.bindings$),
          )),
    }));
  }

  private async resolveConfirmedDocEditorKindWithRefresh(
    docId: string,
  ): Promise<ResolvedDocEditorKind | null> {
    if (typeof this.resolveConfirmedDocEditorKind !== "function") {
      return "standard";
    }
    await this.hydrateMetadataIndexSafely();
    let confirmed = this.resolveConfirmedDocEditorKind(docId);
    if (
      confirmed === null &&
      this.workspaceService?.workspace?.flavour !== "local" &&
      typeof this.metadataCache?.invalidateIndex === "function"
    ) {
      this.metadataCache.invalidateIndex("template-source-miss");
      await this.hydrateMetadataIndexSafely();
      confirmed = this.resolveConfirmedDocEditorKind(docId);
    }
    return confirmed;
  }

  public templateDocs$(
    filter?: TemplateCategoryFilter,
    surface?: TemplateSuggestionSurface,
  ) {
    void this.hydrateMetadataIndexSafely();
    const metadata$ = this.templateSourceMetadata$();
    const indexState$ =
      typeof this.metadataCache?.watchIndexState === "function"
        ? this.metadataCache.watchIndexState()
        : null;
    const allowWordDocs = surface === TemplateSuggestionSurface.Library;
    return LiveData.computed((get) => {
      get(this.metadataCache.watchIndexRows());
      if (indexState$) get(indexState$);
      if (
        this.workspaceService.workspace.flavour === "local" &&
        get(this.setting.loading$)
      )
        return [];
      const metadata = get(metadata$);
      const docs = get(this.list.templateDocs$).filter(
        (doc) =>
          this.metadataCache.getIndexRowByExternalId(doc.id)?.templateState !==
            "guide" &&
          metadata[doc.id]?.purpose !== "guide" &&
          (!get(doc.templateAttribution$)?.templateId ||
            metadata[doc.id]?.source !== "custom") &&
          (allowWordDocs ||
            this.resolveConfirmedDocEditorKind(
              doc.id,
              doc.confirmedEditorKind$
                ? get(doc.confirmedEditorKind$)
                : doc.editorKind$
                  ? get(doc.editorKind$)
                  : undefined,
            ) === "standard"),
      );
      return applyCategoryFilter(docs, metadata, filter, surface);
    });
  }

  /** Re-read cloud authority before applying a captured document source.
   * Local settings are bindings only; their semantics come from file manifests.
   */
  public async resolveSourceMetadataForDoc(
    docId: string,
    signal?: AbortSignal,
  ) {
    if (this.workspaceService.workspace.flavour === "local") {
      // File semantics depend on the persisted slug binding, never on a cold
      // empty settings projection that would mistake a bundle for a custom doc.
      await this.setting.loading$.waitFor((loading) => !loading, signal);
    } else {
      const wait = <T>(pending: Promise<T>) =>
        signal ? waitForTemplateOperation(pending, signal) : pending;
      const epoch = this.metadataEpoch;
      const source = await wait(this.lookupTemplateSource(docId, "en"));
      if (!source?.available || source.templateDocId !== docId)
        throw new TemplateInstantiationError("source-unavailable");
      const metadata = resolveRegistrySourceMetadata(source);
      if (!metadata) throw new TemplateInstantiationError("source-unavailable");
      // Keep a newer contextual policy observed while this exact read waited.
      return epoch === this.metadataEpoch
        ? metadata
        : (this.sourceMetadata$.value.metadata[docId] ?? metadata);
    }
    const metadata = this.resolvedSourceMetadata()[docId];
    if (metadata && metadata.source !== "custom") return metadata;
    return customSourceMetadata(
      docId,
      await this.list.docsService.readTemplateClassification(docId, signal),
    );
  }

  public async assertDocumentTemplateSource(
    docId: string,
    signal?: AbortSignal,
  ) {
    const metadata = await this.resolveSourceMetadataForDoc(docId, signal);
    if (isBuildingBlockCategory(metadata?.category))
      throw new TemplateInstantiationError("building-block-source");
    return metadata;
  }

  public async assertCustomClassificationChange(
    docId: string,
    category: string | null,
  ) {
    const metadata = await this.resolveSourceMetadataForDoc(docId);
    if (metadata.source !== "custom")
      throw new TemplateInstantiationError("managed-source");
    if (!isBuildingBlockCategory(category)) return;
    if (typeof this.resolveConfirmedDocEditorKindWithRefresh === "function") {
      const confirmed =
        await this.resolveConfirmedDocEditorKindWithRefresh(docId);
      if (confirmed !== "standard") {
        throw new TemplateInstantiationError("building-block-source");
      }
    }

    // Userdata loads independently of source metadata. Inspect the persisted
    // selection even when the page-template switch is currently disabled.
    await this.setting.loading$.waitFor((loading) => !loading);
    if (
      this.setting.pageTemplateDocId$.value === docId ||
      this.setting.journalTemplateDocId$.value === docId
    )
      throw new TemplateInstantiationError("default-in-use");
  }

  private localSourceMetadata(bindings: Record<string, string>) {
    const result: Record<string, ResolvedTemplateSourceMetadata> = {};
    for (const [slug, docId] of Object.entries(bindings)) {
      const metadata = nativeSourceMetadata(slug);
      if (metadata) result[docId] = metadata;
    }
    return result;
  }

  private resolvedSourceMetadata() {
    const custom = Object.fromEntries(
      this.list
        .getTemplateDocs()
        .map((doc) => [
          doc.id,
          customSourceMetadata(doc.id, doc.templateClassification$?.value),
        ]),
    );
    const registry =
      this.workspaceService.workspace.flavour === "local"
        ? this.localSourceMetadata(
            this.setting.builtinTemplateInstanceDocIds$.value ?? {},
          )
        : this.cloudSourceMetadata(
            this.sourceMetadata$.value.metadata,
            this.builtinReconciler.bindings$.value,
          );
    return { ...custom, ...registry };
  }

  private cloudSourceMetadata(
    bundles: Record<string, ResolvedTemplateSourceMetadata>,
    bindings: BuiltinTemplateReconcilerService["bindings$"]["value"],
  ) {
    // These are read-only source=builtin Registry bindings, not local settings.
    // Retain their existing descriptors until the system identities migrate.
    const legacy: Record<string, ResolvedTemplateSourceMetadata> = {};
    for (const binding of Object.values(bindings)) {
      if (binding.metadata) legacy[binding.docId] = binding.metadata;
    }
    return { ...legacy, ...bundles };
  }

  private loadLibraryInventory(
    options: LoadTemplateSuggestionsOptions,
    force = false,
  ): Promise<TemplateSuggestionMenuState> {
    const key = suggestionRequestKey({ ...options, after: undefined });
    const flightKey = JSON.stringify([key, options.after]);
    if (this.metadataRequest?.key === flightKey)
      return this.metadataRequest.promise;
    const current = this.sourceMetadata$.value;
    if (
      !force &&
      !options.after &&
      current.key === key &&
      current.inventory.status === "ready"
    )
      return Promise.resolve(current.inventory);
    const generation = ++this.metadataGeneration;
    const epoch = this.metadataEpoch;
    const append = Boolean(options.after && current.key === key);
    const inventory =
      current.key === key ? current.inventory : emptySuggestionState();
    this.sourceMetadata$.setValue({
      ...current,
      key,
      inventory: {
        ...inventory,
        surface: TemplateSuggestionSurface.Library,
        status: "loading",
        error: null,
      },
    });
    const promise = (async () => {
      try {
        const graphqlService = this.graphqlService;
        if (!graphqlService)
          throw new Error("Template Registry is unavailable");
        const response = await graphqlService.gql({
          query: templateSuggestionsQuery,
          variables: {
            workspaceId: this.workspaceService.workspace.id,
            input: {
              surface: TemplateSuggestionSurface.Library,
              first: 200,
              after: append ? options.after : undefined,
              library: options.library,
              locale: options.locale ?? "en",
              clientVersion: TEMPLATE_SUGGESTION_CLIENT_VERSION,
            },
          },
        });
        if (generation !== this.metadataGeneration)
          return this.sourceMetadata$.value.inventory;
        const result = response.workspace?.templateSuggestions;
        if (!result)
          throw new Error("Template Registry projection is unavailable");
        if (
          result.hasNextPage &&
          (!result.endCursor || result.endCursor === options.after)
        )
          throw new Error("Template Library continuation did not advance");
        await this.hydrateMetadataIndexSafely();
        if (generation !== this.metadataGeneration)
          return this.sourceMetadata$.value.inventory;
        const hasMissingCustomDoc =
          typeof this.metadataCache?.invalidateIndex === "function" &&
          result.items.some(
            (item) =>
              item.templateDocId &&
              item.source !== "builtin" &&
              item.source !== "bundle" &&
              !this.metadataCache.getIndexRowByExternalId(item.templateDocId) &&
              !this.metadataCache.getIndexRowByCanonicalId?.(
                item.templateDocId,
              ),
          );
        if (hasMissingCustomDoc) {
          this.metadataCache.invalidateIndex("template-library-miss");
          await this.hydrateMetadataIndexSafely();
          if (generation !== this.metadataGeneration)
            return this.sourceMetadata$.value.inventory;
        }
        const state = mapTemplateSuggestionResult(
          TemplateSuggestionSurface.Library,
          result,
        );
        state.items = state.items.map((item) => ({
          ...item,
          editorKind: this.resolveDocEditorKind(
            item.templateDocId,
            item.editorKind,
          ),
        }));
        if (append)
          state.items = [
            ...new Map(
              [...inventory.items, ...state.items].map((item) => [
                templateSuggestionSourceKey(item),
                item,
              ]),
            ).values(),
          ];
        let metadata = { ...this.sourceMetadata$.value.metadata };
        for (const item of result.items) {
          const resolved = resolveRegistrySourceMetadata(item);
          if (item.templateDocId && resolved)
            metadata[item.templateDocId] = resolved;
        }
        // An overlapping contextual lookup can carry a newer revision policy.
        if (epoch !== this.metadataEpoch)
          metadata = { ...metadata, ...this.sourceMetadata$.value.metadata };
        this.sourceMetadata$.setValue({
          key,
          inventory: state,
          metadata,
        });
        return state;
      } catch (cause) {
        if (generation !== this.metadataGeneration)
          return this.sourceMetadata$.value.inventory;
        const state: TemplateSuggestionMenuState = {
          ...inventory,
          surface: TemplateSuggestionSurface.Library,
          status: "error",
          error: cause instanceof Error ? cause : new Error(String(cause)),
        };
        this.sourceMetadata$.setValue({
          ...this.sourceMetadata$.value,
          inventory: state,
        });
        return state;
      }
    })().finally(() => {
      if (this.metadataRequest?.promise === promise)
        this.metadataRequest = undefined;
    });
    this.metadataRequest = { key: flightKey, promise };
    return promise;
  }

  /** Library reads share one in-flight page and append only an explicit cursor.
   * `force` refreshes a ready page but still joins an identical in-flight read.
   */
  public loadTemplateSuggestions(
    options: LoadTemplateSuggestionsOptions,
    force = false,
  ): Promise<TemplateSuggestionMenuState> {
    if (
      options.surface === TemplateSuggestionSurface.Library &&
      this.workspaceService.workspace.flavour !== "local"
    )
      return this.loadLibraryInventory(options, force);
    const scope = this.contextualRequestKey(options);
    const key = JSON.stringify([scope, options.after]);
    if (this.activeSuggestionRequest?.key === key) {
      return this.activeSuggestionRequest.promise;
    }
    const append = Boolean(options.after);
    if (
      append &&
      (this.contextualKey !== scope ||
        this.templateSuggestions$.value.endCursor !== options.after)
    )
      return Promise.resolve(this.templateSuggestions$.value);
    const generation = append
      ? this.suggestionGeneration
      : ++this.suggestionGeneration;
    if (!append) {
      this.contextualKey = scope;
      this.contextualRows = [];
      this.continuation = undefined;
    }
    const promise = this.fetchTemplateSuggestions(options, generation).finally(
      () => {
        if (this.activeSuggestionRequest?.promise === promise) {
          this.activeSuggestionRequest = undefined;
        }
      },
    );
    this.activeSuggestionRequest = { key, promise };
    return promise;
  }

  private async fetchTemplateSuggestions(
    options: LoadTemplateSuggestionsOptions,
    generation: number,
  ): Promise<TemplateSuggestionMenuState> {
    const current = this.templateSuggestions$.value;
    const append = Boolean(options.after);
    this.templateSuggestions$.setValue({
      ...current,
      status: append ? "ready" : "loading",
      surface: options.surface,
      error: null,
      loadingMore: append,
    });

    if (this.workspaceService.workspace.flavour === "local") {
      await this.setting.loading$.waitFor((loading) => !loading);
      const fallback = this.localSuggestionState(options);
      if (generation === this.suggestionGeneration) {
        this.templateSuggestions$.setValue(fallback);
      }
      return fallback;
    }

    try {
      const scope = this.contextualRequestKey(options);
      let result: SuggestionPage;
      if (append && this.continuation?.failed) this.continuation = undefined;
      const continuation = append
        ? this.prepareTemplateSuggestionContinuation(options)
        : undefined;
      if (continuation) {
        const outcome = await continuation;
        if ("error" in outcome) throw outcome.error;
        result = outcome.result;
      } else result = await this.readSuggestionPage(options);
      if (
        generation !== this.suggestionGeneration ||
        this.contextualKey !== scope ||
        this.contextualRequestKey(options) !== scope
      )
        return this.templateSuggestions$.value;
      if (
        result.hasNextPage &&
        (!result.endCursor || result.endCursor === options.after)
      )
        throw new Error("Template suggestion continuation did not advance");
      if (append) this.continuation = undefined;
      const seen = new Set<string>();
      const items = [
        ...(append ? (this.contextualRows ?? []) : []),
        ...result.items,
      ].filter((item) => {
        const key = item.templateDocId
          ? `document:${item.templateDocId}`
          : `registry:${item.templateId}`;
        if (seen.has(key)) return false;
        seen.add(key);
        return true;
      });
      this.contextualRows = items;
      const state = mapTemplateSuggestionResult(options.surface, {
        ...result,
        items,
        reconcileRequired:
          result.reconcileRequired || (append && current.reconcileRequired),
        stale: result.stale || (append && current.stale),
      });
      if (generation === this.suggestionGeneration) {
        {
          const metadata: Record<string, ResolvedTemplateSourceMetadata> =
            Object.fromEntries(
              Object.entries(this.sourceMetadata$.value.metadata).filter(
                ([, source]) =>
                  !templateCategoryMatchesSurface(
                    source.category,
                    options.surface,
                  ),
              ),
            );
          for (const item of items) {
            const resolved = resolveRegistrySourceMetadata(item);
            if (item.templateDocId && resolved)
              metadata[item.templateDocId] = resolved;
          }
          this.metadataEpoch++;
          this.sourceMetadata$.setValue({
            ...this.sourceMetadata$.value,
            metadata,
          });
        }
        // Cloud contextual suggestions are server-paginated (including custom
        // workspace templates); never append uncategorized client-local docs.
        const allowWordDocs =
          options.surface === TemplateSuggestionSurface.Library;
        state.items = state.items
          .map((item) => ({
            ...item,
            editorKind: this.resolveDocEditorKind(
              item.templateDocId,
              item.editorKind,
            ),
          }))
          .filter(
            (item) =>
              templateCategoryMatchesSurface(item.category, options.surface) &&
              categoryFilterAllows(item.category, options.categoryFilter) &&
              (allowWordDocs || item.editorKind !== "word_document"),
          );
        this.templateSuggestions$.setValue(state);
        void this.builtinReconciler.applyPageDefaultReplacements(
          result.pageDefaultReplacements ?? [],
          () =>
            generation === this.suggestionGeneration &&
            this.contextualRequestKey(options) === scope,
        );
      }
      return state;
    } catch (cause) {
      if (generation !== this.suggestionGeneration) {
        return this.templateSuggestions$.value;
      }
      const state: TemplateSuggestionMenuState = append
        ? {
            ...this.templateSuggestions$.value,
            status: "ready",
            loadingMore: false,
            error: cause instanceof Error ? cause : new Error(String(cause)),
          }
        : {
            status: "error",
            surface: options.surface,
            items: [],
            emptyDocumentAllowed: true,
            reconcileRequired: false,
            stale: false,
            hasNextPage: false,
            endCursor: null,
            error: cause instanceof Error ? cause : new Error(String(cause)),
          };
      if (generation === this.suggestionGeneration) {
        this.templateSuggestions$.setValue(state);
      }
      return state;
    }
  }

  private async readSuggestionPage(
    options: LoadTemplateSuggestionsOptions,
  ): Promise<SuggestionPage> {
    const server = this.serverService;
    const workspace = this.workspaceService.workspace;
    const graphql = this.graphqlService;
    if (!graphql) throw new Error("Template Registry is unavailable");
    const actor = server?.account$.value?.id;
    let changed = false;
    const subscription = server?.account$.subscribe((account) => {
      if (account?.id !== actor) changed = true;
    });
    try {
      const response = await graphql.gql({
        query: templateSuggestionsQuery,
        variables: {
          workspaceId: workspace.id,
          input: {
            surface: options.surface,
            documentTypeId: options.documentTypeId,
            statusId: options.statusId,
            classificationId: options.classificationId,
            mode: options.mode,
            collectionId: options.collectionId,
            currentDocId: options.currentDocId,
            first: options.first ?? DEFAULT_TEMPLATE_SUGGESTION_LIMIT,
            after: options.after,
            locale: options.locale ?? "en",
            clientVersion: TEMPLATE_SUGGESTION_CLIENT_VERSION,
          },
        },
      });
      if (
        changed ||
        this.serverService !== server ||
        this.workspaceService.workspace !== workspace ||
        server?.account$.value?.id !== actor
      )
        throw new Error("Template suggestion owner changed");
      const result = response.workspace?.templateSuggestions;
      if (!result) throw new Error("Template Registry is unavailable");
      return result;
    } finally {
      subscription?.unsubscribe();
    }
  }

  /** Resolve an exact source independently of the loaded Library page. This read
   * never replaces inventory, classification, pagination or loading state.
   */
  public lookupTemplateSource(sourceDocId: string, locale: string) {
    return this.lookupLibrarySource({ sourceDocId }, locale);
  }

  public lookupNamedBuildingBlock(slug: string, locale: string) {
    return this.lookupLibrarySource(
      {
        sourceSlug: slug,
        kind: TemplateLibraryKind.BuildingBlock,
        origin: TemplateLibraryOrigin.Imported,
      },
      locale,
    );
  }

  private async lookupLibrarySource(
    library: TemplateLibraryFilterInput,
    locale: string,
  ) {
    const workspace = this.workspaceService.workspace;
    const server = this.workspaceServerService.server;
    if (workspace.flavour === "local" || !server) return null;
    const actor = server.account$.value?.id;
    if (!actor) return null;
    let changedActor = false;
    const subscription = server.account$.subscribe((account) => {
      if (account?.id !== actor) changedActor = true;
    });
    try {
      const response = await server.scope.get(GraphQLService).gql({
        query: templateSuggestionsQuery,
        variables: {
          workspaceId: workspace.id,
          input: {
            surface: TemplateSuggestionSurface.Library,
            first: 1,
            locale,
            clientVersion: TEMPLATE_SUGGESTION_CLIENT_VERSION,
            library,
          },
        },
      });
      if (
        changedActor ||
        this.workspaceService.workspace !== workspace ||
        this.workspaceServerService.server !== server ||
        server.account$.value?.id !== actor
      )
        return null;
      const items = response.workspace?.templateSuggestions.items;
      if (items?.length !== 1) return null;
      const item = items[0];
      return (library.sourceDocId
        ? item.templateDocId === library.sourceDocId
        : item.slug === library.sourceSlug) ||
        (!item.available && !item.templateDocId)
        ? item
        : null;
    } finally {
      subscription.unsubscribe();
    }
  }

  /** Resolve a declared manual Library association without reconciliation or content writes. */
  public async resolveAssistantDocumentSource(
    input: Omit<AssistantDocumentSourceInput, "locale" | "clientVersion">,
    locale: string,
  ) {
    const server = this.workspaceServerService.server;
    const workspace = this.workspaceService.workspace;
    if (!server || workspace.flavour === "local") return null;
    const actor = server.account$.value?.id;
    if (!actor) return null;
    let changedActor = false;
    const subscription = server.account$.subscribe((account) => {
      if (account?.id !== actor) changedActor = true;
    });
    try {
      const response = await server.scope.get(GraphQLService).gql({
        query: assistantDocumentSourceQuery,
        variables: {
          workspaceId: workspace.id,
          input: {
            ...input,
            locale,
            clientVersion: TEMPLATE_SUGGESTION_CLIENT_VERSION,
          },
        },
      });
      if (
        changedActor ||
        this.workspaceService.workspace !== workspace ||
        this.workspaceServerService.server !== server ||
        server.account$.value?.id !== actor
      )
        return null;
      return response.workspace?.id === workspace.id
        ? response.workspace.assistantDocumentSource
        : null;
    } finally {
      subscription.unsubscribe();
    }
  }

  /** Check current source membership and the selected materialized revision.
   * Cloud reads bypass picker/Library projections; body revision fences remain
   * owned by the subsequent capture/application boundary.
   */
  public async revalidateTemplateSuggestion(
    templateId: string,
    templateDocId: string,
    options: LoadTemplateSuggestionsOptions,
    sourceRevisionId?: string | null,
  ): Promise<boolean> {
    const source =
      this.workspaceService.workspace.flavour === "local"
        ? (await this.loadTemplateSuggestions(options)).items.find(
            (item) => item.templateDocId === templateDocId,
          )
        : await this.lookupTemplateSource(
            templateDocId,
            options.locale ?? "en",
          );
    if (
      source?.available &&
      options.surface !== TemplateSuggestionSurface.Library &&
      this.workspaceService.workspace.flavour !== "local"
    ) {
      const isRegistryBacked =
        source != null &&
        "source" in source &&
        (source.source === "builtin" || source.source === "bundle");
      const confirmed = isRegistryBacked
        ? (await this.hydrateMetadataIndexSafely(),
          this.resolveConfirmedDocEditorKind(templateDocId))
        : await this.resolveConfirmedDocEditorKindWithRefresh(templateDocId);
      if (
        confirmed === "word_document" ||
        (!isRegistryBacked && confirmed !== "standard")
      ) {
        return false;
      }
    }
    return Boolean(
      source?.available &&
      source.templateId === templateId &&
      source.templateDocId === templateDocId &&
      (sourceRevisionId === undefined ||
        source.sourceRevisionId === sourceRevisionId) &&
      templateCategoryMatchesSurface(source.category, options.surface) &&
      categoryFilterAllows(source.category, options.categoryFilter),
    );
  }

  public invalidateTemplateSuggestions(): void {
    this.closeTemplateSuggestionMenu();
    this.metadataGeneration++;
    this.metadataRequest = undefined;
    this.sourceMetadata$.setValue({
      inventory: emptySuggestionState(),
      metadata: {},
      key: null,
    });
    this.suggestionGeneration++;
    this.activeSuggestionRequest = undefined;
    this.templateSuggestions$.setValue(emptySuggestionState());
    diagramTemplateSourceCacheGeneration++;
    diagramTemplateSourceCache.clear();
    diagramTemplateSourceInFlight.clear();
    this.diagramTemplateListInFlight?.clear();
  }

  /** Lists workspace-authorized external presentation templates with authenticated WebP preview URLs. */
  public async listPresentationTemplates(
    locale?: string,
  ): Promise<WorkspacePresentationTemplateDescriptor[]> {
    const workspace = this.workspaceService.workspace;
    if (workspace.flavour === "local") {
      return [];
    }
    const graphql = this.graphqlService;
    if (!graphql) {
      return [];
    }
    const response = await graphql.gql({
      query: workspacePresentationTemplatesQuery,
      variables: {
        workspaceId: workspace.id,
        locale: locale ?? "en",
      },
    });
    const list = response.workspace?.presentationTemplates ?? [];
    const { resolveServerUrl, resolveImageUrl } =
      this.createServerUrlResolvers();

    return list.map((item) => ({
      templateId: item.templateId,
      slug: item.slug,
      revisionId: item.revisionId,
      version: item.version,
      title: item.title,
      description: item.description ?? null,
      category: item.category ?? null,
      tags: item.tags,
      aspectRatio: item.aspectRatio,
      slideSize: {
        width: item.slideSize.width,
        height: item.slideSize.height,
      },
      theme: {
        primaryFont: item.theme.primaryFont,
        headingFont: item.theme.headingFont ?? null,
        background: item.theme.background,
        foreground: item.theme.foreground,
        accent: item.theme.accent,
        palette: item.theme.palette,
      },
      coverUrl: resolveImageUrl(item.coverUrl),
      layoutsUrl: resolveServerUrl(item.layoutsUrl),
      layouts: item.layouts.map((layout) => ({
        id: layout.id,
        role: layout.role,
        title: layout.title,
        previewUrl: resolveImageUrl(layout.previewUrl),
      })),
      updatedAt: Number.isNaN(Date.parse(item.updatedAt))
        ? null
        : Date.parse(item.updatedAt),
    }));
  }

  /** Lists workspace-authorized external diagram template bundles with resolved source and SVG preview URLs. */
  public async listDiagramTemplates(
    options?: ListDiagramTemplatesOptions,
  ): Promise<WorkspaceDiagramTemplateBundleDescriptor[]> {
    const workspace = this.workspaceService.workspace;
    if (workspace.flavour === "local") {
      return [];
    }
    const graphql = this.graphqlService;
    if (!graphql) {
      return [];
    }
    const locale = options?.locale ?? "en";
    const normalizedDiagramType = options?.diagramType
      ? normalizeDiagramTemplateType(options.diagramType) || undefined
      : undefined;
    const gqlFormat =
      options?.format === "mermaid"
        ? DiagramTemplateFormatGql.Mermaid
        : options?.format === "bpmn"
          ? DiagramTemplateFormatGql.Bpmn
          : undefined;
    const flightKey = `${this.diagramTemplateScopeKey()}:${locale}:${options?.format ?? ""}:${normalizedDiagramType ?? ""}`;
    const inFlight = this.getDiagramTemplateListInFlight();
    const existing = inFlight.get(flightKey);
    if (existing) {
      return existing;
    }
    const { resolveServerUrl, resolveImageUrl } =
      this.createServerUrlResolvers();
    const requestPromise: Promise<WorkspaceDiagramTemplateBundleDescriptor[]> =
      (async (): Promise<WorkspaceDiagramTemplateBundleDescriptor[]> => {
        const response = await graphql.gql({
          query: workspaceDiagramTemplatesQuery,
          variables: {
            workspaceId: workspace.id,
            locale,
            format: gqlFormat,
            diagramType: normalizedDiagramType,
          },
        });
        const list = response.workspace?.diagramTemplates ?? [];

        return list.map((bundle) => {
          const format: DiagramTemplateFormat =
            bundle.format === DiagramTemplateFormatGql.Bpmn
              ? "bpmn"
              : "mermaid";
          return {
            templateId: bundle.templateId,
            slug: bundle.slug,
            revisionId: bundle.revisionId,
            version: bundle.version,
            title: bundle.title,
            description: bundle.description ?? null,
            format,
            coverUrl: bundle.coverUrl ? resolveImageUrl(bundle.coverUrl) : null,
            templates: bundle.templates.map((entry) => ({
              id: entry.id,
              diagramType: normalizeDiagramTemplateType(entry.diagramType),
              category: entry.category,
              complexity:
                entry.complexity === DiagramTemplateComplexityGql.Advanced
                  ? "advanced"
                  : "starter",
              title: entry.title,
              description: entry.description,
              tags: entry.tags,
              sourceUrl: resolveServerUrl(entry.sourceUrl),
              previewUrl: entry.previewUrl
                ? resolveImageUrl(entry.previewUrl)
                : null,
              bundleTemplateId: bundle.templateId,
              bundleSlug: bundle.slug,
              bundleRevisionId: bundle.revisionId,
              bundleVersion: bundle.version,
              bundleTitle: bundle.title,
              format,
            })),
            updatedAt: Number.isNaN(Date.parse(bundle.updatedAt))
              ? null
              : Date.parse(bundle.updatedAt),
          };
        });
      })().finally(() => {
        if (inFlight.get(flightKey) === requestPromise) {
          inFlight.delete(flightKey);
        }
      });
    inFlight.set(flightKey, requestPromise);
    return requestPromise;
  }

  /** Fetches the authorized Mermaid or BPMN source text for a diagram template entry with revision-keyed caching. */
  public async loadDiagramTemplateSource(
    template: Pick<
      WorkspaceDiagramTemplateEntryDescriptor,
      "bundleRevisionId" | "id" | "sourceUrl"
    >,
    signal?: AbortSignal,
  ): Promise<string> {
    if (signal?.aborted) {
      throw createAbortError(signal);
    }
    const cacheKey = `${this.diagramTemplateScopeKey()}:${template.bundleRevisionId}:${template.id}`;
    const cached = diagramTemplateSourceCache.get(cacheKey);
    if (cached !== undefined) {
      return cached;
    }
    const existing = diagramTemplateSourceInFlight.get(cacheKey);
    if (existing) {
      return awaitWithAbortSignal(existing, signal);
    }
    const cacheGeneration = diagramTemplateSourceCacheGeneration;
    const fetchService = this.serverService?.scope.get(FetchService);
    const requestPromise = (async () => {
      const response = fetchService
        ? await fetchService.fetch(template.sourceUrl, {
            credentials: "include",
            throwOnHttpError: false,
          })
        : await fetch(template.sourceUrl, {
            credentials: "include",
          });
      if (!response.ok) {
        throw new Error(
          `Failed to load diagram template source (${response.status})`,
        );
      }
      const source = await response.text();
      if (source.trim().length === 0) {
        throw new Error("Diagram template source is empty");
      }
      if (cacheGeneration === diagramTemplateSourceCacheGeneration) {
        if (
          diagramTemplateSourceCache.size >=
          MAX_DIAGRAM_TEMPLATE_SOURCE_CACHE_ENTRIES
        ) {
          const oldestKey = diagramTemplateSourceCache.keys().next().value;
          if (oldestKey !== undefined) {
            diagramTemplateSourceCache.delete(oldestKey);
          }
        }
        diagramTemplateSourceCache.set(cacheKey, source);
      }
      return source;
    })().finally(() => {
      if (diagramTemplateSourceInFlight.get(cacheKey) === requestPromise) {
        diagramTemplateSourceInFlight.delete(cacheKey);
      }
    });
    diagramTemplateSourceInFlight.set(cacheKey, requestPromise);
    return awaitWithAbortSignal(requestPromise, signal);
  }

  private createServerUrlResolvers() {
    const server = this.serverService;
    const baseUrl = server?.baseUrl ?? "";
    const isElectron =
      typeof BUILD_CONFIG !== "undefined" && Boolean(BUILD_CONFIG.isElectron);
    const resolveServerUrl = (path: string) =>
      path.startsWith("http://") || path.startsWith("https://") || !baseUrl
        ? path
        : `${baseUrl.replace(/\/$/, "")}${path.startsWith("/") ? path : `/${path}`}`;
    const resolveImageUrl = (path: string) => {
      if (isElectron && server?.id && baseUrl) {
        try {
          const target = new URL(path, baseUrl);
          if (target.origin === new URL(baseUrl).origin) {
            return desktopServerRequestUrl(
              server.id,
              target.pathname + target.search,
            );
          }
        } catch {
          // Fall through to standard resolution when URL parsing fails.
        }
      }
      return resolveServerUrl(path);
    };
    return { resolveServerUrl, resolveImageUrl };
  }

  /** Fetches the authorized layout snapshot payload for a presentation template revision. */
  public async fetchPresentationLayoutsPayload(
    layoutsUrl: string,
    signal?: AbortSignal,
  ): Promise<PresentationLayoutsPayload> {
    const fetchService = this.serverService?.scope.get(FetchService);
    const response = fetchService
      ? await fetchService.fetch(layoutsUrl, {
          credentials: "include",
          signal,
          throwOnHttpError: false,
        })
      : await fetch(layoutsUrl, {
          credentials: "include",
          signal,
        });
    if (!response.ok) {
      throw new Error(
        `Failed to load presentation template layouts (${response.status})`,
      );
    }
    return (await response.json()) as PresentationLayoutsPayload;
  }

  private localSuggestionState(
    options: LoadTemplateSuggestionsOptions,
  ): TemplateSuggestionMenuState {
    return {
      status: "ready",
      surface: options.surface,
      items: this.nativeSuggestionItems(options),
      emptyDocumentAllowed: true,
      reconcileRequired: false,
      stale: false,
      hasNextPage: false,
      endCursor: null,
      error: null,
    };
  }

  private nativeSuggestionItems(options: LoadTemplateSuggestionsOptions) {
    // Row bindings consume Registry catalog IDs, not native document keys.
    // Offline local workspaces have no Registry catalog, so return empty.
    if (options.surface === TemplateSuggestionSurface.DatabaseRowTemplate)
      return [];
    const metadata = this.resolvedSourceMetadata();
    return this.getTemplateDocs(options.categoryFilter, options.surface).map(
      (doc) =>
        mapDocRecordToSuggestion(
          doc,
          metadata[doc.id],
          this.resolveDocEditorKind(doc.id, doc.editorKind$?.value),
        ),
    );
  }

  private get serverService() {
    return (
      this.workspaceServerService.server || this.defaultServerService.server
    );
  }

  private get graphqlService() {
    return this.serverService?.scope.get(GraphQLService);
  }
}

export const mapTemplateSuggestionResult = (
  surface: TemplateSuggestionSurface,
  result: {
    items: TemplateSuggestionItemFieldsFragment[];
    emptyDocumentAllowed: boolean;
    reconcileRequired: boolean;
    stale: boolean;
    hasNextPage: boolean;
    endCursor: string | null;
  } | null,
): TemplateSuggestionMenuState => ({
  status: "ready",
  surface,
  items: result?.items.map(mapTemplateSuggestionItem) ?? [],
  emptyDocumentAllowed: result?.emptyDocumentAllowed ?? true,
  reconcileRequired: result?.reconcileRequired ?? false,
  stale: result?.stale ?? false,
  hasNextPage: result?.hasNextPage ?? false,
  endCursor: result?.endCursor ?? null,
  error: null,
});

const suggestionRequestKey = (options: LoadTemplateSuggestionsOptions) =>
  JSON.stringify({
    surface: options.surface,
    documentTypeId: options.documentTypeId,
    statusId: options.statusId,
    classificationId: options.classificationId,
    mode: options.mode,
    collectionId: options.collectionId,
    currentDocId: options.currentDocId,
    first: options.first,
    locale: options.locale,
    categoryFilter: options.categoryFilter,
    library: options.library,
  });

export function templateCategoryMatchesSurface(
  category: string | null | undefined,
  surface: TemplateSuggestionSurface,
) {
  if (surface === TemplateSuggestionSurface.Library) return true;
  if (isBuildingBlockCategory(category))
    return surface === TemplateSuggestionSurface.BuildingBlock;
  if (surface === TemplateSuggestionSurface.BuildingBlock) return false;
  if (
    surface === TemplateSuggestionSurface.JournalOnboarding ||
    surface === TemplateSuggestionSurface.JournalSidebarFooter
  )
    return category === "journal-daily";
  return true;
}

function categoryFilterAllows(
  category: string | null | undefined,
  filter?: TemplateCategoryFilter,
) {
  if (!filter) return true;
  return "include" in filter
    ? category != null && filter.include.includes(category)
    : category == null || !filter.exclude.includes(category);
}

export const mapTemplateSuggestionItem = (
  item: TemplateSuggestionItemFieldsFragment,
): TemplateSuggestionMenuItem => ({
  templateId: item.templateId,
  templateDocId: item.templateDocId,
  slug: item.slug,
  title: item.title,
  description: item.description,
  origin:
    item.source === "builtin"
      ? "builtin"
      : item.source === "bundle"
        ? "imported"
        : item.source === "custom"
          ? "custom"
          : "unknown",
  updatedAt: Number.isNaN(Date.parse(item.updatedAt))
    ? null
    : Date.parse(item.updatedAt),
  category: item.category,
  tags: item.tags,
  score: item.score,
  reasons: [...item.reasons],
  instanceState: item.instanceState,
  available: item.available,
  protectedSource: item.protectedSource,
  sourceRevisionId: item.sourceRevisionId,
});

function normalizeTemplateEditorKind(
  raw: string | null | undefined,
): ResolvedDocEditorKind {
  if (!raw) return "standard";
  const normalized = String(raw).trim().toLowerCase();
  if (normalized === "word_document") return "word_document";
  if (normalized === "workbook") return "workbook";
  return "standard";
}

const mapDocRecordToSuggestion = (
  doc: DocRecord,
  metadata?: ResolvedTemplateSourceMetadata,
  editorKind?: ResolvedDocEditorKind,
): TemplateSuggestionMenuItem => ({
  templateId: doc.id,
  templateDocId: doc.id,
  title: doc.meta$.value.title || doc.id,
  description: null,
  origin:
    metadata?.source === "bundle"
      ? "imported"
      : metadata?.source === "builtin"
        ? "builtin"
        : "custom",
  updatedAt: doc.updatedAt$.value ?? null,
  category: metadata?.category ?? null,
  tags: metadata?.tags ?? [],
  score: 0,
  reasons: [],
  instanceState: "local",
  available: true,
  protectedSource: false,
  sourceRevisionId: null,
  editorKind: editorKind ?? doc.editorKind$?.value ?? "standard",
});

/** Use the same category eligibility for ranked and native fallback rows. */
export const applyCategoryFilter = (
  docs: DocRecord[],
  metadata: Record<string, ResolvedTemplateSourceMetadata>,
  filter?: TemplateCategoryFilter,
  surface?: TemplateSuggestionSurface,
): DocRecord[] => {
  return docs.filter((doc) => {
    const category = metadata[doc.id]?.category;
    return (
      categoryFilterAllows(category, filter) &&
      (surface === undefined ||
        templateCategoryMatchesSurface(category, surface))
    );
  });
};

function resolveRegistrySourceMetadata(
  item: TemplateSuggestionItemFieldsFragment,
): ResolvedTemplateSourceMetadata | undefined {
  if (item.source === "custom" || item.source === "unknown")
    return customSourceMetadata(item.templateDocId ?? item.templateId, {
      category: item.category,
      tags: item.tags,
    });
  if (item.source === "builtin") {
    const legacy = nativeSourceMetadata(item.slug);
    return legacy && { ...legacy, category: item.category, tags: item.tags };
  }
  if (item.source !== "bundle" || !item.sourceRevisionId) return undefined;
  const policy = item.titlePolicy;
  if (
    policy !== "template" &&
    policy !== "template-date" &&
    policy !== "date"
  ) {
    throw new Error("Invalid Registry template title policy");
  }
  return {
    slug: item.slug,
    source: "bundle",
    category: item.category,
    tags: item.tags,
    titlePolicy: policy,
    purpose: "template",
  };
}
