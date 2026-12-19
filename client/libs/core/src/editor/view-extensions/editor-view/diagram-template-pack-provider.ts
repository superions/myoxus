// SPDX-License-Identifier: AGPL-3.0-or-later

import { remapBpmnTemplateIds } from "@myoxus/core/modules/bpmn-editor/remap-bpmn-ids";
import {
  DefaultServerService,
  ServerService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import {
  TemplateDocService,
  type WorkspaceDiagramTemplateEntryDescriptor,
} from "@myoxus/core/modules/template-doc";
import { WorkspaceService } from "@myoxus/core/modules/workspace";
import { I18n } from "@myoxus/i18n";
import type { FrameworkProvider } from "@myoxus/infra";
import { notify } from "@myoxus/ui-facade";
import { type Container, createIdentifier } from "@virgultum/editor/global/di";
import { Bound } from "@virgultum/editor/global/gfx";
import {
  type BlockComponent,
  type BlockStdScope,
  LifeCycleWatcher,
  LifeCycleWatcherIdentifier,
  StdIdentifier,
} from "@virgultum/editor/std";
import type { GfxController } from "@virgultum/editor/std/gfx";
import type { ExtensionType } from "@virgultum/editor/store";
import {
  type DiagramTemplatePackEntry,
  type DiagramTemplatePackProvider,
  DiagramTemplatePackProviderIdentifier,
  type DiagramToolbarTemplateCategory,
} from "@virgultum/editor/widgets/edgeless-toolbar";

const MAX_CACHE_KEYS = 16;
const DESCRIPTOR_CACHE_TTL_MS = 60_000;

interface CachedDescriptorRecord {
  readonly entries: readonly WorkspaceDiagramTemplateEntryDescriptor[];
  readonly fetchedAt: number;
}

const descriptorCache = new Map<string, CachedDescriptorRecord>();
const inFlightPrefetches = new Map<
  string,
  Promise<readonly WorkspaceDiagramTemplateEntryDescriptor[]>
>();

/** Clears prefetched diagram template pack descriptors (primarily for deterministic unit tests). */
export function clearDiagramTemplatePackProviderCache(): void {
  descriptorCache.clear();
  inFlightPrefetches.clear();
}

function normalizeToolbarCategory(
  category: string,
): DiagramToolbarTemplateCategory {
  switch (category.toLowerCase()) {
    case "software":
      return "software";
    case "planning":
      return "planning";
    case "data":
      return "data";
    default:
      return "processes";
  }
}

async function insertManagedDiagramTemplate({
  entry,
  templateDocService,
  block,
  gfx,
}: {
  entry: WorkspaceDiagramTemplateEntryDescriptor;
  templateDocService: TemplateDocService;
  block: BlockComponent;
  gfx: GfxController;
}): Promise<void> {
  if (!block.isConnected || block.store.readonly) return;
  if (entry.format === "bpmn" && gfx.viewport.locked) return;

  try {
    const source = await templateDocService.loadDiagramTemplateSource(entry);
    if (!block.isConnected || block.store.readonly) return;

    if (entry.format === "bpmn") {
      if (gfx.viewport.locked) return;
      const { insertBpmnEdgelessNote, requestBpmnEditor } =
        await import("@virgultum/block-bpmn");
      if (!block.isConnected || block.store.readonly || gfx.viewport.locked) {
        return;
      }
      const remapped = remapBpmnTemplateIds(source);
      const [x, y] = gfx.viewport.toViewCoord(
        gfx.viewport.centerX,
        gfx.viewport.centerY,
      );
      const result = insertBpmnEdgelessNote(
        block.std,
        { x, y },
        undefined,
        undefined,
        { source: remapped, caption: entry.title },
      );
      if (!result.ok) {
        throw new Error(result.code);
      }
      await requestBpmnEditor(block.std, result.blockId);
      if (!block.isConnected || block.store.readonly) return;
      return;
    }

    const { insertMermaidEdgelessDiagramCommand, prepareMermaidFamilySource } =
      await import("@virgultum/block-mermaid");
    if (!block.isConnected || block.store.readonly) return;
    await prepareMermaidFamilySource(source);
    if (!block.isConnected || block.store.readonly) return;
    const result = block.std.command.exec(insertMermaidEdgelessDiagramCommand, {
      source,
      title: entry.title,
    });
    const insertedId = result[1]?.insertedMermaidBlockId;
    if (!result[0] || !insertedId) {
      throw new Error("MERMAID_INSERT_FAILED");
    }
    const owner = gfx.getElementById(insertedId);
    if (owner && "xywh" in owner && typeof owner.xywh === "string") {
      gfx.fitToScreen({ bounds: [Bound.deserialize(owner.xywh)] });
    }
  } catch {
    notify.error(
      I18n.t(
        "com.myoxus.editor.diagram.template.apply-error",
        "The selected diagram template could not be applied.",
      ),
    );
  }
}

function toToolbarPackEntries(
  entries: readonly WorkspaceDiagramTemplateEntryDescriptor[],
  templateDocService: TemplateDocService,
): DiagramTemplatePackEntry[] {
  return entries.map((entry) => ({
    id: `${entry.bundleSlug}-${entry.id}`,
    label: entry.title,
    category: normalizeToolbarCategory(entry.category),
    description: entry.description,
    tags: entry.tags,
    run: ({ block, gfx }) =>
      insertManagedDiagramTemplate({
        entry,
        templateDocService,
        block,
        gfx,
      }),
  }));
}

/**
 * Registers the Edgeless `DiagramTemplatePackProviderIdentifier` backed by
 * `TemplateDocService`, prefetching and caching workspace diagram template
 * descriptors on editor mount and locale switches so the synchronous Edgeless
 * Diagram menu renders managed Mermaid and BPMN templates immediately.
 */
export function patchDiagramTemplatePackProvider(
  framework: FrameworkProvider,
): ExtensionType & {
  new (std: BlockStdScope): LifeCycleWatcher & DiagramTemplatePackProvider;
} {
  const templateDocService = framework.getOptional(TemplateDocService);
  const workspaceService = framework.getOptional(WorkspaceService);
  const workspaceServerService = framework.getOptional(WorkspaceServerService);
  const serverService = framework.getOptional(ServerService);
  const defaultServerService = framework.getOptional(DefaultServerService);
  const serviceIdentifier = createIdentifier<
    LifeCycleWatcher & DiagramTemplatePackProvider
  >("MyoxusDiagramTemplatePackProvider");

  return class MyoxusDiagramTemplatePackProvider
    extends LifeCycleWatcher
    implements DiagramTemplatePackProvider
  {
    static override key = "myoxus-diagram-template-pack-provider";

    #disposed = false;
    #cachedEntriesRef:
      readonly WorkspaceDiagramTemplateEntryDescriptor[] | null = null;
    #cachedToolbarEntries: DiagramTemplatePackEntry[] = [];

    static override setup(di: Container) {
      di.addImpl(serviceIdentifier, this, [StdIdentifier]);
      di.addImpl(LifeCycleWatcherIdentifier(this.key), (provider) =>
        provider.get(serviceIdentifier),
      );
      di.addImpl(DiagramTemplatePackProviderIdentifier, (provider) =>
        provider.get(serviceIdentifier),
      );
    }

    readonly #onLanguageChanged = (language: string) => {
      if (this.#disposed) return;
      this.#prefetch(language || "en");
    };

    #currentLocale(): string {
      return I18n.language || "en";
    }

    #cacheKeyFor(locale: string): string | null {
      const workspace = workspaceService?.workspace;
      if (!workspace || workspace.flavour === "local" || !templateDocService) {
        return null;
      }
      const server =
        workspaceServerService?.server ??
        serverService?.server ??
        defaultServerService?.server ??
        null;
      const serverId = server?.id ?? "default";
      const accountId = server?.account$?.value?.id ?? "anonymous";
      return `${serverId}:${accountId}:${workspace.id}:${locale}`;
    }

    #prefetch(locale: string, force = false): void {
      if (this.#disposed || !templateDocService) return;
      const key = this.#cacheKeyFor(locale);
      if (!key || inFlightPrefetches.has(key)) {
        return;
      }
      const existing = descriptorCache.get(key);
      if (
        !force &&
        existing &&
        Date.now() - existing.fetchedAt < DESCRIPTOR_CACHE_TTL_MS
      ) {
        return;
      }
      const request = templateDocService
        .listDiagramTemplates({ locale })
        .then((bundles) => {
          const flattened = bundles.flatMap((bundle) => bundle.templates);
          if (descriptorCache.has(key)) {
            descriptorCache.delete(key);
          } else if (descriptorCache.size >= MAX_CACHE_KEYS) {
            const oldestKey = descriptorCache.keys().next().value;
            if (oldestKey !== undefined) {
              descriptorCache.delete(oldestKey);
            }
          }
          descriptorCache.set(key, {
            entries: flattened,
            fetchedAt: Date.now(),
          });
          if (
            !this.#disposed &&
            this.#cacheKeyFor(this.#currentLocale()) === key
          ) {
            this.#cachedEntriesRef = flattened;
            this.#cachedToolbarEntries = toToolbarPackEntries(
              flattened,
              templateDocService,
            );
          }
          return flattened;
        })
        .catch(() => existing?.entries ?? [])
        .finally(() => {
          if (inFlightPrefetches.get(key) === request) {
            inFlightPrefetches.delete(key);
          }
        });
      inFlightPrefetches.set(key, request);
    }

    override mounted(): void {
      I18n.on("languageChanged", this.#onLanguageChanged);
      this.#prefetch(this.#currentLocale());
    }

    override unmounted(): void {
      this.#disposed = true;
      I18n.off("languageChanged", this.#onLanguageChanged);
    }

    getTemplates(): readonly DiagramTemplatePackEntry[] {
      if (!templateDocService) return [];
      const locale = this.#currentLocale();
      const key = this.#cacheKeyFor(locale);
      if (!key) return [];
      const cached = descriptorCache.get(key);
      if (cached) {
        if (this.#cachedEntriesRef !== cached.entries) {
          this.#cachedEntriesRef = cached.entries;
          this.#cachedToolbarEntries = toToolbarPackEntries(
            cached.entries,
            templateDocService,
          );
        }
        if (Date.now() - cached.fetchedAt >= DESCRIPTOR_CACHE_TTL_MS) {
          this.#prefetch(locale, true);
        }
        return this.#cachedToolbarEntries;
      }
      this.#cachedEntriesRef = null;
      this.#cachedToolbarEntries = [];
      this.#prefetch(locale);
      return [];
    }
  };
}
