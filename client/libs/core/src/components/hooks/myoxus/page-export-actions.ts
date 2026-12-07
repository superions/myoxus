import {
  CoreDocumentIndexProvider,
  documentIndexRegionalPreferences,
} from "@myoxus/core/modules/doc/services/document-index";
import { DocumentIndexOutputProvider } from "@virgultum/editor/shared/services";
import { Container } from "@virgultum/editor/global/di";
import type { RefObject } from "react";
import { exportWorkspaceLabels } from "@myoxus/core/modules/tag/export";
import { WorkspaceDialogService } from "@myoxus/core/modules/dialogs";
import { CoreDocEmbedProvider, DocsService } from "@myoxus/core/modules/doc";
import { CoreDocumentFieldOutputProvider } from "@myoxus/core/modules/doc/services/document-field-output";
import { GuardService } from "@myoxus/core/modules/permissions";
import {
  GraphQLService,
  WorkspaceServerService,
} from "@myoxus/core/modules/server";
import { type Workspace as CoreWorkspace } from "@myoxus/core/modules/workspace";
import { getMyoxusWorkspaceSchema } from "@myoxus/core/modules/workspace/global-schema";
import { track } from "@myoxus/track";
import {
  getMermaidBlockSource,
  getMermaidBlockTitle,
  mermaidMessages,
  MermaidRenderSourceError,
  normalizeMermaidExportFileName,
  projectMermaidExportRenderSource,
  renderMermaidSvg,
} from "@virgultum/block-mermaid";
import { ExportManager } from "@virgultum/editor/blocks/surface";
import {
  docLinkBaseURLMiddleware,
  documentReferenceMiddleware,
  prepareMarkdownDocumentExport,
  embedSyncedDocMiddleware,
  HtmlAdapterFactoryIdentifier,
  MarkdownAdapterFactoryIdentifier,
  MarkdownAdapter,
  type MarkdownImportDiagnostics,
  hasMarkdownImportDiagnostics,
  titleMiddleware,
} from "@virgultum/editor/shared/adapters";
import { printToPdf } from "@virgultum/editor/shared/utils";
import { DocEmbedProvider } from "@virgultum/editor/shared/services";
import { DocumentFieldOutputProvider } from "@virgultum/editor/shared/services";
import type { EmbedSyncedDocModel } from "@virgultum/editor/model";
import type { BlockStdScope, EditorHost } from "@virgultum/editor/std";
import {
  type BlockModel,
  Slice,
  type Store,
  Transformer,
} from "@virgultum/editor/store";
import {
  createAssetsArchive,
  download,
  MarkdownTransformer,
  ZipTransformer,
} from "@virgultum/editor/interchange";

import type { ServerPdfExportResult } from "../../../modules/pdf-export/run-server-export";
import {
  SOURCE_SYNC_TIMEOUT_MS as PDF_SOURCE_SYNC_TIMEOUT_MS,
  waitForServerDocumentSync as waitForServerPdfSourceSync,
} from "../../../modules/file-export/source-sync";
import { materializeDiagramExportSvg } from "./diagram-export-svg";

export type {
  PdfExportJobPhase,
  ServerPdfExportOptions,
  ServerPdfExportProgress,
  ServerPdfExportResult,
} from "../../../modules/pdf-export/run-server-export";
export { runServerPdfExport } from "../../../modules/pdf-export/run-server-export";

export type ExportType =
  | "docx"
  | "odt"
  | "pptx"
  | "pdf"
  | "html"
  | "png"
  | "markdown"
  | "copy-markdown"
  | "snapshot"
  | "pdf-export"
  | "mermaid-source"
  | "mermaid-markdown"
  | "mermaid-svg"
  | "mermaid-png";

interface ExportHandlerOptions {
  page: Store;
  editorRoot: EditorHost | null;
  /**
   * Mounted document origin for browser printing and native Page image capture.
   */
  editorContainer: HTMLElement | null;
  type: Exclude<ExportType, "docx" | "odt" | "pptx">;
  graphqlService: GraphQLService;
  workspaceDialogService: WorkspaceDialogService;
  /** Editor mode at the time the user clicked Export. Edgeless triggers the
   *  client-side raster snapshot capture before the server export starts. */
  pageMode: "page" | "edgeless";
  workspace: CoreWorkspace;
  guardService: GuardService;
  docsService: DocsService;
  returnFocusRef?: RefObject<HTMLElement | null>;
}

interface AdapterResult {
  file: string;
  assetsIds: string[];
}

type AdapterFactoryIdentifier =
  typeof HtmlAdapterFactoryIdentifier | typeof MarkdownAdapterFactoryIdentifier;

interface AdapterConfig {
  identifier: AdapterFactoryIdentifier;
  fileExtension: string; // file extension need to be lower case with dot prefix, e.g. '.md', '.txt', '.html'
  contentType: string;
  indexFileName: string;
}

function getFirstMermaidSource(doc: Store) {
  const [block] = doc.getBlocksByFlavour("myoxus:mermaid" as never);
  if (block) return getMermaidBlockSource(block.model.props);

  throw new Error(
    "This document does not contain a first-class Mermaid block.",
  );
}

function getFirstMermaidStaticRenderSource(doc: Store) {
  const [block] = doc.getBlocksByFlavour("myoxus:mermaid" as never);
  if (block) {
    return projectMermaidExportRenderSource(
      getMermaidBlockSource(block.model.props),
      getMermaidBlockTitle(block.model.props),
    );
  }

  throw new Error(
    "This document does not contain a first-class Mermaid block.",
  );
}

function mermaidMarkdownFence(source: string) {
  return `\`\`\`mermaid\n${source.replaceAll("\r\n", "\n").trimEnd()}\n\`\`\`\n`;
}

function svgSize(svg: string) {
  const doc = new DOMParser().parseFromString(svg, "image/svg+xml");
  const svgElement = doc.documentElement;
  const width = Number.parseFloat(svgElement.getAttribute("width") ?? "");
  const height = Number.parseFloat(svgElement.getAttribute("height") ?? "");
  const viewBox = svgElement.getAttribute("viewBox")?.split(/\s+/).map(Number);

  if (
    Number.isFinite(width) &&
    Number.isFinite(height) &&
    width > 0 &&
    height > 0
  ) {
    return { width, height };
  }
  if (viewBox?.length === 4 && viewBox.every(Number.isFinite)) {
    return { width: Math.max(1, viewBox[2]), height: Math.max(1, viewBox[3]) };
  }
  return { width: 1200, height: 800 };
}

async function svgToPngBlob(svg: string) {
  const { width, height } = svgSize(svg);
  const canvas = document.createElement("canvas");
  const scale = Math.max(1, window.devicePixelRatio || 1);
  canvas.width = Math.ceil(width * scale);
  canvas.height = Math.ceil(height * scale);
  const context = canvas.getContext("2d");
  if (!context)
    throw new Error("Canvas is not available for Mermaid PNG export.");

  const image = new Image();
  await new Promise<void>((resolve, reject) => {
    image.onload = () => resolve();
    image.onerror = () =>
      reject(new Error("Failed to load Mermaid SVG for PNG export."));
    // Materialization already embeds fonts/assets. Chromium taints a canvas
    // for SVG foreignObject content loaded through a blob URL; a self-contained
    // data image preserves the existing native labels and remains exportable.
    image.src = `data:image/svg+xml;charset=utf-8,${encodeURIComponent(svg)}`;
  });
  context.scale(scale, scale);
  context.clearRect(0, 0, width, height);
  context.drawImage(image, 0, 0, width, height);

  const blob = await new Promise<Blob | null>((resolve) =>
    canvas.toBlob(resolve, "image/png"),
  );
  if (!blob) throw new Error("Failed to encode Mermaid PNG export.");
  return blob;
}

async function exportMermaidDoc(doc: Store, type: ExportType) {
  const source = getFirstMermaidSource(doc);
  const docTitle = normalizeMermaidExportFileName(
    doc.meta?.title || "Untitled",
  );

  switch (type) {
    case "mermaid-source":
      download(
        new Blob([source], { type: "text/plain;charset=utf-8" }),
        `${docTitle}.mmd`,
      );
      return;
    case "mermaid-markdown":
      download(
        new Blob([mermaidMarkdownFence(source)], {
          type: "text/markdown;charset=utf-8",
        }),
        `${docTitle}.md`,
      );
      return;
    case "mermaid-svg": {
      const { svg } = await renderMermaidSvg(
        getFirstMermaidStaticRenderSource(doc),
        {
          idPrefix: `myoxus-mermaid-export-${doc.id}`,
        },
      );
      if (!svg)
        throw new MermaidRenderSourceError(mermaidMessages.previewEmpty());
      download(
        new Blob([await materializeDiagramExportSvg(svg)], {
          type: "image/svg+xml;charset=utf-8",
        }),
        `${docTitle}.svg`,
      );
      return;
    }
    case "mermaid-png": {
      const { svg } = await renderMermaidSvg(
        getFirstMermaidStaticRenderSource(doc),
        {
          idPrefix: `myoxus-mermaid-export-${doc.id}`,
        },
      );
      if (!svg)
        throw new MermaidRenderSourceError(mermaidMessages.previewEmpty());
      download(
        await svgToPngBlob(await materializeDiagramExportSvg(svg)),
        `${docTitle}.png`,
      );
      return;
    }
  }
}

function pdfSourceSyncError(
  page: Store,
  phase: "document" | "edgeless-snapshot",
) {
  return Object.assign(
    new Error(
      phase === "document"
        ? "PDF export stopped because the document has not finished syncing yet. Please retry after the editor shows the latest changes."
        : "PDF export stopped because the edgeless canvas snapshot has not finished syncing yet. Please retry after the canvas state is saved.",
    ),
    {
      errorClass: "Unavailable",
      errorDetail:
        phase === "document"
          ? "pdf export source sync barrier did not complete before render dispatch"
          : "pdf export edgeless snapshot sync barrier did not complete before render dispatch",
      workspaceId: page.workspace.id,
      docId: page.id,
    },
  );
}

async function runServerPdfExportPreflight(
  page: Store,
  pageMode: "page" | "edgeless",
  workspace: CoreWorkspace,
  editorRoot: Element | null,
  workspaceDialogService: WorkspaceDialogService,
): Promise<boolean | void> {
  if (!(await waitForServerPdfSourceSync(page, workspace))) {
    throw pdfSourceSyncError(page, "document");
  }
  if (pageMode !== "edgeless" || !editorRoot) return;

  const canContinue = await (
    editorRoot as HTMLElement & { std: BlockStdScope }
  ).std
    .get(ExportManager)
    .captureEdgelessSnapshotForExport({
      confirmPreflight: async (result) => {
        const { openEdgelessPreflightDialog } =
          await import("../../../modules/pdf-export/edgeless-preflight-dialog");
        return openEdgelessPreflightDialog(workspaceDialogService, result);
      },
    });
  if (canContinue === false) return false;

  // Edgeless preflight writes snapshot metadata into the document; give the
  // websocket layer a chance to persist it before the server reads the doc.
  if (!(await waitForServerPdfSourceSync(page, workspace))) {
    throw pdfSourceSyncError(page, "edgeless-snapshot");
  }
}

async function exportDoc(
  doc: Store,
  std: BlockStdScope | undefined,
  config: AdapterConfig,
  embedProvider = std?.getOptional(DocEmbedProvider),
  fieldProvider = std?.getOptional(DocumentFieldOutputProvider),
  directoryProvider = std?.getOptional(DocumentIndexOutputProvider),
) {
  const referenceProjection =
    config.identifier === MarkdownAdapterFactoryIdentifier ||
    config.identifier === HtmlAdapterFactoryIdentifier
      ? await prepareMarkdownDocumentExport(doc, embedProvider ?? undefined)
      : undefined;
  const referenceMetas =
    referenceProjection?.metas ?? doc.workspace.meta.docMetas;
  const htmlEmbedDocs = new Map<string, Store>();
  if (config.identifier === HtmlAdapterFactoryIdentifier) {
    // HTML expands first-level embeds and reads only titles at the next level.
    // Cached Yjs is not access proof: use the same host-owned guard/load path
    // as the visible embed before exposing either body or title to the adapter.
    let sources = [doc];
    const signal = AbortSignal.timeout(PDF_SOURCE_SYNC_TIMEOUT_MS);
    for (let depth = 0; depth < 2; depth++) {
      const next: Store[] = [];
      for (const source of sources) {
        for (const { model } of source.getBlocksByFlavour(
          "myoxus:embed-synced-doc",
        )) {
          const props = (model as EmbedSyncedDocModel).props;
          // Foreign bodies are loaded and guarded by the scoped native matcher.
          if (
            props.workspaceId !== undefined &&
            props.workspaceId !== doc.workspace.id
          )
            continue;
          const id = props.pageId;
          if (typeof id !== "string" || !id)
            throw new Error("Document embed target missing");
          if (htmlEmbedDocs.has(id)) continue;
          if (!embedProvider)
            throw new Error("Document embed access unavailable");
          const permission = embedProvider.readable(id);
          await embedProvider.waitForLoaded(id, signal);
          if (permission.value !== true)
            throw new Error("Document embed access denied");
          const target = doc.workspace.getDoc(id)?.getStore({ id });
          if (!target?.root) throw new Error("Document embed target missing");
          htmlEmbedDocs.set(id, target);
          next.push(target);
        }
      }
      sources = next;
    }
  }
  using transformer = new Transformer({
    schema: getMyoxusWorkspaceSchema(),
    blobCRUD: doc.workspace.blobSync,
    docCRUD: {
      create: (id: string) => doc.workspace.createDoc(id).getStore({ id }),
      get: (id: string) => {
        if (config.identifier !== HtmlAdapterFactoryIdentifier)
          return doc.workspace.getDoc(id)?.getStore({ id }) ?? null;
        if (!htmlEmbedDocs.has(id)) return null;
        if (embedProvider?.readable(id).value !== true)
          throw new Error("Document embed access denied");
        return htmlEmbedDocs.get(id) ?? null;
      },
      delete: (id: string) => doc.workspace.removeDoc(id),
    },
    middlewares: [
      docLinkBaseURLMiddleware(doc.workspace.id),
      titleMiddleware(
        referenceMetas.filter((meta) => !("workspaceId" in meta)),
      ),
      documentReferenceMiddleware(
        referenceMetas,
        new Map(),
        undefined,
        referenceProjection
          ? {
              nativeTargets: referenceProjection.nativeTargets,
              currentDocumentId: doc.id,
            }
          : undefined,
      ),
      embedSyncedDocMiddleware(
        config.identifier === MarkdownAdapterFactoryIdentifier
          ? "reference"
          : "content",
      ),
    ],
  });

  const adapterFactory = doc.provider.get(config.identifier);
  const exportServices = new Container();
  if (embedProvider)
    exportServices.addImpl(DocEmbedProvider, () => embedProvider);
  if (fieldProvider)
    exportServices.addImpl(DocumentFieldOutputProvider, () => fieldProvider);
  if (directoryProvider)
    exportServices.addImpl(
      DocumentIndexOutputProvider,
      () => directoryProvider,
    );
  const adapter = adapterFactory.get(
    transformer,
    exportServices.provider(undefined, std?.provider ?? doc.provider),
  );
  const result = (
    referenceProjection
      ? await adapter.fromDocSnapshot({
          snapshot: referenceProjection.snapshot,
          assets: transformer.assetsManager,
        })
      : await adapter.fromDoc(doc)
  ) as AdapterResult;

  if (!result || (!result.file && !result.assetsIds.length)) {
    return;
  }

  const docTitle =
    referenceProjection?.snapshot.meta.title || doc.meta?.title || "Untitled";
  const contentBlob = new Blob([result.file], { type: config.contentType });

  let downloadBlob: Blob;
  let name: string;

  if (result.assetsIds.length > 0) {
    if (!transformer.assets) {
      throw new Error("No assets found");
    }
    const zip = await createAssetsArchive(transformer.assets, result.assetsIds);
    await zip.file(config.indexFileName, contentBlob);
    downloadBlob = await zip.generate();
    name = `${docTitle}.zip`;
  } else {
    downloadBlob = contentBlob;
    name = `${docTitle}${config.fileExtension}`;
  }

  if (
    [...htmlEmbedDocs.keys()].some(
      (id) => embedProvider?.readable(id).value !== true,
    )
  )
    throw new Error("Document embed access denied");
  await referenceProjection?.assertReadable();
  download(downloadBlob, name);
  return adapter instanceof MarkdownAdapter
    ? adapter.exportDiagnostics
    : undefined;
}

async function exportToHtml(
  doc: Store,
  std?: BlockStdScope,
  access?: DocEmbedProvider,
  fields?: DocumentFieldOutputProvider,
  directories?: DocumentIndexOutputProvider,
) {
  await exportDoc(
    doc,
    std,
    {
      identifier: HtmlAdapterFactoryIdentifier,
      fileExtension: ".html",
      contentType: "text/html",
      indexFileName: "index.html",
    },
    access ?? std?.getOptional(DocEmbedProvider),
    fields,
    directories,
  );
}

/**
 * Serializes a document store to clean Markdown text using the same
 * middleware & adapter pipeline as file export (without triggering a download).
 */
export async function renderDocumentToMarkdown(
  doc: Store,
  std?: BlockStdScope,
  access?: DocEmbedProvider,
  fields?: DocumentFieldOutputProvider,
  directories?: DocumentIndexOutputProvider,
): Promise<string> {
  const referenceAccess =
    access ?? std?.getOptional(DocEmbedProvider) ?? undefined;
  const referenceProjection = await prepareMarkdownDocumentExport(
    doc,
    referenceAccess,
  );
  const referenceMetas =
    referenceProjection?.metas ?? doc.workspace.meta.docMetas;
  using transformer = new Transformer({
    schema: getMyoxusWorkspaceSchema(),
    blobCRUD: doc.workspace.blobSync,
    docCRUD: {
      create: (id: string) => doc.workspace.createDoc(id).getStore({ id }),
      get: (id: string) => doc.workspace.getDoc(id)?.getStore({ id }) ?? null,
      delete: (id: string) => doc.workspace.removeDoc(id),
    },
    middlewares: [
      docLinkBaseURLMiddleware(doc.workspace.id),
      titleMiddleware(
        referenceMetas.filter((meta) => !("workspaceId" in meta)),
      ),
      documentReferenceMiddleware(
        referenceMetas,
        new Map(),
        undefined,
        referenceProjection
          ? {
              nativeTargets: referenceProjection.nativeTargets,
              currentDocumentId: doc.id,
            }
          : undefined,
      ),
      embedSyncedDocMiddleware("reference"),
    ],
  });

  const adapterFactory = doc.provider.get(MarkdownAdapterFactoryIdentifier);
  const exportServices = new Container();
  if (referenceAccess)
    exportServices.addImpl(DocEmbedProvider, () => referenceAccess);
  if (fields) exportServices.addImpl(DocumentFieldOutputProvider, () => fields);
  if (directories)
    exportServices.addImpl(DocumentIndexOutputProvider, () => directories);
  const adapter = adapterFactory.get(
    transformer,
    exportServices.provider(undefined, std?.provider ?? doc.provider),
  );
  const result = (
    referenceProjection
      ? await adapter.fromDocSnapshot({
          snapshot: referenceProjection.snapshot,
          assets: transformer.assetsManager,
        })
      : await adapter.fromDoc(doc)
  ) as AdapterResult | undefined;
  await referenceProjection?.assertReadable();
  return result?.file ?? "";
}

/**
 * Serializes one or more live blocks from a document store to Markdown and
 * writes the result to the system clipboard.
 */
export async function copyBlocksAsMarkdown(
  models: readonly BlockModel[],
  doc: Store,
): Promise<boolean> {
  if (
    !models.length ||
    typeof navigator === "undefined" ||
    typeof navigator.clipboard?.writeText !== "function"
  ) {
    return false;
  }
  const live = models.filter((m) => doc.getModelById(m.id) === m);
  if (!live.length) return false;
  let markdown = "";
  try {
    const adapterFactory = doc.provider.getOptional(
      MarkdownAdapterFactoryIdentifier,
    );
    if (adapterFactory) {
      const referenceMetas = doc.workspace.meta.docMetas;
      using transformer = new Transformer({
        schema: getMyoxusWorkspaceSchema(),
        blobCRUD: doc.workspace.blobSync,
        docCRUD: {
          create: (id: string) => doc.workspace.createDoc(id).getStore({ id }),
          get: (id: string) =>
            doc.workspace.getDoc(id)?.getStore({ id }) ?? null,
          delete: (id: string) => doc.workspace.removeDoc(id),
        },
        middlewares: [
          docLinkBaseURLMiddleware(doc.workspace.id),
          titleMiddleware(
            referenceMetas.filter((meta) => !("workspaceId" in meta)),
          ),
          documentReferenceMiddleware(referenceMetas, new Map(), undefined, {
            currentDocumentId: doc.id,
          }),
          embedSyncedDocMiddleware("reference"),
        ],
      });
      const slice = Slice.fromModels(doc, live);
      const snapshot = transformer.sliceToSnapshot(slice);
      if (snapshot) {
        const adapter = adapterFactory.get(transformer, doc.provider);
        const result = (await adapter.fromSliceSnapshot({
          snapshot,
          assets: transformer.assetsManager,
        })) as AdapterResult | undefined;
        markdown = result?.file ?? "";
      }
    }
  } catch {
    markdown = "";
  }
  if (!markdown.trim()) {
    markdown = live
      .map((model) => model.text?.toString() ?? "")
      .filter((line) => line.length > 0)
      .join("\n\n");
  }
  if (!markdown) return false;
  await navigator.clipboard.writeText(markdown);
  return true;
}

async function exportToMarkdown(
  doc: Store,
  std?: BlockStdScope,
  access?: DocEmbedProvider,
  fields?: DocumentFieldOutputProvider,
  directories?: DocumentIndexOutputProvider,
) {
  const referenceAccess =
    access ?? std?.getOptional(DocEmbedProvider) ?? undefined;
  if (!std) {
    return (
      await MarkdownTransformer.exportDoc(
        doc,
        referenceAccess,
        fields,
        directories,
      )
    )?.diagnostics;
  } else {
    return exportDoc(
      doc,
      std,
      {
        identifier: MarkdownAdapterFactoryIdentifier,
        fileExtension: ".md",
        contentType: "text/plain",
        indexFileName: "index.md",
      },
      referenceAccess,
      fields,
      directories,
    );
  }
}

export async function exportHandler({
  editorRoot,
  page,
  type,
  editorContainer,
  graphqlService,
  workspaceDialogService,
  pageMode,
  workspace,
  guardService,
  docsService,
  returnFocusRef,
}: ExportHandlerOptions): Promise<
  | ServerPdfExportResult
  | { markdownDiagnostics?: MarkdownImportDiagnostics }
  | null
  | void
> {
  track.$.sharePanel.$.export({
    type,
  });
  switch (type) {
    case "mermaid-source":
    case "mermaid-markdown":
    case "mermaid-svg":
    case "mermaid-png":
      await exportMermaidDoc(page, type);
      return;
    case "html": {
      // Export owns its subscriptions independently of editor mount/unmount.
      const access = new CoreDocEmbedProvider(
        guardService,
        docsService,
        workspace,
      );
      try {
        await exportToHtml(
          page,
          editorRoot?.std,
          access,
          new CoreDocumentFieldOutputProvider(
            graphqlService,
            workspace.id,
            page.id,
          ),
          new CoreDocumentIndexProvider(
            graphqlService,
            workspace.id,
            workspace.scope.get(WorkspaceServerService).server?.baseUrl,
            () =>
              documentIndexRegionalPreferences(
                workspace.scope.get(WorkspaceServerService).server,
              ),
          ),
        );
      } finally {
        access.dispose();
      }
      return;
    }
    case "copy-markdown": {
      if (
        typeof navigator === "undefined" ||
        typeof navigator.clipboard?.writeText !== "function"
      ) {
        throw new Error("Clipboard API unavailable");
      }
      const access = new CoreDocEmbedProvider(
        guardService,
        docsService,
        workspace,
      );
      try {
        const markdown = await renderDocumentToMarkdown(
          page,
          editorRoot?.std,
          access,
          new CoreDocumentFieldOutputProvider(
            graphqlService,
            workspace.id,
            page.id,
          ),
          new CoreDocumentIndexProvider(
            graphqlService,
            workspace.id,
            workspace.scope.get(WorkspaceServerService).server?.baseUrl,
            () =>
              documentIndexRegionalPreferences(
                workspace.scope.get(WorkspaceServerService).server,
              ),
          ),
        );
        await navigator.clipboard.writeText(markdown);
      } finally {
        access.dispose();
      }
      return;
    }
    case "markdown": {
      const access = new CoreDocEmbedProvider(
        guardService,
        docsService,
        workspace,
      );
      try {
        return {
          markdownDiagnostics: await exportToMarkdown(
            page,
            editorRoot?.std,
            access,
            new CoreDocumentFieldOutputProvider(
              graphqlService,
              workspace.id,
              page.id,
            ),
            new CoreDocumentIndexProvider(
              graphqlService,
              workspace.id,
              workspace.scope.get(WorkspaceServerService).server?.baseUrl,
              () =>
                documentIndexRegionalPreferences(
                  workspace.scope.get(WorkspaceServerService).server,
                ),
            ),
          ),
        };
      } finally {
        access.dispose();
      }
    }
    case "snapshot":
      await ZipTransformer.exportDocs(
        page.workspace,
        getMyoxusWorkspaceSchema(),
        [page],
        await exportWorkspaceLabels(workspace, [page.id]),
      );
      return;
    case "pdf":
      if (!editorContainer) {
        console.warn(
          "export: browser print skipped; editor container missing",
          {
            workspaceId: page.workspace.id,
            docId: page.id,
          },
        );
        return;
      }
      await printToPdf(editorContainer);
      return;
    case "png": {
      if (
        pageMode === "page" &&
        editorContainer?.dataset.pageRenderer === "native"
      ) {
        await ExportManager.exportPagePng(editorContainer, page);
        return;
      }
      if (!editorRoot?.isConnected || editorRoot.store !== page)
        throw new Error(
          "PNG export requires the document's active editor host",
        );
      await editorRoot.std.get(ExportManager).exportPng();
      return;
    }
    case "pdf-export": {
      const {
        loadPdfExportDialogBootstrap,
        openPdfExportDialog,
        requireAssignedPdfTemplate,
      } = await import("../../../modules/pdf-export/export-dialog");
      let bootstrap;
      try {
        bootstrap = await loadPdfExportDialogBootstrap(
          graphqlService,
          page.workspace.id,
          page.id,
        );
      } catch (cause) {
        throw Object.assign(new Error("failed to load PDF export settings"), {
          cause,
          errorClass: "PdfExportBootstrapFailed",
        });
      }
      requireAssignedPdfTemplate(bootstrap);
      return await openPdfExportDialog(workspaceDialogService, {
        workspaceId: page.workspace.id,
        docId: page.id,
        docTitle: page.meta?.title ?? "Untitled",
        bootstrap,
        returnFocusRef,
        onBeforeStart: () =>
          runServerPdfExportPreflight(
            page,
            pageMode,
            workspace,
            editorRoot,
            workspaceDialogService,
          ),
      });
    }
  }
}

export { MermaidRenderSourceError, hasMarkdownImportDiagnostics };
export const __test__ = {
  exportMermaidDoc,
  PDF_SOURCE_SYNC_TIMEOUT_MS,
  getFirstMermaidSource,
  mermaidMarkdownFence,
  normalizeExportFileName: normalizeMermaidExportFileName,
  pdfSourceSyncError,
  runServerPdfExportPreflight,
  svgSize,
  waitForServerPdfSourceSync,
  exportToMarkdown,
  exportToHtml,
};
